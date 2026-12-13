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
const MINI_COVER: f64 = 40.0;
const MINI_BUTTON: f64 = 44.0;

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
    cover.layer().setCornerRadius(8.0);
    cover.setClipsToBounds(true);
    content.addSubview(&cover);

    let title = UILabel::new(mtm);
    let subtitle = UILabel::new(mtm);
    // SAFETY: system fonts set on fresh labels on the main thread.
    unsafe {
        title.setFont(Some(&UIFont::systemFontOfSize_weight(15.0, 0.3)));
        subtitle.setFont(Some(&UIFont::systemFontOfSize_weight(13.0, 0.0)));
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
            22.0,
            mtm,
        );
        mini.play
            .setImage_forState(image.as_deref(), UIControlState::Normal);
    }
    if mini.can_next != Some(player.can_next) {
        mini.can_next = Some(player.can_next);
        let image = symbol("forward.fill", 20.0, mtm);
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
                mini.cover.setImage(symbol("music.note", 18.0, mtm).as_deref());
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
    let text_x = inset + MINI_COVER + 12.0;
    let text_width = (play_x - 4.0 - text_x).max(0.0);
    mini.title.setFrame(CGRect::new(
        CGPoint::new(text_x, middle - 19.0),
        CGSize::new(text_width, 20.0),
    ));
    mini.subtitle.setFrame(CGRect::new(
        CGPoint::new(text_x, middle + 1.0),
        CGSize::new(text_width, 18.0),
    ));
}
