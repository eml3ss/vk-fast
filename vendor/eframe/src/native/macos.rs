use egui::Vec2;
use objc2_app_kit::{NSView, NSWindow, NSWindowButton};
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle};

/// Size of the "traffic lights" (red/yellow/green close/minimize/maximize buttons)
/// on the native macOS window.
///
/// This is very useful together with [`egui::ViewportBuilder::with_fullsize_content_view`].
#[derive(Debug)]
pub struct WindowChromeMetrics {
    /// Size of the "traffic lights" (red/yellow/green close/minimize/maximize buttons),
    /// including margins.
    ///
    /// The unit here is in "native scale", which means it needs to be divided by [`egui::Context::zoom_factor`]
    /// to get the size in egui points.
    pub traffic_lights_size: Vec2,
}

impl WindowChromeMetrics {
    /// Get the window chrome metrics for a given window handle.
    pub fn from_window_handle(window_handle: &RawWindowHandle) -> Option<Self> {
        window_chrome_metrics(window_handle)
    }
}

fn window_chrome_metrics(window_handle: &RawWindowHandle) -> Option<WindowChromeMetrics> {
    let RawWindowHandle::AppKit(appkit_handle) = window_handle else {
        return None;
    };

    let ns_view = ns_view_from_handle(appkit_handle)?;
    let ns_window = ns_view.window()?;

    Some(WindowChromeMetrics {
        traffic_lights_size: traffic_lights_metrics(&ns_window)?,
    })
}

fn traffic_lights_metrics(ns_window: &NSWindow) -> Option<Vec2> {
    // Button order is CloseButton, MiniaturizeButton, ZoomButton:
    let close_button = ns_window
        .standardWindowButton(NSWindowButton::CloseButton)?
        .frame();
    let zoom_button = ns_window
        .standardWindowButton(NSWindowButton::ZoomButton)?
        .frame();

    let left_margin = close_button.origin.x;
    let right_margin = left_margin; // for symmetry

    let total_width = zoom_button.origin.x + zoom_button.size.width + right_margin;

    let top_margin = close_button.origin.y;
    let bottom_margin = top_margin; // Usually symmetric
    let total_height = top_margin + close_button.size.height + bottom_margin;

    Some(Vec2::new(total_width as f32, total_height as f32))
}

fn ns_view_from_handle(handle: &AppKitWindowHandle) -> Option<&NSView> {
    let ns_view_ptr = handle.ns_view.as_ptr().cast::<NSView>();

    // Validate the pointer is non-null
    if ns_view_ptr.is_null() {
        None
    } else {
        // SAFETY:
        // - We've verified the pointer is non-null
        // - The pointer comes from the windowing system, so it should be valid
        // - NSView pointers from AppKit are expected to remain valid for the window lifetime
        #[expect(unsafe_code)]
        unsafe {
            ns_view_ptr.as_ref()
        }
    }
}

// ----------------------------------------------------------------------------
// VK Fast: the Dock icon's menu, the click on it and opened links.

/// What the Dock asks of the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockEvent {
    /// The Dock icon was clicked (or the app opened again from Finder).
    Reopen,
    /// A Dock menu item with this tag was chosen.
    Item(isize),
}

type DockHandler = Box<dyn Fn(DockEvent) + Send + Sync>;

static DOCK_HANDLER: std::sync::Mutex<Option<DockHandler>> = std::sync::Mutex::new(None);

thread_local! {
    /// The menu `applicationDockMenu:` hands out; main thread only.
    static DOCK_MENU: std::cell::RefCell<Option<objc2::rc::Retained<objc2_app_kit::NSMenu>>> =
        const { std::cell::RefCell::new(None) };
}

type UrlHandler = Box<dyn Fn(String) + Send + Sync>;

/// The link handler, and links that came before it was set.
static URLS: std::sync::Mutex<(Option<UrlHandler>, Vec<String>)> =
    std::sync::Mutex::new((None, Vec::new()));

/// Links kept until a handler is set; a launch brings one or a few.
const MAX_QUEUED_URLS: usize = 16;

fn emit_url(url: String) {
    let mut urls = URLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match &urls.0 {
        Some(handler) => handler(url),
        None if urls.1.len() < MAX_QUEUED_URLS => urls.1.push(url),
        None => {}
    }
}

/// Calls `handler` with every link macOS opens in the app (its URL schemes
/// in `Info.plist`), including those that came before it was set.
pub fn set_url_handler(handler: impl Fn(String) + Send + Sync + 'static) {
    let mut urls = URLS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for url in std::mem::take(&mut urls.1) {
        handler(url);
    }
    urls.0 = Some(Box::new(handler));
}

extern "C-unwind" fn open_urls(
    _this: &objc2::runtime::AnyObject,
    _cmd: objc2::runtime::Sel,
    _application: *mut objc2::runtime::AnyObject,
    urls: Option<&objc2_foundation::NSArray<objc2_foundation::NSURL>>,
) {
    for url in urls.into_iter().flat_map(|urls| urls.iter()) {
        if let Some(text) = url.absoluteString() {
            emit_url(text.to_string());
        }
    }
}

fn emit_dock_event(event: DockEvent) {
    let handler = DOCK_HANDLER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(handler) = handler.as_ref() {
        handler(event);
    }
}

extern "C-unwind" fn dock_menu(
    _this: &objc2::runtime::AnyObject,
    _cmd: objc2::runtime::Sel,
    _sender: *mut objc2::runtime::AnyObject,
) -> *mut objc2_app_kit::NSMenu {
    // Returned unretained (+0): the thread-local keeps it alive.
    DOCK_MENU.with(|menu| {
        menu.borrow().as_ref().map_or(std::ptr::null_mut(), |menu| {
            objc2::rc::Retained::as_ptr(menu).cast_mut()
        })
    })
}

extern "C-unwind" fn dock_reopen(
    _this: &objc2::runtime::AnyObject,
    _cmd: objc2::runtime::Sel,
    _sender: *mut objc2::runtime::AnyObject,
    _has_visible_windows: objc2::runtime::Bool,
) -> objc2::runtime::Bool {
    emit_dock_event(DockEvent::Reopen);
    // AppKit's own handling (un-minimizing) still applies.
    objc2::runtime::Bool::YES
}

extern "C-unwind" fn dock_item(
    _this: &objc2::runtime::AnyObject,
    _cmd: objc2::runtime::Sel,
    sender: Option<&objc2_app_kit::NSMenuItem>,
) {
    if let Some(item) = sender {
        emit_dock_event(DockEvent::Item(item.tag()));
    }
}

/// Adds the Dock and link methods to winit's application delegate once,
/// after the event loop has made it. winit itself declares none of them.
pub(crate) fn install_app_methods() -> bool {
    objc2::MainThreadMarker::new().is_some_and(install_methods)
}

#[expect(unsafe_code)]
fn install_methods(mtm: objc2::MainThreadMarker) -> bool {
    use objc2::{
        Encode as _, ffi,
        runtime::{AnyObject, Bool, Imp, Sel},
        sel,
    };
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::{NSArray, NSURL};

    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INSTALLED.get_or_init(|| {
        let app = NSApplication::sharedApplication(mtm);
        let Some(delegate) = app.delegate() else {
            return false;
        };
        let object: &AnyObject = delegate.as_ref();
        let class = object.class();
        let bool_type = Bool::ENCODING.to_string();
        let methods: [(Sel, Imp, String); 4] = [
            (
                sel!(applicationDockMenu:),
                // SAFETY: an IMP is called with the receiver, the selector and
                // the arguments of the type encoding given beside it ("@@:@":
                // object in, object out), which is this function's signature.
                unsafe {
                    std::mem::transmute::<
                        extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject) -> *mut NSMenu,
                        Imp,
                    >(dock_menu)
                },
                "@@:@".to_owned(),
            ),
            (
                sel!(applicationShouldHandleReopen:hasVisibleWindows:),
                // SAFETY: as above; "B@:@B" (object and BOOL in, BOOL out)
                // with the platform's BOOL encoding.
                unsafe {
                    std::mem::transmute::<
                        extern "C-unwind" fn(&AnyObject, Sel, *mut AnyObject, Bool) -> Bool,
                        Imp,
                    >(dock_reopen)
                },
                format!("{bool_type}@:@{bool_type}"),
            ),
            (
                sel!(vkFastDockItem:),
                // SAFETY: as above; "v@:@" (menu item in, nothing out).
                unsafe {
                    std::mem::transmute::<
                        extern "C-unwind" fn(&AnyObject, Sel, Option<&NSMenuItem>),
                        Imp,
                    >(dock_item)
                },
                "v@:@".to_owned(),
            ),
            (
                sel!(application:openURLs:),
                // SAFETY: as above; "v@:@@" (application and URL array in,
                // nothing out).
                unsafe {
                    std::mem::transmute::<
                        extern "C-unwind" fn(
                            &AnyObject,
                            Sel,
                            *mut AnyObject,
                            Option<&NSArray<NSURL>>,
                        ),
                        Imp,
                    >(open_urls)
                },
                "v@:@@".to_owned(),
            ),
        ];
        let mut added = true;
        for (selector, imp, types) in methods {
            let Ok(types) = std::ffi::CString::new(types) else {
                return false;
            };
            // SAFETY: `class` is a registered class; `class_addMethod` only
            // adds a method that the class does not define yet (it returns NO
            // otherwise) and copies the type string.
            added &= unsafe {
                ffi::class_addMethod(
                    std::ptr::from_ref(class).cast_mut(),
                    selector,
                    imp,
                    types.as_ptr(),
                )
            }
            .as_bool();
        }
        // NSApplication notes which delegate methods exist when the delegate
        // is set: setting it again makes it see the new ones.
        app.setDelegate(Some(&delegate));
        added
    })
}

/// Calls `handler` for Dock clicks and Dock menu choices, on the main thread.
/// Returns `false` off the main thread or when the methods could not be added.
pub fn set_dock_handler(handler: impl Fn(DockEvent) + Send + Sync + 'static) -> bool {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    if !install_methods(mtm) {
        return false;
    }
    *DOCK_HANDLER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Box::new(handler));
    true
}

/// Stops calling the Dock handler and removes the Dock menu items.
pub fn clear_dock_handler() {
    *DOCK_HANDLER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    DOCK_MENU.with(|menu| menu.borrow_mut().take());
}

/// Replaces the items of the Dock icon's menu: a title and the tag that
/// [`DockEvent::Item`] reports. Main thread only; elsewhere nothing changes.
#[expect(unsafe_code)]
pub fn set_dock_menu(items: &[(&str, isize)]) {
    use objc2::{MainThreadOnly as _, runtime::AnyObject, sel};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let delegate = NSApplication::sharedApplication(mtm).delegate();
    let menu = NSMenu::new(mtm);
    for &(title, tag) in items {
        // SAFETY: the action takes one object argument (the item), which is
        // how `vkFastDockItem:` was added to the delegate.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(sel!(vkFastDockItem:)),
                &NSString::new(),
            )
        };
        item.setTag(tag);
        if let Some(delegate) = &delegate {
            let target: &AnyObject = delegate.as_ref();
            // SAFETY: the target is the application delegate, which lives as
            // long as the application and responds to the action above.
            unsafe { item.setTarget(Some(target)) };
        }
        menu.addItem(&item);
    }
    DOCK_MENU.with(|slot| *slot.borrow_mut() = Some(menu));
}
