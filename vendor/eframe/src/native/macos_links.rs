//! VK Fast: the default web browser on macOS, and a window-less receiver of
//! links for the helper application that stands in that place.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, mpsc},
    time::{Duration, Instant},
};

use objc2::rc::Retained;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};

fn file_url(path: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()))
}

fn path_of(url: &NSURL) -> Option<PathBuf> {
    url.path().map(|path| PathBuf::from(path.to_string()))
}

/// The application macOS opens web links with.
pub fn default_web_browser() -> Option<PathBuf> {
    handler_of("https")
}

fn handler_of(scheme: &str) -> Option<PathBuf> {
    let link = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://example.com/")))?;
    let app = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&link)?;
    path_of(&app)
}

fn same_app(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The bundle identifier of the application at `app`.
pub fn bundle_identifier(app: &Path) -> Option<String> {
    NSBundle::bundleWithURL(&file_url(app))?
        .bundleIdentifier()
        .map(|id| id.to_string())
}

/// Where the application with this bundle identifier is installed.
pub fn application_path(bundle_identifier: &str) -> Option<PathBuf> {
    let app = NSWorkspace::sharedWorkspace()
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(bundle_identifier))?;
    path_of(&app)
}

/// Tells Launch Services about the application at `app` (its URL schemes),
/// for one it has not found by itself, such as a helper inside a bundle.
#[expect(unsafe_code)]
pub fn register_application(app: &Path) -> bool {
    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn LSRegisterURL(url: *const std::ffi::c_void, update: u8) -> i32;
    }
    let url = file_url(app);
    // SAFETY: an NSURL is toll-free bridged with CFURLRef, and `url` lives
    // across the call, which neither keeps nor releases it.
    unsafe { LSRegisterURL(Retained::as_ptr(&url).cast(), 1) == 0 }
}

/// Makes the application at `app` the default web browser (http and https).
/// macOS asks the user to confirm; this waits for the answer, up to
/// `timeout`. Needs macOS 12.
pub fn set_default_web_browser(app: &Path, timeout: Duration) -> Result<(), String> {
    use objc2::runtime::NSObjectProtocol as _;
    let workspace = NSWorkspace::sharedWorkspace();
    if !workspace.respondsToSelector(objc2::sel!(
        setDefaultApplicationAtURL:toOpenURLsWithScheme:completionHandler:
    )) {
        return Err("needs macOS 12".into());
    }
    let url = file_url(app);
    for scheme in ["http", "https"] {
        // macOS has one default browser: confirming it for http usually
        // sets https too, and asking again then fails.
        if handler_of(scheme).is_some_and(|current| same_app(&current, app)) {
            continue;
        }
        let (sender, receiver) = mpsc::channel();
        let done = block2::RcBlock::new(move |error: *mut NSError| {
            let _ = sender.send(error.is_null());
        });
        workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
            &url,
            &NSString::from_str(scheme),
            Some(&done),
        );
        let answered = receiver.recv_timeout(timeout);
        // The answer may report an error although the change was made: the
        // handler macOS now uses is what counts.
        if !handler_of(scheme).is_some_and(|current| same_app(&current, app)) {
            return Err(match answered {
                Ok(_) => "refused".into(),
                Err(_) => "no answer".into(),
            });
        }
    }
    Ok(())
}

/// Runs a window-less application that passes every link macOS opens in it
/// to `handler` and exits once no link came for `idle`.
pub fn run_url_receiver(
    idle: Duration,
    handler: impl Fn(String) + Send + Sync + 'static,
) -> Result<(), String> {
    use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS as _};

    struct Idle;
    impl winit::application::ApplicationHandler for Idle {
        fn resumed(&mut self, _: &winit::event_loop::ActiveEventLoop) {}
        fn window_event(
            &mut self,
            _: &winit::event_loop::ActiveEventLoop,
            _: winit::window::WindowId,
            _: winit::event::WindowEvent,
        ) {
        }
    }

    let event_loop = winit::event_loop::EventLoop::builder()
        .with_activation_policy(ActivationPolicy::Prohibited)
        .with_default_menu(false)
        .build()
        .map_err(|error| error.to_string())?;
    super::macos::install_app_methods();
    let last = Arc::new(Mutex::new(Instant::now()));
    let seen = Arc::clone(&last);
    super::macos::set_url_handler(move |url| {
        *seen.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
        handler(url);
    });
    std::thread::Builder::new()
        .name("idle-exit".into())
        .spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(100));
                if last
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .elapsed()
                    >= idle
                {
                    std::process::exit(0);
                }
            }
        })
        .map_err(|error| error.to_string())?;
    event_loop
        .run_app(&mut Idle)
        .map_err(|error| error.to_string())
}
