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

// ----------------------------------------------------------------------------
// Native mini player.

use objc2::{runtime::AnyClass, sel};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_foundation::NSData;
use objc2_ui_kit::{
    UIBlurEffect, UIBlurEffectStyle, UIButton, UIButtonType, UIControlEvents, UIControlState,
    UIFont, UIGlassEffect, UIGlassEffectStyle, UIImageSymbolConfiguration, UIImageSymbolWeight,
    UIImageView, UILabel,
    UITapGestureRecognizer, UIViewContentMode, UIVisualEffect, UIVisualEffectView,
};

/// What the mini player shows this frame.
#[derive(Clone, Copy, Debug)]
pub struct MiniPlayer<'a> {
    /// The track's title, or a "not playing" line.
    pub title: &'a str,
    /// The artists, under the title; empty hides the line.
    pub subtitle: &'a str,
    /// Shows Pause instead of Play.
    pub playing: bool,
    /// Whether Next does something.
    pub can_next: bool,
    /// Changes when `cover` changes; the image is decoded only then.
    pub cover_key: u64,
    /// The cover as an encoded image (JPEG, PNG, WebP); `None` shows a note.
    pub cover: Option<&'a [u8]>,
    /// Hide the player (fullscreen views).
    pub hidden: bool,
    /// Draw its text and buttons light on dark glass.
    pub dark: bool,
}

/// A tap in the mini player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniPlayerAction {
    /// Play or Pause.
    PlayPause,
    /// Next track.
    Next,
    /// The rest of the player: open the full player.
    Open,
}

const MINI_HEIGHT: f64 = 56.0;
const MINI_MARGIN: f64 = 20.0;
const MINI_GAP: f64 = 4.0;
const MINI_COVER: f64 = 30.0;
const MINI_BUTTON: f64 = 36.0;

struct Mini {
    shell: Retained<UIVisualEffectView>,
    cover: Retained<UIImageView>,
    title: Retained<UILabel>,
    subtitle: Retained<UILabel>,
    play: Retained<UIButton>,
    next: Retained<UIButton>,
    // Buttons and the tap keep their target weakly.
    _target: Retained<MiniPlayerTarget>,
    texts: (String, String),
    playing: Option<bool>,
    can_next: Option<bool>,
    cover_key: Option<u64>,
    hidden: bool,
    dark: Option<bool>,
}

thread_local! {
    static MINI: RefCell<Option<Mini>> = const { RefCell::new(None) };
    static ON_MINI: RefCell<Option<Box<dyn Fn(MiniPlayerAction)>>> = const { RefCell::new(None) };
}

fn mini_action(action: MiniPlayerAction) {
    ON_MINI.with_borrow(|on_action| {
        if let Some(on_action) = on_action {
            on_action(action);
        }
    });
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, the class adds no
    // ivars and no `Drop`, and it is only used on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VkFastMiniPlayerTarget"]
    struct MiniPlayerTarget;

    // SAFETY: each method has the `void (id sender)` signature UIKit uses
    // for control and gesture actions.
    impl MiniPlayerTarget {
        #[unsafe(method(vkFastPlayPause:))]
        fn play_pause(&self, _sender: &NSObject) {
            mini_action(MiniPlayerAction::PlayPause);
        }

        #[unsafe(method(vkFastNext:))]
        fn next(&self, _sender: &NSObject) {
            mini_action(MiniPlayerAction::Next);
        }

        #[unsafe(method(vkFastOpen:))]
        fn open(&self, _sender: &NSObject) {
            mini_action(MiniPlayerAction::Open);
        }
    }
);

impl MiniPlayerTarget {
    #[allow(unsafe_code)]
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` is NSObject's designated initializer and the class
        // adds no ivars to initialize.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Shows a mini player as Apple Music has it: a capsule of glass (Liquid
/// Glass on iOS 26, a system blur before) just above the tab bar, with the
/// cover, title and artists, Play/Pause and Next, all UIKit's own views, so
/// the content under it shows through. Call every frame from the main thread
/// after `show_tab_bar`; views change only when something differs.
/// `on_action` (kept from the first call) receives the taps.
///
/// Returns how much of the window's bottom the player and the tab bar under
/// it cover, in native points, or 0 when hidden or unavailable.
#[allow(unsafe_code)]
pub fn show_mini_player(
    window: &RawWindowHandle,
    player: MiniPlayer<'_>,
    on_action: impl Fn(MiniPlayerAction) + 'static,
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
    MINI.with_borrow_mut(|mini| {
        let mini = mini.get_or_insert_with(|| {
            ON_MINI.set(Some(Box::new(on_action)));
            create_mini(mtm, view)
        });
        update_mini(mtm, mini, player);
        if mini.hidden {
            return 0.0;
        }
        layout_mini(view, mini);
        let covered = view.bounds().size.height - mini.shell.frame().origin.y;
        covered.max(0.0) as f32
    })
}

#[allow(unsafe_code)]
fn create_mini(mtm: MainThreadMarker, view: &UIView) -> Mini {
    // UIGlassEffect is new in iOS 26; earlier systems get their blur.
    let effect: Retained<UIVisualEffect> = if AnyClass::get(c"UIGlassEffect").is_some() {
        Retained::into_super(UIGlassEffect::effectWithStyle(
            UIGlassEffectStyle::Regular,
            mtm,
        ))
    } else {
        Retained::into_super(UIBlurEffect::effectWithStyle(
            UIBlurEffectStyle::SystemMaterial,
            mtm,
        ))
    };
    let shell = UIVisualEffectView::initWithEffect(UIVisualEffectView::alloc(mtm), Some(&effect));
    shell.layer().setCornerRadius(MINI_HEIGHT / 2.0);
    shell.setClipsToBounds(true);
    let content = shell.contentView();

    let cover = UIImageView::initWithImage(UIImageView::alloc(mtm), None);
    cover.layer().setCornerRadius(6.0);
    cover.setClipsToBounds(true);
    content.addSubview(&cover);

    let title = UILabel::new(mtm);
    let subtitle = UILabel::new(mtm);
    // SAFETY: system fonts set on fresh labels on the main thread.
    unsafe {
        title.setFont(Some(&UIFont::systemFontOfSize_weight(14.0, 0.3)));
        subtitle.setFont(Some(&UIFont::systemFontOfSize_weight(12.0, 0.0)));
    }
    content.addSubview(&title);
    content.addSubview(&subtitle);

    let target = MiniPlayerTarget::new(mtm);
    let button = |action| {
        let button = UIButton::buttonWithType(UIButtonType::System, mtm);
        // SAFETY: the target lives as long as the player (kept in `Mini`), and
        // the selector names one of its `(id sender)` methods.
        unsafe {
            button.addTarget_action_forControlEvents(
                Some(&target),
                action,
                UIControlEvents::TouchUpInside,
            );
        }
        content.addSubview(&button);
        button
    };
    let play = button(sel!(vkFastPlayPause:));
    let next = button(sel!(vkFastNext:));
    // SAFETY: as for the buttons: a live target and one of its methods.
    let tap = unsafe {
        UITapGestureRecognizer::initWithTarget_action(
            UITapGestureRecognizer::alloc(mtm),
            Some(&target),
            Some(sel!(vkFastOpen:)),
        )
    };
    shell.addGestureRecognizer(&tap);
    view.addSubview(&shell);
    Mini {
        shell,
        cover,
        title,
        subtitle,
        play,
        next,
        _target: target,
        texts: (String::new(), String::new()),
        playing: None,
        can_next: None,
        cover_key: None,
        hidden: false,
        dark: None,
    }
}

fn symbol(name: &str, size: f64, _mtm: MainThreadMarker) -> Option<Retained<UIImage>> {
    let config = UIImageSymbolConfiguration::configurationWithPointSize_weight(size, UIImageSymbolWeight::Semibold);
    UIImage::systemImageNamed_withConfiguration(&NSString::from_str(name), Some(&config))
}

#[allow(unsafe_code)]
fn update_mini(mtm: MainThreadMarker, mini: &mut Mini, player: MiniPlayer<'_>) {
    if player.hidden != mini.hidden {
        mini.hidden = player.hidden;
        mini.shell.setHidden(player.hidden);
    }
    if mini.dark != Some(player.dark) {
        mini.dark = Some(player.dark);
        mini.shell.setOverrideUserInterfaceStyle(if player.dark {
            UIUserInterfaceStyle::Dark
        } else {
            UIUserInterfaceStyle::Light
        });
        let label = UIColor::labelColor();
        let secondary = UIColor::secondaryLabelColor();
        // SAFETY: plain colours for labels and buttons on the main thread.
        unsafe {
            mini.title.setTextColor(Some(&label));
            mini.subtitle.setTextColor(Some(&secondary));
            mini.play.setTintColor(Some(&label));
            mini.next.setTintColor(Some(&label));
        }
    }
    if mini.texts.0 != player.title || mini.texts.1 != player.subtitle {
        mini.texts = (player.title.to_owned(), player.subtitle.to_owned());
        mini.title.setText(Some(&NSString::from_str(player.title)));
        mini.subtitle.setText(Some(&NSString::from_str(player.subtitle)));
        mini.subtitle.setHidden(player.subtitle.is_empty());
    }
    if mini.playing != Some(player.playing) {
        mini.playing = Some(player.playing);
        let image = symbol(
            if player.playing { "pause.fill" } else { "play.fill" },
            16.5,
            mtm,
        );
        mini.play
            .setImage_forState(image.as_deref(), UIControlState::Normal);
    }
    if mini.can_next != Some(player.can_next) {
        mini.can_next = Some(player.can_next);
        let image = symbol("forward.fill", 15.0, mtm);
        mini.next
            .setImage_forState(image.as_deref(), UIControlState::Normal);
        mini.next.setEnabled(player.can_next);
    }
    if mini.cover_key != Some(player.cover_key) {
        mini.cover_key = Some(player.cover_key);
        let image = player
            .cover
            .and_then(|bytes| UIImage::imageWithData(&NSData::with_bytes(bytes)));
        match image {
            Some(image) => {
                mini.cover.setContentMode(UIViewContentMode::ScaleAspectFill);
                mini.cover.setImage(Some(&image));
                mini.cover.setBackgroundColor(None);
            }
            None => {
                mini.cover.setContentMode(UIViewContentMode::Center);
                mini.cover.setImage(symbol("music.note", 13.5, mtm).as_deref());
                mini.cover
                    .setBackgroundColor(Some(&UIColor::tertiarySystemFillColor()));
                // SAFETY: a plain colour on the main thread.
                unsafe { mini.cover.setTintColor(Some(&UIColor::secondaryLabelColor())) };
            }
        }
    }
}

fn layout_mini(view: &UIView, mini: &Mini) {
    let bounds = view.bounds().size;
    let insets = view.safeAreaInsets();
    // Just above the tab bar, or above the home indicator without one.
    let bottom = TAB_BAR
        .with_borrow(|shown| {
            shown
                .as_ref()
                .filter(|shown| !shown.hidden)
                .map(|shown| shown.bar.frame().origin.y)
        })
        .unwrap_or(bounds.height - insets.bottom)
        - MINI_GAP;
    let width = (bounds.width - insets.left - insets.right - 2.0 * MINI_MARGIN).max(0.0);
    let frame = CGRect::new(
        CGPoint::new(insets.left + MINI_MARGIN, bottom - MINI_HEIGHT),
        CGSize::new(width, MINI_HEIGHT),
    );
    if mini.shell.frame() == frame {
        return;
    }
    mini.shell.setFrame(frame);
    let middle = MINI_HEIGHT / 2.0;
    let inset = (MINI_HEIGHT - MINI_COVER) / 2.0;
    mini.cover.setFrame(CGRect::new(
        CGPoint::new(inset, inset),
        CGSize::new(MINI_COVER, MINI_COVER),
    ));
    let next_x = width - 8.0 - MINI_BUTTON;
    let play_x = next_x - MINI_BUTTON;
    for (button, x) in [(&mini.next, next_x), (&mini.play, play_x)] {
        button.setFrame(CGRect::new(
            CGPoint::new(x, middle - MINI_BUTTON / 2.0),
            CGSize::new(MINI_BUTTON, MINI_BUTTON),
        ));
    }
    let text_x = inset + MINI_COVER + 10.0;
    let text_width = (play_x - 4.0 - text_x).max(0.0);
    mini.title.setFrame(CGRect::new(
        CGPoint::new(text_x, middle - 17.0),
        CGSize::new(text_width, 18.0),
    ));
    mini.subtitle.setFrame(CGRect::new(
        CGPoint::new(text_x, middle + 1.0),
        CGSize::new(text_width, 16.0),
    ));
}

// ----------------------------------------------------------------------------
// Native action sheet.

use objc2_ui_kit::{
    UIControl, UILayoutConstraintAxis, UIScrollView, UISheetPresentationControllerDetent,
    UIStackView,
    UIStackViewAlignment, UIViewController,
};

/// One row of a [`Sheet`].
#[derive(Clone, Copy, Debug)]
pub struct SheetItem<'a> {
    /// The row's text.
    pub title: &'a str,
    /// An SF Symbol name for its icon.
    pub symbol: &'a str,
    /// Drawn red: removes something.
    pub destructive: bool,
    /// Greyed out and not tappable when `false`.
    pub enabled: bool,
}

/// A sheet of actions rising from the bottom, as iOS apps show a track's
/// actions: a header with a picture, a title and a subtitle, then the rows.
#[derive(Clone, Copy, Debug)]
pub struct Sheet<'a> {
    /// The header's title (a track's name).
    pub title: &'a str,
    /// Under it (the artists); empty hides it.
    pub subtitle: &'a str,
    /// The header's picture, encoded (JPEG, PNG, WebP); `None` shows a note.
    pub cover: Option<&'a [u8]>,
    /// The rows, top to bottom.
    pub items: &'a [SheetItem<'a>],
    /// Draw it dark.
    pub dark: bool,
}

const SHEET_ROW: f64 = 52.0;
const SHEET_COVER: f64 = 52.0;

thread_local! {
    static ON_SHEET: RefCell<Option<Box<dyn Fn(usize)>>> = const { RefCell::new(None) };
    static SHEET: RefCell<Option<(Retained<UIViewController>, Retained<SheetTarget>)>> =
        const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, the class adds no
    // ivars and no `Drop`, and it is only used on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VkFastSheetTarget"]
    struct SheetTarget;

    // SAFETY: each method has the `void (id sender)` signature UIKit uses
    // for control actions, and the sender is always a row (a UIControl).
    impl SheetTarget {
        #[unsafe(method(vkFastRowDown:))]
        fn row_down(&self, sender: &UIView) {
            sender.setBackgroundColor(Some(&UIColor::tertiarySystemFillColor()));
        }

        #[unsafe(method(vkFastRowUp:))]
        fn row_up(&self, sender: &UIView) {
            sender.setBackgroundColor(None);
        }

        #[unsafe(method(vkFastRowPick:))]
        fn row_pick(&self, sender: &UIView) {
            sender.setBackgroundColor(None);
            let index = sender.tag();
            let Some(index) = usize::try_from(index).ok() else {
                return;
            };
            let shown = SHEET.with_borrow(|sheet| sheet.as_ref().map(|(vc, _)| vc.clone()));
            let Some(vc) = shown else {
                return;
            };
            // The choice is handed over once the sheet is gone, so a sheet
            // it opens (a list of playlists) is not refused while this one
            // still leaves.
            let done = block2::RcBlock::new(move || {
                SHEET.set(None);
                ON_SHEET.with_borrow(|on_pick| {
                    if let Some(on_pick) = on_pick {
                        on_pick(index);
                    }
                });
            });
            vc.dismissViewControllerAnimated_completion(true, Some(&done));
        }
    }
);

impl SheetTarget {
    #[allow(unsafe_code)]
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` is NSObject's designated initializer and the class
        // adds no ivars to initialize.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

/// Presents `sheet` from the window's top view controller, as a system
/// sheet (Liquid Glass on iOS 26) at half the screen that can be pulled up
/// or swiped away. `on_pick` gets the tapped row's index after the sheet has
/// closed; a sheet swiped away calls nothing. Returns `false` when there is
/// no view controller to present it from or a sheet is already up.
#[allow(unsafe_code)]
pub fn show_sheet(
    window: &RawWindowHandle,
    sheet: Sheet<'_>,
    on_pick: impl Fn(usize) + 'static,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let RawWindowHandle::UiKit(handle) = window else {
        return false;
    };
    // SAFETY: the handle is winit's live UIView of this window, which outlives
    // this call; it is only touched on the main thread.
    let view: &UIView = unsafe { handle.ui_view.cast::<UIView>().as_ref() };
    let Some(mut presenter) = view.window().and_then(|window| window.rootViewController()) else {
        return false;
    };
    if presenter.presentedViewController().is_some() {
        // A sheet (or anything else) is up already.
        return false;
    }
    let target = SheetTarget::new(mtm);
    let vc = UIViewController::new(mtm);
    let Some(root) = vc.view() else {
        return false;
    };
    vc.setOverrideUserInterfaceStyle(if sheet.dark {
        UIUserInterfaceStyle::Dark
    } else {
        UIUserInterfaceStyle::Light
    });
    if let Some(controller) = vc.sheetPresentationController() {
        let detents = NSArray::from_retained_slice(&[
            UISheetPresentationControllerDetent::mediumDetent(mtm),
            UISheetPresentationControllerDetent::largeDetent(mtm),
        ]);
        controller.setDetents(&detents);
        controller.setPrefersGrabberVisible(true);
    }

    let scroll = UIScrollView::new(mtm);
    scroll.setTranslatesAutoresizingMaskIntoConstraints(false);
    root.addSubview(&scroll);
    let stack = UIStackView::new(mtm);
    stack.setTranslatesAutoresizingMaskIntoConstraints(false);
    stack.setAxis(UILayoutConstraintAxis::Vertical);
    stack.setAlignment(UIStackViewAlignment::Fill);
    stack.setSpacing(2.0);
    scroll.addSubview(&stack);
    let content = scroll.contentLayoutGuide();
    let frame = scroll.frameLayoutGuide();
    let mut constraints = vec![
        scroll.topAnchor().constraintEqualToAnchor(&root.topAnchor()),
        scroll.bottomAnchor().constraintEqualToAnchor(&root.bottomAnchor()),
        scroll.leadingAnchor().constraintEqualToAnchor(&root.leadingAnchor()),
        scroll.trailingAnchor().constraintEqualToAnchor(&root.trailingAnchor()),
        stack.topAnchor().constraintEqualToAnchor_constant(&content.topAnchor(), 28.0),
        stack.bottomAnchor().constraintEqualToAnchor_constant(&content.bottomAnchor(), -16.0),
        stack.leadingAnchor().constraintEqualToAnchor_constant(&content.leadingAnchor(), 16.0),
        stack.trailingAnchor().constraintEqualToAnchor_constant(&content.trailingAnchor(), -16.0),
        content.widthAnchor().constraintEqualToAnchor(&frame.widthAnchor()),
    ];

    // The header: the picture, the title and the subtitle.
    let header = UIStackView::new(mtm);
    header.setAxis(UILayoutConstraintAxis::Horizontal);
    header.setAlignment(UIStackViewAlignment::Center);
    header.setSpacing(14.0);
    let cover = UIImageView::initWithImage(UIImageView::alloc(mtm), None);
    cover.layer().setCornerRadius(8.0);
    cover.setClipsToBounds(true);
    match sheet
        .cover
        .and_then(|bytes| UIImage::imageWithData(&NSData::with_bytes(bytes)))
    {
        Some(image) => {
            cover.setContentMode(UIViewContentMode::ScaleAspectFill);
            cover.setImage(Some(&image));
        }
        None => {
            cover.setContentMode(UIViewContentMode::Center);
            cover.setImage(symbol("music.note", 20.0, mtm).as_deref());
            cover.setBackgroundColor(Some(&UIColor::tertiarySystemFillColor()));
            // SAFETY: a plain colour on the main thread.
            unsafe { cover.setTintColor(Some(&UIColor::secondaryLabelColor())) };
        }
    }
    constraints.push(cover.widthAnchor().constraintEqualToConstant(SHEET_COVER));
    constraints.push(cover.heightAnchor().constraintEqualToConstant(SHEET_COVER));
    header.addArrangedSubview(&cover);
    let texts = UIStackView::new(mtm);
    texts.setAxis(UILayoutConstraintAxis::Vertical);
    texts.setSpacing(2.0);
    let title = UILabel::new(mtm);
    title.setText(Some(&NSString::from_str(sheet.title)));
    let subtitle = UILabel::new(mtm);
    subtitle.setText(Some(&NSString::from_str(sheet.subtitle)));
    // SAFETY: system fonts and colours set on fresh labels on the main thread.
    unsafe {
        title.setFont(Some(&UIFont::systemFontOfSize_weight(17.0, 0.3)));
        subtitle.setFont(Some(&UIFont::systemFontOfSize_weight(14.0, 0.0)));
        subtitle.setTextColor(Some(&UIColor::secondaryLabelColor()));
    }
    texts.addArrangedSubview(&title);
    if !sheet.subtitle.is_empty() {
        texts.addArrangedSubview(&subtitle);
    }
    header.addArrangedSubview(&texts);
    constraints.push(header.heightAnchor().constraintEqualToConstant(SHEET_COVER + 12.0));
    stack.addArrangedSubview(&header);
    let line = UIView::new(mtm);
    line.setBackgroundColor(Some(&UIColor::separatorColor()));
    constraints.push(line.heightAnchor().constraintEqualToConstant(0.5));
    stack.addArrangedSubview(&line);
    stack.setCustomSpacing_afterView(10.0, &header);
    stack.setCustomSpacing_afterView(8.0, &line);

    // The rows: an icon in a column of its own, so every title starts at
    // the same place, and the title.
    for (index, item) in sheet.items.iter().enumerate() {
        let row = UIControl::new(mtm);
        row.setTag(index as isize);
        row.layer().setCornerRadius(12.0);
        row.setEnabled(item.enabled);
        if !item.enabled {
            row.setAlpha(0.4);
        }
        let color = if item.destructive {
            UIColor::systemRedColor()
        } else {
            UIColor::labelColor()
        };
        let icon = UIImageView::initWithImage(
            UIImageView::alloc(mtm),
            symbol_weighted(item.symbol, 19.0, UIImageSymbolWeight::Regular).as_deref(),
        );
        icon.setContentMode(UIViewContentMode::Center);
        icon.setUserInteractionEnabled(false);
        icon.setTranslatesAutoresizingMaskIntoConstraints(false);
        let label = UILabel::new(mtm);
        label.setText(Some(&NSString::from_str(item.title)));
        label.setUserInteractionEnabled(false);
        label.setTranslatesAutoresizingMaskIntoConstraints(false);
        // SAFETY: a system font and colours on fresh views on the main thread.
        unsafe {
            icon.setTintColor(Some(&color));
            label.setTextColor(Some(&color));
            label.setFont(Some(&UIFont::systemFontOfSize_weight(17.0, 0.0)));
        }
        row.addSubview(&icon);
        row.addSubview(&label);
        constraints.extend([
            row.heightAnchor().constraintEqualToConstant(SHEET_ROW),
            icon.leadingAnchor().constraintEqualToAnchor_constant(&row.leadingAnchor(), 8.0),
            icon.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()),
            icon.widthAnchor().constraintEqualToConstant(32.0),
            label.leadingAnchor().constraintEqualToAnchor_constant(&icon.trailingAnchor(), 14.0),
            label.trailingAnchor().constraintEqualToAnchor_constant(&row.trailingAnchor(), -8.0),
            label.centerYAnchor().constraintEqualToAnchor(&row.centerYAnchor()),
        ]);
        // SAFETY: the target lives as long as the sheet (kept in `SHEET`),
        // and each selector names one of its `(id sender)` methods.
        unsafe {
            row.addTarget_action_forControlEvents(
                Some(&target),
                sel!(vkFastRowDown:),
                UIControlEvents::TouchDown | UIControlEvents::TouchDragEnter,
            );
            row.addTarget_action_forControlEvents(
                Some(&target),
                sel!(vkFastRowUp:),
                UIControlEvents::TouchUpOutside
                    | UIControlEvents::TouchCancel
                    | UIControlEvents::TouchDragExit,
            );
            row.addTarget_action_forControlEvents(
                Some(&target),
                sel!(vkFastRowPick:),
                UIControlEvents::TouchUpInside,
            );
        }
        stack.addArrangedSubview(&row);
    }
    NSLayoutConstraint::activateConstraints(&NSArray::from_retained_slice(&constraints), mtm);

    ON_SHEET.set(Some(Box::new(on_pick)));
    SHEET.set(Some((vc.clone(), target)));
    // The topmost controller presents: the root one, unless it shows one.
    while let Some(next) = presenter.presentedViewController() {
        presenter = next;
    }
    presenter.presentViewController_animated_completion(&vc, true, None);
    true
}

fn symbol_weighted(name: &str, size: f64, weight: UIImageSymbolWeight) -> Option<Retained<UIImage>> {
    let config = UIImageSymbolConfiguration::configurationWithPointSize_weight(size, weight);
    UIImage::systemImageNamed_withConfiguration(&NSString::from_str(name), Some(&config))
}

// ----------------------------------------------------------------------------
// Native scrolling.

use std::cell::Cell;

use objc2::runtime::AnyObject;
use objc2_ui_kit::{
    UIGestureRecognizer, UIRefreshControl, UIResponder, UIScrollViewContentInsetAdjustmentBehavior,
    UIScrollViewIndicatorStyle,
};

/// A vertical list the app draws, scrolled by iOS.
#[derive(Clone, Copy, Debug)]
pub struct ScrollList {
    /// Stays the same for the same list from frame to frame.
    pub id: u64,
    /// The list's visible part in the window, in native points:
    /// `[x, y, width, height]`.
    pub frame: [f64; 4],
    /// The size of all of its contents, in native points.
    pub content: [f64; 2],
    /// Its scroll as the app drew it this frame, in native points.
    pub offset: [f64; 2],
    /// Pulling it down past its top refreshes it (iOS's own spinner shows
    /// there): `Some(loading)` says whether the app is reloading it now.
    /// `None`: it does not refresh.
    pub refresh: Option<bool>,
}

/// What [`scroll_lists`] tells the app.
#[derive(Clone, Debug, Default)]
pub struct ScrollUpdate {
    /// Lists the user scrolled since the last call, with their new scroll
    /// in native points: the app draws them there.
    pub moved: Vec<(u64, [f64; 2])>,
    /// A list is being dragged or still gliding: draw the next frame too.
    pub moving: bool,
    /// Lists the user pulled down to refresh: the app reloads them.
    pub refresh: Vec<u64>,
}

struct Scroller {
    id: u64,
    view: Retained<NativeScrollView>,
    /// The scroll last set or reported, to tell the user's own scrolling.
    known: CGPoint,
    /// Until when its indicator shows (it moved recently): touches on it go
    /// to the scroll view then, which lets the indicator be grabbed.
    shown_until: Option<std::time::Instant>,
    /// Its refresh spinner, while the list refreshes.
    refresh: Option<Retained<UIRefreshControl>>,
    /// When the spinner began the refresh the app was told of.
    refreshing_since: Option<std::time::Instant>,
}

/// The shortest time the refresh spinner turns, so a quick reload does not
/// only flash it.
const REFRESH_SHORTEST: std::time::Duration = std::time::Duration::from_millis(600);

/// Whether a scroll view is past one of its ends (pulled, bouncing back or
/// held open by its refresh spinner).
fn past_ends(view: &UIScrollView) -> bool {
    let y = view.contentOffset().y;
    let max = (view.contentSize().height - view.bounds().size.height).max(0.0);
    y < -0.5 || y > max + 0.5
}

/// How long an indicator stays after its list stopped, as iOS keeps it.
const INDICATOR_LINGERS: std::time::Duration = std::time::Duration::from_millis(900);
/// How wide the strip at a list's right edge is in which a shown indicator
/// takes touches.
const INDICATOR_REACH: f64 = 24.0;
/// The shortest thumb iOS draws, in points.
const INDICATOR_MIN_THUMB: f64 = 36.0;
/// How far above and below the thumb a touch still takes it.
const INDICATOR_SLACK: f64 = 12.0;

thread_local! {
    static SCROLLERS: RefCell<Vec<Scroller>> = const { RefCell::new(Vec::new()) };
    /// Swipes scroll only while the app drags nothing (a lifted row).
    static SCROLL_GESTURES: Cell<bool> = const { Cell::new(true) };
}

define_class!(
    // SAFETY: UIScrollView may be subclassed; the class adds no ivars and no
    // `Drop`, and it is only used on the main thread.
    #[unsafe(super(UIScrollView, UIView, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VkFastScrollView"]
    struct NativeScrollView;

    // SAFETY: `gestureRecognizerShouldBegin:` has UIKit's signature: a
    // gesture recognizer in, a BOOL out.
    impl NativeScrollView {
        /// The pan lives on the window's view (so taps still reach the app):
        /// it begins only over this list, mostly up or down, and not while
        /// the app drags something.
        /// Touches pass through to the window's view under it: the app
        /// gets its taps, and the pan (on that view) still scrolls this.
        /// Only a shown indicator takes the touches on it, so it can be
        /// grabbed and dragged, as in iOS.
        #[unsafe(method(hitTest:withEvent:))]
        #[allow(unsafe_code)]
        fn hit_test(&self, point: CGPoint, event: *mut AnyObject) -> *mut UIView {
            if !self.indicator_at(point) {
                return std::ptr::null_mut();
            }
            // SAFETY: the superclass answers the same message with a view
            // or nil.
            unsafe { msg_send![super(self), hitTest: point, withEvent: event] }
        }

        #[unsafe(method(gestureRecognizerShouldBegin:))]
        #[allow(unsafe_code)]
        fn should_begin(&self, recognizer: &UIGestureRecognizer) -> objc2::runtime::Bool {
            // SAFETY: the superclass answers the same message with a BOOL.
            let usual: objc2::runtime::Bool =
                unsafe { msg_send![super(self), gestureRecognizerShouldBegin: recognizer] };
            objc2::runtime::Bool::new(usual.as_bool() && self.pan_may_begin(recognizer))
        }
    }
);

impl NativeScrollView {
    /// Whether `point` (in this view, so with its scroll) is on the strip of
    /// its indicator while the indicator shows.
    fn indicator_at(&self, point: CGPoint) -> bool {
        let bounds = self.bounds();
        if point.x < bounds.origin.x + bounds.size.width - INDICATOR_REACH {
            return false;
        }
        // Only around the thumb, where iOS draws it: the rest of the edge
        // stays the app's (the rows' buttons there).
        let height = bounds.size.height;
        let content = self.contentSize().height;
        let scroll = content - height;
        if scroll <= 0.0 {
            return false;
        }
        let thumb = (height * height / content).max(INDICATOR_MIN_THUMB);
        let along = (bounds.origin.y / scroll).clamp(0.0, 1.0);
        let top = along * (height - thumb);
        let y = point.y - bounds.origin.y;
        if y < top - INDICATOR_SLACK || y > top + thumb + INDICATOR_SLACK {
            return false;
        }
        let now = std::time::Instant::now();
        SCROLLERS
            .try_with(|scrollers| {
                scrollers.try_borrow().is_ok_and(|scrollers| {
                    scrollers.iter().any(|scroller| {
                        std::ptr::eq::<NativeScrollView>(&*scroller.view, self)
                            && scroller.shown_until.is_some_and(|until| now < until)
                    })
                })
            })
            .unwrap_or(false)
    }

    fn pan_may_begin(&self, recognizer: &UIGestureRecognizer) -> bool {
        let pan = self.panGestureRecognizer();
        if !std::ptr::eq::<UIGestureRecognizer>(&**pan, recognizer) {
            return true;
        }
        if !SCROLL_GESTURES.get() {
            return false;
        }
        let Some(superview) = self.superview() else {
            return false;
        };
        let point = recognizer.locationInView(Some(&superview));
        let frame = self.frame();
        let inside = point.x >= frame.origin.x
            && point.y >= frame.origin.y
            && point.x < frame.origin.x + frame.size.width
            && point.y < frame.origin.y + frame.size.height;
        let velocity = pan.velocityInView(Some(&superview));
        let begins = inside && velocity.y.abs() >= velocity.x.abs();
        if begins {
            // From now on the app draws nothing on its own (UIKit tracks the
            // finger in a run loop mode winit's redraws do not run in): the
            // display link draws every frame until the list comes to rest.
            fast_frames_on(&superview);
        }
        begins
    }

    #[allow(unsafe_code)]
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
        // SAFETY: `initWithFrame:` is UIView's designated initializer and the
        // class adds no ivars to initialize.
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] }
    }
}

/// Lets swipes scroll the lists, or not (while the app drags a row).
pub fn set_scroll_gestures(enabled: bool) {
    SCROLL_GESTURES.set(enabled);
}

/// The lists the user scrolled since the last call (or [`scroll_lists`]),
/// with their scroll now, in native points. Call at the start of a frame, so
/// the frame draws them where iOS has them, not a frame late.
pub fn take_scroll_moves() -> Vec<(u64, [f64; 2])> {
    let now = std::time::Instant::now();
    SCROLLERS.with_borrow_mut(|scrollers| {
        let mut moves = Vec::new();
        for scroller in scrollers {
            let native = scroller.view.contentOffset();
            // Past an end, egui keeps its own scroll within the ends after
            // each frame: the list is put there again every frame, or frames
            // in which iOS did not move it jump back to the end.
            let moved = (native.y - scroller.known.y).abs() > 0.5;
            if scroller.known.y.is_finite() && (moved || past_ends(&scroller.view)) {
                moves.push((scroller.id, [native.x, native.y]));
                scroller.known = native;
                scroller.shown_until = Some(now + INDICATOR_LINGERS);
            }
        }
        moves
    })
}

/// Whether a list is being dragged, gliding or bouncing.
fn scrolling() -> bool {
    SCROLLERS
        .try_with(|scrollers| {
            scrollers.try_borrow().is_ok_and(|scrollers| {
                scrollers.iter().any(|scroller| {
                    let view = &scroller.view;
                    view.isTracking()
                        || view.isDragging()
                        || view.isDecelerating()
                        || past_ends(view)
                })
            })
        })
        .unwrap_or(false)
}

/// Scrolls the app's vertical lists the way iOS does (its drag, glide, edge
/// bounce and indicators): under each list a `UIScrollView` the size of it,
/// whose pan is moved onto the window's view, so taps still reach the app
/// and a swipe over the list is the system's. Call once a frame from the
/// main thread with every list on top in its place; views of lists no
/// longer given are removed.
///
/// A list the app scrolled itself (to a row, after its contents shrank) is
/// set to the app's scroll while the user is not touching it; one the user
/// scrolled comes back in [`ScrollUpdate::moved`].
pub fn scroll_lists(window: &RawWindowHandle, lists: &[ScrollList], dark: bool) -> ScrollUpdate {
    let mut update = ScrollUpdate::default();
    let Some(mtm) = MainThreadMarker::new() else {
        return update;
    };
    let RawWindowHandle::UiKit(handle) = window else {
        return update;
    };
    #[allow(unsafe_code)]
    // SAFETY: the handle is winit's live UIView of this window, which outlives
    // this call; it is only touched on the main thread.
    let view: &UIView = unsafe { handle.ui_view.cast::<UIView>().as_ref() };
    SCROLLERS.with_borrow_mut(|scrollers| {
        scrollers.retain(|scroller| {
            let keep = lists.iter().any(|list| list.id == scroller.id);
            if !keep {
                view.removeGestureRecognizer(&scroller.view.panGestureRecognizer());
                scroller.view.removeFromSuperview();
            }
            keep
        });
        for list in lists {
            let index = match scrollers.iter().position(|scroller| scroller.id == list.id) {
                Some(index) => index,
                None => {
                    let scroll = NativeScrollView::new(mtm);
                    scroll.setScrollsToTop(false);
                    scroll.setShowsHorizontalScrollIndicator(false);
                    scroll.setContentInsetAdjustmentBehavior(
                        UIScrollViewContentInsetAdjustmentBehavior::Never,
                    );
                    // Over the window's Metal layer (a sublayer of the
                    // view, which covered views put at the bottom), under
                    // the tab bar and the mini player.
                    let first = view.subviews().iter().find(|each| {
                        !scrollers.iter().any(|scroller| {
                            std::ptr::eq::<UIView>(&***scroller.view, &**each)
                        })
                    });
                    match first {
                        Some(first) => view.insertSubview_belowSubview(&scroll, &first),
                        None => view.addSubview(&scroll),
                    }
                    view.addGestureRecognizer(&scroll.panGestureRecognizer());
                    scrollers.push(Scroller {
                        id: list.id,
                        view: scroll,
                        known: CGPoint::new(f64::NAN, f64::NAN),
                        shown_until: None,
                        refresh: None,
                        refreshing_since: None,
                    });
                    scrollers.len() - 1
                }
            };
            let scroller = &mut scrollers[index];
            let scroll = &scroller.view;
            scroll.setIndicatorStyle(if dark {
                UIScrollViewIndicatorStyle::White
            } else {
                UIScrollViewIndicatorStyle::Black
            });
            let [x, y, width, height] = list.frame;
            let frame = CGRect::new(CGPoint::new(x, y), CGSize::new(width, height));
            if scroll.frame() != frame {
                scroll.setFrame(frame);
            }
            let content = CGSize::new(width, list.content[1].max(height));
            if scroll.contentSize() != content {
                scroll.setContentSize(content);
            }
            refresh(scroller, mtm, list, &mut update);
            let scroll = &scroller.view;
            let busy = scroll.isTracking()
                || scroll.isDragging()
                || scroll.isDecelerating()
                || past_ends(scroll);
            update.moving |= busy;
            let native = scroll.contentOffset();
            let near = |a: f64, b: f64| (a - b).abs() <= 0.5;
            let moved = !near(native.y, scroller.known.y) && scroller.known.y.is_finite();
            if busy || moved {
                scroller.shown_until = Some(std::time::Instant::now() + INDICATOR_LINGERS);
            }
            if moved {
                // The user moved it.
                update.moved.push((list.id, [native.x, native.y]));
                scroller.known = native;
            } else if !busy && !near(native.y.clamp(0.0, max_offset(scroll)), list.offset[1]) {
                // The app moved it (or it is new): follow the app.
                let offset = CGPoint::new(0.0, list.offset[1]);
                scroll.setContentOffset(offset);
                scroller.known = offset;
            } else {
                scroller.known = native;
            }
        }
    });
    update
}

/// How far `view` scrolls.
fn max_offset(view: &UIScrollView) -> f64 {
    (view.contentSize().height - view.bounds().size.height).max(0.0)
}

/// Keeps `list`'s refresh spinner: adds or removes it, tells the app when the
/// user pulled it, and lets it go once the app has reloaded.
fn refresh(scroller: &mut Scroller, mtm: MainThreadMarker, list: &ScrollList, update: &mut ScrollUpdate) {
    let scroll = &scroller.view;
    let Some(loading) = list.refresh else {
        if scroller.refresh.take().is_some() {
            scroll.setRefreshControl(None);
            scroller.refreshing_since = None;
        }
        return;
    };
    let control = scroller.refresh.get_or_insert_with(|| {
        let control = UIRefreshControl::new(mtm);
        scroll.setRefreshControl(Some(&control));
        control
    });
    if !control.isRefreshing() {
        scroller.refreshing_since = None;
        return;
    }
    match scroller.refreshing_since {
        None => {
            scroller.refreshing_since = Some(std::time::Instant::now());
            update.refresh.push(list.id);
        }
        Some(since) => {
            if !loading && since.elapsed() >= REFRESH_SHORTEST {
                control.endRefreshing();
                scroller.refreshing_since = None;
            }
        }
    }
}

// ----------------------------------------------------------------------------
// Frame rate.

use objc2::Message;
use objc2_foundation::{NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CADisplayLink, CAFrameRateRange};

define_class!(
    // SAFETY: NSObject has no subclassing requirements, the class adds no
    // ivars and no `Drop`, and it is only used on the main thread.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "VkFastFrameTicker"]
    struct FrameTicker;

    // SAFETY: the method has the `void (CADisplayLink *)` signature a display
    // link calls.
    impl FrameTicker {
        #[unsafe(method(vkFastTick:))]
        fn tick(&self, link: &CADisplayLink) {
            if WANT_FAST.get() || scrolling() {
                FAST.with_borrow(|fast| {
                    if let Some(fast) = fast {
                        fast.view.setNeedsDisplay();
                    }
                });
            } else {
                link.setPaused(true);
            }
        }
    }
);

impl FrameTicker {
    #[allow(unsafe_code)]
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: `init` is NSObject's designated initializer and the class
        // adds no ivars to initialize.
        unsafe { msg_send![Self::alloc(mtm), init] }
    }
}

struct Fast {
    link: Retained<CADisplayLink>,
    _ticker: Retained<FrameTicker>,
    view: Retained<UIView>,
}

thread_local! {
    static FAST: RefCell<Option<Fast>> = const { RefCell::new(None) };
    /// The app asks for full-rate frames.
    static WANT_FAST: Cell<bool> = const { Cell::new(false) };
}

/// Starts the display link that asks for a redraw of `view` at every refresh
/// of the screen, up to 120 Hz. It runs in every run loop mode, also while
/// UIKit tracks a finger on a scroll view, when nothing else asks winit to
/// draw; it pauses itself once nothing wants it.
fn fast_frames_on(view: &UIView) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    FAST.with_borrow_mut(|state| {
        let fast = state.get_or_insert_with(|| {
            let ticker = FrameTicker::new(mtm);
            #[allow(unsafe_code)]
            // SAFETY: the ticker answers `vkFastTick:` with the signature a
            // display link calls, and the link keeps it alive.
            let link = unsafe {
                CADisplayLink::displayLinkWithTarget_selector(&ticker, sel!(vkFastTick:))
            };
            link.setPreferredFrameRateRange(CAFrameRateRange {
                minimum: 80.0,
                maximum: 120.0,
                preferred: 120.0,
            });
            #[allow(unsafe_code)]
            // SAFETY: the main run loop and its common modes exist for the
            // whole life of the app.
            unsafe {
                link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes);
            }
            Fast {
                link,
                _ticker: ticker,
                view: view.retain(),
            }
        });
        if !std::ptr::eq::<UIView>(&*fast.view, view) {
            fast.view = view.retain();
        }
        if fast.link.isPaused() {
            fast.link.setPaused(false);
        }
    });
}

/// Draws at the screen's full rate (120 Hz on ProMotion) while `fast`: iOS
/// keeps a window that only asks for redraws at 60 Hz, whatever Info.plist
/// allows. Lists scrolled by iOS get full-rate frames by themselves. Call
/// from the main thread.
pub fn set_fast_frames(window: &RawWindowHandle, fast: bool) {
    WANT_FAST.set(fast);
    if !fast {
        // The display link pauses itself once no list moves either.
        return;
    }
    let RawWindowHandle::UiKit(handle) = window else {
        return;
    };
    #[allow(unsafe_code)]
    // SAFETY: the handle is winit's live UIView of this window, which outlives
    // this call; it is only touched on the main thread.
    let view: &UIView = unsafe { handle.ui_view.cast::<UIView>().as_ref() };
    fast_frames_on(view);
}
