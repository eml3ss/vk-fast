//! iOS audio session and native tab bar (VK Fast patch).

use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategoryPlayback};

/// Puts the application's audio session in the "playback" category and
/// activates it: music then keeps playing with the ring/silent switch on and,
/// with `UIBackgroundModes` `audio` in `Info.plist`, when the application is
/// in the background or the screen is locked. Without it iOS uses "solo
/// ambient", which the switch mutes and which stops in the background.
///
/// Returns the system's error text when iOS refuses.
#[allow(unsafe_code)]
pub fn use_playback_audio_session() -> Result<(), String> {
    // SAFETY: `sharedInstance` returns the process-wide session object and has
    // no preconditions. `AVAudioSessionCategoryPlayback` is an immutable
    // constant NSString exported by AVFAudio, linked for the whole process
    // lifetime; reading the extern static is sound. `setCategory:error:` and
    // `setActive:error:` take a valid category and a bool, report failure
    // through the returned NSError, and may be called from any thread.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        let category = AVAudioSessionCategoryPlayback
            .ok_or_else(|| "AVAudioSessionCategoryPlayback is unavailable".to_owned())?;
        session
            .setCategory_error(category)
            .map_err(|error| error.localizedDescription().to_string())?;
        session
            .setActive_error(true)
            .map_err(|error| error.localizedDescription().to_string())
    }
}

// ----------------------------------------------------------------------------
// Native tab bar.

use std::cell::RefCell;

use objc2::{
    MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSString};
use objc2_ui_kit::{
    NSLayoutConstraint, UIColor, UIImage, UITabBar, UITabBarDelegate, UITabBarItem,
    UIUserInterfaceStyle, UIView,
};
use raw_window_handle::RawWindowHandle;

/// One tab: its title and the name of its SF Symbol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabItem<'a> {
    /// The label under the icon.
    pub title: &'a str,
    /// An SF Symbol name, such as `house.fill`.
    pub symbol: &'a str,
}

/// What the tab bar shows this frame.
#[derive(Clone, Copy, Debug)]
pub struct TabBar<'a> {
    /// The tabs, in order; a tap reports the index.
    pub items: &'a [TabItem<'a>],
    /// The highlighted tab; `None` highlights none.
    pub selected: Option<usize>,
    /// Hide the bar (settings, fullscreen views).
    pub hidden: bool,
    /// The highlight colour, sRGB.
    pub tint: [u8; 3],
    /// Draw the bar's own colours dark (the glass follows the content).
    pub dark: bool,
}

struct Shown {
    bar: Retained<UITabBar>,
    // The bar keeps its delegate weakly.
    _delegate: Retained<TabBarDelegate>,
    items: Vec<Retained<UITabBarItem>>,
    titles: Vec<(String, String)>,
    selected: Option<usize>,
    hidden: bool,
    tint: [u8; 3],
    dark: Option<bool>,
}

thread_local! {
    static TAB_BAR: RefCell<Option<Shown>> = const { RefCell::new(None) };
    static ON_SELECT: RefCell<Option<Box<dyn Fn(usize)>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, the class adds no
    // ivars and no `Drop`, and it is only used on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VkFastTabBarDelegate"]
    struct TabBarDelegate;

    // SAFETY: NSObjectProtocol has no requirements beyond NSObject's.
    unsafe impl NSObjectProtocol for TabBarDelegate {}

    // SAFETY: the method's signature matches `tabBar:didSelectItem:` of
    // UITabBarDelegate.
    unsafe impl UITabBarDelegate for TabBarDelegate {
        #[unsafe(method(tabBar:didSelectItem:))]
        fn did_select(&self, _bar: &UITabBar, item: &UITabBarItem) {
            let Ok(index) = usize::try_from(item.tag()) else {
                return;
            };
            TAB_BAR.with_borrow_mut(|shown| {
                if let Some(shown) = shown {
                    shown.selected = Some(index);
                }
            });
            ON_SELECT.with_borrow(|on_select| {
                if let Some(on_select) = on_select {
                    on_select(index);
                }
            });
        }
    }
);

impl TabBarDelegate {
    #[allow(unsafe_code)]
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` is NSObject's designated initializer and the class
        // adds no ivars to initialize.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Shows UIKit's own tab bar at the bottom of the window, over the egui view:
/// on iOS 26 the system draws it as Liquid Glass. Call every frame from the
/// main thread with the window's handle; it changes the native bar only when
/// something differs. `on_select` (kept from the first call) receives the
/// index of a tab the user taps; the tapped tab stays highlighted until the
/// next `selected` says otherwise.
///
/// Returns how much of the window's bottom the bar covers, in native points
/// (divide by the egui zoom factor), or 0 when it is hidden or unavailable.
#[allow(unsafe_code)]
pub fn show_tab_bar(
    window: &RawWindowHandle,
    tab_bar: TabBar<'_>,
    on_select: impl Fn(usize) + 'static,
) -> f32 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0.0;
    };
    let RawWindowHandle::UiKit(handle) = window else {
        return 0.0;
    };
    // SAFETY: the handle is winit's live UIView of this window, which outlives
    // this call; it is only touched on the main thread.
    let view: &UIView = unsafe { handle.ui_view.cast::<UIView>().as_ref() };
    TAB_BAR.with_borrow_mut(|shown| {
        let shown = shown.get_or_insert_with(|| {
            ON_SELECT.set(Some(Box::new(on_select)));
            create(mtm, view)
        });
        update(mtm, shown, tab_bar);
        if shown.hidden {
            return 0.0;
        }
        let covered = view.bounds().size.height - shown.bar.frame().origin.y;
        covered.max(0.0) as f32
    })
}

fn create(mtm: MainThreadMarker, view: &UIView) -> Shown {
    let bar = UITabBar::new(mtm);
    let delegate = TabBarDelegate::new(mtm);
    bar.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    bar.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.addSubview(&bar);
    // Pinned to the view's edges, not its safe area: the bar extends itself
    // under the home indicator.
    let constraints = NSArray::from_retained_slice(&[
        bar.leadingAnchor()
            .constraintEqualToAnchor(&view.leadingAnchor()),
        bar.trailingAnchor()
            .constraintEqualToAnchor(&view.trailingAnchor()),
        bar.bottomAnchor()
            .constraintEqualToAnchor(&view.bottomAnchor()),
    ]);
    NSLayoutConstraint::activateConstraints(&constraints, mtm);
    Shown {
        bar,
        _delegate: delegate,
        items: Vec::new(),
        titles: Vec::new(),
        selected: None,
        hidden: false,
        tint: [0; 3],
        dark: None,
    }
}

#[allow(unsafe_code)]
fn update(mtm: MainThreadMarker, shown: &mut Shown, tab_bar: TabBar<'_>) {
    let titles: Vec<(String, String)> = tab_bar
        .items
        .iter()
        .map(|item| (item.title.to_owned(), item.symbol.to_owned()))
        .collect();
    if titles != shown.titles {
        shown.items = tab_bar
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let image = UIImage::systemImageNamed(&NSString::from_str(item.symbol));
                UITabBarItem::initWithTitle_image_tag(
                    UITabBarItem::alloc(mtm),
                    Some(&NSString::from_str(item.title)),
                    image.as_deref(),
                    index as isize,
                )
            })
            .collect();
        let items = NSArray::from_retained_slice(&shown.items);
        shown.bar.setItems_animated(Some(&items), false);
        shown.titles = titles;
        shown.selected = None;
        shown.bar.setSelectedItem(None);
    }
    if tab_bar.selected != shown.selected {
        shown.selected = tab_bar.selected;
        let item = tab_bar
            .selected
            .and_then(|index| shown.items.get(index));
        shown.bar.setSelectedItem(item.map(|item| &**item));
    }
    if tab_bar.hidden != shown.hidden {
        shown.hidden = tab_bar.hidden;
        shown.bar.setHidden(tab_bar.hidden);
    }
    if tab_bar.tint != shown.tint {
        shown.tint = tab_bar.tint;
        let [r, g, b] = tab_bar.tint.map(|c| f64::from(c) / 255.0);
        let color = UIColor::colorWithRed_green_blue_alpha(r, g, b, 1.0);
        // SAFETY: a tint colour has no further requirements; the bar is used
        // on the main thread.
        unsafe { shown.bar.setTintColor(Some(&color)) };
    }
    if shown.dark != Some(tab_bar.dark) {
        shown.dark = Some(tab_bar.dark);
        shown.bar.setOverrideUserInterfaceStyle(if tab_bar.dark {
            UIUserInterfaceStyle::Dark
        } else {
            UIUserInterfaceStyle::Light
        });
    }
    shown.bar.layoutIfNeeded();
}

/// The window's safe area insets in native points: the status bar and the
/// Dynamic Island (top), the home indicator (bottom), the notch turned
/// sideways (left, right), as `[top, left, bottom, right]`. Read from the
/// window's own view every call, unlike egui-winit, which asks the key window
/// of the foreground scene only on some events and can get zeros (no scene,
/// an app hosted inside another).
#[allow(unsafe_code)]
pub fn safe_area_insets(window: &RawWindowHandle) -> Option<[f32; 4]> {
    MainThreadMarker::new()?;
    let RawWindowHandle::UiKit(handle) = window else {
        return None;
    };
    // SAFETY: the handle is winit's live UIView of this window, which outlives
    // this call; it is only touched on the main thread (checked above).
    let view: &UIView = unsafe { handle.ui_view.cast::<UIView>().as_ref() };
    let insets = view.safeAreaInsets();
    Some([insets.top, insets.left, insets.bottom, insets.right].map(|inset| inset as f32))
}
