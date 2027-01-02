//! Shared lyric rendering for the right drawer and the immersive player view.
use crate::ui::spinner::Spinner;
use crate::{
    covers::cover_art::CoverCache,
    i18n::Language,
    lyrics::{Error, Lyrics, Source},
    model::{ArtistRef, Track},
    ui::flow::Rewrap,
    ui::icons::{self, Icon},
    ui::soft_text::{Look, Picture, Places},
    ui::theme,
};
use eframe::egui::{self, Align, Color32, FontId, Rect, Sense, emath::GuiRounding as _};
use std::sync::Arc;

#[derive(Debug, PartialEq)]
pub enum Action {
    Close,
    Fullscreen,
    Retry,
    /// Load the lyrics again from their sources.
    Reload,
    Settings,
    /// Show this source's lyrics of the playing track.
    Source(Source),
    Seek(f64),
    /// Open the playing track's album or single.
    Album,
    Artist(ArtistRef),
}
pub struct View<'a> {
    pub language: Language,
    pub track: Option<&'a Track>,
    pub lyrics: Option<&'a Lyrics>,
    pub error: Option<Error>,
    pub loading: bool,
    pub position: f64,
    pub playing: bool,
    pub fullscreen: bool,
    pub retry_allowed: bool,
    /// How much of the panel's cover, title and artists stands above the
    /// lines: 1 for all of it, 0 under the queue, which already shows the
    /// playing track, in between while the queue comes or goes.
    pub track_card: f32,
    /// The panel's lyrics are sliding in or changing height: the lines stand
    /// at the current one instead of scrolling to it.
    pub moving: bool,
    /// The window's own buttons at the top right of fullscreen lyrics: the
    /// lyrics' buttons stand in one row with them, on their left.
    pub window_buttons: Option<Rect>,
    /// The cover (fullscreen, or the panel's track card) keeps its place
    /// but is not drawn: the one flying there is on its way.
    pub hide_cover: bool,
    /// Seconds since fullscreen lyrics began to open: the lines rise into
    /// place one after another. `None` once they stand.
    pub entrance: Option<f32>,
    /// The room at the bottom where the hidden player bar slides in over the
    /// lines when the pointer comes (0 without it); the lines stay as they
    /// are under it. "Follow current line" stands above it: placed
    /// in it, the button brought the bar up under the pointer and rode away
    /// on it, then dropped back as the pointer followed and the bar left.
    pub hover_player_room: f32,
    /// Where the lyrics on screen, or being looked for, come from: named beside
    /// the title. `None` leaves the title alone.
    pub source: Option<Source>,
}
struct Row {
    /// Laid out in the size of [`laid_out`], not in the one on the screen.
    galley: Arc<egui::Galley>,
    /// What is drawn of it, made once the line comes into view and dropped
    /// far out of it, and where its letters stand.
    picture: Option<(Picture, Places)>,
    /// Its words go to other rows, for the lines got narrower or wider.
    rewrap: Option<Rewrap>,
    /// Where it is on the screen now, on its way too.
    top: f32,
    height: f32,
    gap: bool,
}
pub struct State {
    scroll_epoch: u64,
    scroll_ids: [Option<egui::Id>; 2],
    /// The lyrics, the size they are laid out in and whether the theme is
    /// light: with others, nothing stays.
    stamp: Option<(usize, u32, bool)>,
    /// The width the lines are wrapped to, in that size, and the pixels per
    /// point.
    wrapped: (f32, f32),
    rows: Vec<Row>,
    height: f32,
    follow: bool,
    /// The line the view last scrolled to: `Some(None)` is the top, before
    /// the first timed line; `None` asks to scroll again.
    followed: Option<Option<usize>>,
    last_position: Option<f64>,
    gap_clock: GapClock,
    /// The primary button went down on the lines, judged where they were
    /// at that moment: dragging a panel edge or the queue divider grows the
    /// lines under a press that began outside them.
    press_on_lines: bool,
    selection: Selection,
    /// How far left of the lines a press still selects their text: in
    /// fullscreen, the whole gap to the cover, so a press just left of the
    /// words is not lost on the empty space.
    select_reach: f32,
    /// Where the cover was drawn this frame: fullscreen, or the panel's
    /// track card.
    pub artwork: Option<Rect>,
    /// Where the fullscreen cover last came from, logged when it changes.
    cover_source: Option<&'static str>,
    highlight: Highlight,
    /// The view moves to the current line.
    glide: Option<Glide>,
    /// Where the view was last frame, exactly, if not where its area had it:
    /// the area takes that up with the next one.
    view: Option<f32>,
    /// The view's `entrance` this frame.
    entrance: Option<f32>,
    /// Fullscreen, the first frames stand at the current line without
    /// scrolling there: opened afresh, the lyrics rise into place already
    /// at it. More than one frame, because the first one does not know yet
    /// how tall the lines are, and a jump there would stop short.
    jump: u8,
    /// The line those frames stand at. Once another line comes, the view
    /// glides to it as always and stands by itself no more.
    jump_line: Option<Option<usize>>,
    /// No other line has come since.
    standing: bool,
    /// The panel's lines are sliding in ([`View::moving`]).
    moving: bool,
    /// The fullscreen cover on its way to the middle (no lines to show) or
    /// back. Kept by `reset`: a new track resets the view mid-way.
    centring: Option<Centring>,
}

/// How far the fullscreen cover has moved from its place left of the lines
/// to the middle: 0 left, 1 in the middle.
struct Centring {
    position: f32,
    tick: f64,
    /// The frame it was last drawn in: shown again after a gap (fullscreen
    /// opened anew), it stands where it belongs at once.
    frame: u64,
}

/// How long the fullscreen cover takes to move to the middle or back.
/// (At the default length of the fullscreen lyrics animations.)
const CENTRING_TIME: f64 = 0.45;

/// Moves the fullscreen cover towards the middle when there are no lines
/// (`centred`), or back; how far it is, eased.
fn centring(ctx: &egui::Context, slot: &mut Option<Centring>, centred: bool) -> f32 {
    let now = ctx.input(|input| input.time);
    let frame = ctx.cumulative_frame_nr();
    let target = if centred { 1.0 } else { 0.0 };
    let centring = slot.get_or_insert(Centring {
        position: target,
        tick: now,
        frame,
    });
    if frame > centring.frame + 1 {
        centring.position = target;
    } else {
        let step = crate::ui::animations::part_progress(
            crate::ui::animations::Kind::FullscreenLyrics,
            CENTRING_TIME as f32,
            (now - centring.tick).max(0.0) as f32,
        );
        centring.position = if target > centring.position {
            (centring.position + step).min(target)
        } else {
            (centring.position - step).max(target)
        };
    }
    centring.tick = now;
    centring.frame = frame;
    if centring.position != target {
        ctx.request_repaint();
    }
    egui::emath::easing::cubic_in_out(centring.position)
}

/// A line begins to come up this much before its words are sung: the soft
/// start of the movement would make it late. Seconds.
const AHEAD: f64 = 0.2;

/// What is left of a way of 1 after `t` seconds, and how fast that changes.
/// `speed` is how fast it changed at the start. It is the spring the lines move by in the iPhone's
/// application (0.6 s long, bounce 0.05), measured there frame by frame: a
/// quick start and a long soft end, with no stop when the next line comes
/// halfway.
fn spring(t: f64, speed: f64) -> (f64, f64) {
    const DURATION: f64 = 0.6;
    const DAMPING: f64 = 0.95;
    let natural = std::f64::consts::TAU / DURATION;
    let decay = DAMPING * natural;
    let swing = natural * (1.0 - DAMPING * DAMPING).sqrt();
    let (sin, cos) = (swing * t).sin_cos();
    let second = (speed + decay) / swing;
    let fall = (-decay * t).exp();
    let left = fall * (cos + second * sin);
    let change = fall * (swing * (second * cos - sin)) - decay * left;
    (left, change)
}

/// The view on its way to the line that is current now.
#[derive(Clone, Copy)]
struct Glide {
    target: f32,
    /// How far it was from there, and how fast it moved, at `since`.
    from: f64,
    speed: f64,
    since: f64,
}

impl Glide {
    /// From where the view stands, or goes on moving, to `target`.
    fn to(target: f32, offset: f32, before: Option<Self>, now: f64) -> Self {
        let (offset, speed) = before.map_or((f64::from(offset), 0.0), |before| before.at(now));
        Self {
            target,
            from: offset - f64::from(target),
            speed,
            since: now,
        }
    }

    /// The offset at `now`, and its speed in points per second.
    fn at(&self, now: f64) -> (f64, f64) {
        let t = (now - self.since).max(0.0);
        // The two halves of the movement are added up, for a way of no length
        // may still have a speed.
        let (left, change) = spring(t, 0.0);
        let (pushed, push) = {
            let (with, rate) = spring(t, 1.0);
            (with - left, rate - change)
        };
        (
            f64::from(self.target) + self.from * left + self.speed * pushed,
            self.from * change + self.speed * push,
        )
    }

    /// The offset at `now`, or `None` once it stands.
    fn moving(&self, now: f64) -> Option<f32> {
        let (offset, speed) = self.at(now);
        ((offset - f64::from(self.target)).abs() > 0.05 || speed.abs() > 1.0)
            .then_some(offset as f32)
    }
}

/// Which lines are lit as the current one: the current line fades in while
/// those before it fade out; every other line is plain. Kept here rather
/// than as egui animations per line, which only advance while a line is
/// drawn: a line that left the view still lit (a seek, a replay, other
/// lyrics) kept that value and flashed lit when it scrolled back in.
#[derive(Default)]
struct Highlight {
    current: Option<Lit>,
    /// More than one when lines follow each other quickly.
    fading: Vec<Lit>,
}

struct Lit {
    index: usize,
    /// How lit it was at `since`; it goes on from there, by the spring the
    /// view moves by. No `since` is at once.
    from: f32,
    since: Option<f64>,
}

impl Lit {
    fn progress(&self, now: f64) -> f32 {
        let done = self.since.map_or(1.0, |since| {
            1.0 - spring((now - since).max(0.0), 0.0).0 as f32
        });
        // What is left is less than a step of a colour.
        if done > 0.996 { 1.0 } else { done.max(0.0) }
    }
}

impl Highlight {
    /// Follows `active` at `now`; `animate` false lights it at once.
    fn update(&mut self, active: Option<usize>, now: f64, animate: bool) {
        if active == self.current.as_ref().map(|lit| lit.index) {
            return;
        }
        let since = animate.then_some(now);
        let next = active.map(|index| Lit {
            index,
            from: self.level(Some(index), now),
            since,
        });
        let left = std::mem::replace(&mut self.current, next).map(|lit| Lit {
            from: lit.from + (1.0 - lit.from) * lit.progress(now),
            index: lit.index,
            since,
        });
        self.fading
            .retain(|lit| animate && lit.progress(now) < 1.0 && Some(lit.index) != active);
        self.fading.extend(left.filter(|_| animate));
    }

    /// How lit the line at `index` is, from 0 to 1.
    fn level(&self, index: Option<usize>, now: f64) -> f32 {
        let Some(index) = index else { return 0.0 };
        if let Some(lit) = self.current.as_ref().filter(|lit| lit.index == index) {
            return lit.from + (1.0 - lit.from) * lit.progress(now);
        }
        self.fading
            .iter()
            .find(|lit| lit.index == index)
            .map_or(0.0, |lit| lit.from * (1.0 - lit.progress(now)))
    }

    fn animating(&self, now: f64) -> bool {
        self.current
            .iter()
            .chain(&self.fading)
            .any(|lit| lit.progress(now) < 1.0)
    }
}

/// Text selected by dragging over the lines: copied when the button is
/// let go, then fading away.
#[derive(Default)]
struct Selection {
    /// Where the press began and where the pointer is: (line, character).
    anchor: Option<(usize, usize)>,
    focus: (usize, usize),
    /// The press moved far enough to select rather than click.
    dragging: bool,
    /// When the selection was copied and began to fade.
    copied_at: Option<f64>,
    /// Whether the view followed the current line when the press began:
    /// it holds still while text is selected and follows again after.
    follow: bool,
}

/// How long a copied selection stays, then fades.
const SELECTION_HOLD: f64 = 0.2;
const SELECTION_FADE: f64 = 0.5;

impl Selection {
    /// The selected span, start first, while there is one.
    fn span(&self) -> Option<((usize, usize), (usize, usize))> {
        let anchor = self.anchor?;
        (self.dragging || self.copied_at.is_some()).then(|| {
            if anchor <= self.focus {
                (anchor, self.focus)
            } else {
                (self.focus, anchor)
            }
        })
    }

    /// How strongly the selection shows: fully while held, fading after it
    /// is copied.
    fn strength(&self, now: f64) -> f32 {
        match self.copied_at {
            None => 1.0,
            Some(at) => {
                let t = ((now - at - SELECTION_HOLD) / SELECTION_FADE).clamp(0.0, 1.0) as f32;
                1.0 - t * t * (3.0 - 2.0 * t)
            }
        }
    }
}

/// The selected text of `lines` between `start` and `end` (line, character),
/// lines joined by newlines; lines without words are left out.
fn selected_text(
    lines: &[crate::lyrics::Line],
    start: (usize, usize),
    end: (usize, usize),
) -> String {
    let mut parts = Vec::new();
    let count = (end.0 + 1).saturating_sub(start.0);
    for (index, line) in lines.iter().enumerate().skip(start.0).take(count) {
        let text = &line.text;
        if gap_marker(text) {
            continue;
        }
        let from = if index == start.0 { start.1 } else { 0 };
        let to = if index == end.0 { end.1 } else { usize::MAX };
        let part: String = text
            .chars()
            .skip(from)
            .take(to.saturating_sub(from))
            .collect();
        if !part.trim().is_empty() {
            parts.push(part);
        }
    }
    parts.join("\n")
}
impl Default for State {
    fn default() -> Self {
        Self {
            scroll_epoch: 0,
            scroll_ids: [None; 2],
            stamp: None,
            wrapped: (0.0, 0.0),
            rows: Vec::new(),
            height: 0.0,
            follow: true,
            followed: None,
            last_position: None,
            gap_clock: GapClock::default(),
            press_on_lines: false,
            selection: Selection::default(),
            select_reach: 0.0,
            artwork: None,
            cover_source: None,
            highlight: Highlight::default(),
            glide: None,
            entrance: None,
            jump: JUMP_FRAMES,
            jump_line: None,
            standing: true,
            view: None,
            moving: false,
            centring: None,
        }
    }
}
impl State {
    pub fn reset(&mut self) {
        let centring = self.centring.take();
        *self = Self {
            scroll_epoch: self.scroll_epoch.wrapping_add(1),
            scroll_ids: self.scroll_ids,
            centring,
            ..Self::default()
        };
    }

    /// Text is being selected, or what was copied still fades: replacing
    /// the lyrics now would take it from under the pointer.
    pub fn selecting(&self, ctx: &egui::Context) -> bool {
        self.selection.copied_at.is_some()
            || (self.selection.anchor.is_some()
                && ctx.input(|input| {
                    input.pointer.primary_down() || input.pointer.primary_released()
                }))
    }
}

#[derive(Default)]
struct GapClock {
    identity: Option<(usize, usize)>,
    elapsed: f64,
    last_frame: Option<f64>,
}
impl GapClock {
    fn advance(&mut self, identity: Option<(usize, usize)>, playing: bool, now: f64) -> f64 {
        if self.identity != identity {
            self.identity = identity;
            self.elapsed = 0.0;
            self.last_frame = None;
        }
        if identity.is_some()
            && playing
            && let Some(last) = self.last_frame
        {
            self.elapsed += (now - last).clamp(0.0, 0.1);
        }
        self.last_frame = Some(now);
        self.elapsed
    }
}

/// How much the current lyric line grows.
const ACTIVE_SCALE: f32 = 1.06;
/// The smallest and the largest text of fullscreen lyrics, and the one between
/// them they are laid out in.
const FULLSCREEN_SIZES: (f32, f32) = (24.0, 34.0);
const FULLSCREEN_TEXT: f32 = 28.0;
/// So many lines on each side of those in view have their pictures made
/// together with theirs, and so many keep them.
const PICTURES_AHEAD: usize = 4;
const PICTURES_KEPT: usize = 12;

/// Opening fullscreen lyrics, each visible line rises this far into place
/// and fades in, the next one a moment after it.
const ENTRANCE_RISE: f32 = 36.0;
/// How many frames fullscreen lyrics stand at the current line by
/// themselves once laid out afresh.
const JUMP_FRAMES: u8 = 3;
const ENTRANCE_DELAY: f32 = 0.12;
const ENTRANCE_STAGGER: f32 = 0.045;
const ENTRANCE_LINE: f32 = 0.5;
/// Lines further down the view rise with the last of these.
const ENTRANCE_STAGGERED: usize = 12;
/// When the last line stands, at the default length.
const ENTRANCE_TOTAL: f32 =
    ENTRANCE_DELAY + ENTRANCE_STAGGER * ENTRANCE_STAGGERED as f32 + ENTRANCE_LINE;

/// How much longer (above 1) or shorter than by default the entrance takes,
/// in step with the rest of the fullscreen lyrics animations.
fn entrance_scale() -> f32 {
    crate::ui::animations::scaled(crate::ui::animations::Kind::FullscreenLyrics).unwrap_or(1.0)
}

/// When the last line stands.
pub fn entrance_total() -> f32 {
    ENTRANCE_TOTAL * entrance_scale()
}

/// How far the `order`-th visible line has risen, `entrance` seconds into
/// opening: 0 still below and clear, 1 in place.
fn entrance_level(entrance: f32, order: usize) -> f32 {
    let entrance = entrance / entrance_scale();
    let start = ENTRANCE_DELAY + ENTRANCE_STAGGER * order.min(ENTRANCE_STAGGERED) as f32;
    egui::emath::easing::cubic_out(((entrance - start) / ENTRANCE_LINE).clamp(0.0, 1.0))
}

/// A line with no words: a pause the lyrics mark (LRCLIB writes a music
/// note), drawn as the animated dots.
fn gap_marker(text: &str) -> bool {
    let text = text.trim();
    matches!(text, "" | "..." | "…" | "•••")
        || text
            .chars()
            .all(|c| c.is_whitespace() || matches!(c, '♪' | '♫' | '♬' | '♩' | '🎵' | '🎶'))
}

fn dot_radius(size: f32, dot: usize, phase: Option<f64>) -> f32 {
    let pulse = phase.map_or(1.0, |seconds| {
        let angle = (seconds / 2.4 - dot as f64 / 3.0) * std::f64::consts::TAU;
        (0.85 + (angle.cos() + 1.0).powi(2) * 0.13) as f32
    });
    size * 0.13 * pulse
}

/// `backdrop` is the animated fullscreen background; without it, the
/// fullscreen view keeps its plain gradient.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut State,
    covers: &mut CoverCache,
    backdrop: Option<&mut crate::covers::backdrop::Backdrop>,
    view: View<'_>,
) -> Option<Action> {
    let t = |ru, en| view.language.text(ru, en);
    let mut action = None;
    state.artwork = None;
    state.entrance = view.entrance.filter(|_| view.fullscreen);
    state.moving = view.moving;
    let rect = ui.available_rect_before_wrap();
    let inset = if view.fullscreen { 32.0 } else { 0.0 };
    let header = Rect::from_min_max(
        rect.min + egui::vec2(inset, if view.fullscreen { 20.0 } else { 0.0 }),
        egui::pos2(
            (rect.right() - inset).min(
                view.window_buttons
                    .map_or(f32::INFINITY, |buttons| buttons.left() - 2.0),
            ),
            rect.top() + if view.fullscreen { 54.0 } else { 32.0 },
        ),
    );
    // The cover lists show (row, else album, else a found one); a found
    // cover stands for the album's too.
    let deezer_cover = view
        .track
        .and_then(crate::covers::cover_lookup::replacement);
    let shown_cover = view.track.and_then(crate::covers::cover_lookup::cover);
    let regular_cover = shown_cover.as_deref();
    let album_cover = if deezer_cover.is_some() {
        None
    } else {
        view.track
            .and_then(|track| track.album.as_ref()?.cover_url.as_deref())
    };
    let fullscreen_url = view.track.and_then(fullscreen_cover);
    let cover_url = if view.fullscreen {
        fullscreen_url.as_deref()
    } else {
        regular_cover
    };
    if view.fullscreen {
        // The album's cover comes large with the track's metadata; a list
        // row's copy is small.
        let source = match (album_cover, regular_cover) {
            (Some(_), _) => "album (large)",
            (None, Some(_)) => "track row (small; album cover not known yet)",
            (None, None) => "none",
        };
        if state.cover_source != Some(source) {
            crate::diagnostics::event("cover", &format!("fullscreen cover from {source}"));
            state.cover_source = Some(source);
        }
    } else {
        state.cover_source = None;
    }
    if view.fullscreen {
        let color = covers.header_color(ui.ctx(), cover_url, 512.0);
        let ground = backdrop
            .as_ref()
            .filter(|_| cover_url.is_some_and(|url| !covers.failed(url, 512.0)))
            .and_then(|backdrop| backdrop.ground(cover_url));
        match ground {
            Some(color) => {
                ui.painter().rect_filled(rect, 0.0, color);
            }
            None => background(ui.painter(), rect, color),
        }
        if let Some(backdrop) = backdrop {
            let image = covers.ready_image(ui.ctx(), cover_url, 512.0);
            backdrop.paint(ui, rect, cover_url, image, view.playing, true);
        }
    }
    let heading = Rect::from_min_size(
        header.min,
        egui::vec2(
            (header.width() - if view.fullscreen { 72.0 } else { 104.0 }).max(0.0),
            32.0,
        ),
    );
    let font = FontId::new(if view.fullscreen { 18.0 } else { 20.0 }, theme::semibold());
    let title = caption(
        ui,
        heading,
        t("Текст", "Lyrics"),
        font.clone(),
        ui.visuals().text_color(),
    );
    if let Some(shown) = view.source {
        let middle = title.center().y + capitals(ui, font);
        let room = Rect::from_x_y_ranges(
            title.right() + 6.0..=heading.right().max(title.right() + 6.0),
            middle - 12.0..=middle + 12.0,
        );
        if let Some(source) = source_list(ui, room, shown, view.language) {
            action = Some(Action::Source(source));
        }
    }
    let end = Rect::from_center_size(
        match view.window_buttons {
            // Spaced from Minimize as Reload is from this one.
            Some(buttons) => egui::pos2(buttons.left() - 16.0, buttons.center().y),
            None => header.right_center() - egui::vec2(14.0, 0.0),
        },
        egui::vec2(28.0, 28.0),
    );
    // Reload sits left of the close (or exit fullscreen) button.
    let reload = end.translate(egui::vec2(-34.0, 0.0));
    let can_reload = view.track.is_some() && !view.loading && view.retry_allowed;
    if ui
        .add_enabled_ui(can_reload, |ui| {
            icons::panel_button(
                ui,
                reload,
                Icon::Refresh,
                t("Обновить текст", "Reload lyrics"),
            )
        })
        .inner
        .clicked()
    {
        action = Some(Action::Reload);
    }
    if view.fullscreen {
        if icons::panel_button(
            ui,
            end,
            Icon::Collapse,
            t("Выйти из полноэкранного режима", "Exit fullscreen"),
        )
        .clicked()
        {
            action = Some(Action::Fullscreen);
        }
    } else {
        if icons::panel_button(ui, end, Icon::Close, t("Закрыть текст", "Close lyrics")).clicked()
        {
            action = Some(Action::Close);
        }
        if icons::panel_button(
            ui,
            end.translate(egui::vec2(-68.0, 0.0)),
            Icon::Expand,
            t("На весь экран", "Fullscreen lyrics"),
        )
        .clicked()
        {
            action = Some(Action::Fullscreen);
        }
    }
    let mut content = Rect::from_min_max(egui::pos2(rect.left(), header.bottom() + 12.0), rect.max);
    state.select_reach = 0.0;
    // With no lines to show, the fullscreen cover moves to the middle and
    // says why below the artists.
    let mut tail_opacity = None;
    let missing = view.fullscreen
        && view.track.is_some()
        && match view.lyrics {
            Some(lyrics) => lyrics.instrumental && lyrics.lines.is_empty(),
            None => !view.loading && view.error == Some(Error::NotFound),
        };
    if view.fullscreen {
        content = content.shrink2(egui::vec2(32.0, 12.0));
        let width = content.width().min(1280.0);
        content = Rect::from_center_size(content.center(), egui::vec2(width, content.height()));
        let gap = (width * 0.05).clamp(24.0, 64.0);
        let art_size = (width * 0.42)
            .min(512.0)
            .min((content.height() - 80.0).max(64.0));
        // With no lines, the cover glides to the middle (and back when
        // lines come), its title and artists with it.
        let centred = centring(ui.ctx(), &mut state.centring, missing);
        let artwork = Rect::from_min_size(
            egui::pos2(
                egui::lerp(
                    content.left()..=content.center().x - art_size * 0.5,
                    centred,
                ),
                content.center().y - (art_size + 64.0) * 0.5,
            ),
            egui::vec2(art_size, art_size),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(artwork), |ui| {
            if view.hide_cover {
                ui.set_invisible();
            }
            covers.show_high_resolution(ui, cover_url, regular_cover, art_size, 14);
        });
        state.artwork = Some(artwork);
        // Opening: the title, the artists and the reason under them rise
        // into place first, the lines after them.
        let rise = state
            .entrance
            .map_or(1.0, |entrance| entrance_level(entrance, 0));
        let lift = egui::vec2(0.0, ENTRANCE_RISE * (1.0 - rise));
        let opacity = ui.opacity();
        ui.set_opacity(opacity * rise);
        let title = view.track.map_or_else(
            || t("Выберите трек", "Choose a track").to_owned(),
            |track| track.display_title().into_owned(),
        );
        let title_rect = caption(
            ui,
            Rect::from_min_size(
                artwork.left_bottom() + egui::vec2(0.0, 16.0) + lift,
                egui::vec2(art_size, 28.0),
            ),
            &title,
            FontId::new(21.0, theme::semibold()),
            ui.visuals().text_color(),
        );
        let artist_rect = Rect::from_min_size(
            artwork.left_bottom() + egui::vec2(0.0, 47.0) + lift,
            egui::vec2(art_size, 22.0),
        );
        if let Some(track) = view.track {
            let art = album_link_response(ui, artwork, "artwork", view.language);
            // Right-clicked, the cover copies or saves the picture shown,
            // like a cover opened large from an album page. The line saying
            // how it went goes under the artists (and the reason, if any).
            if let (Some(art), Some(url)) = (&art, cover_url) {
                let below = if missing { 111.0 } else { 89.0 };
                let notice = crate::covers::image_menu::Notice {
                    at: artwork.left_bottom() + egui::vec2(0.0, below),
                    align: egui::Align2::LEFT_CENTER,
                };
                let title = format!("{} — {}", track.artist, track.display_title());
                crate::covers::image_menu::show_with_notice(
                    ui,
                    art,
                    covers.disk(),
                    url,
                    &title,
                    view.language,
                    notice,
                );
            }
            if art.is_some_and(|art| art.clicked())
                || album_link(ui, title_rect, "title", view.language)
            {
                action = Some(Action::Album);
            }
            if let Some(artist) = artist_links(ui, artist_rect, track, FontId::proportional(14.0)) {
                action = Some(Action::Artist(artist));
            }
        }
        if missing {
            let reason = if view.lyrics.is_some() {
                t("Инструментальный трек", "Instrumental track")
            } else {
                Error::NotFound.message(view.language)
            };
            caption(
                ui,
                Rect::from_min_size(
                    artwork.left_bottom() + egui::vec2(0.0, 78.0) + lift,
                    egui::vec2(art_size, 22.0),
                ),
                reason,
                FontId::proportional(14.0),
                theme::muted(),
            );
        }
        ui.set_opacity(opacity);
        // Where the cover rests beside the lines, wherever it is on its way.
        content.min.x = content.left() + art_size + gap;
        // What stands right of the cover shows as it moves away from there.
        tail_opacity = Some(ui.opacity());
        ui.set_opacity(ui.opacity() * (1.0 - centred));
        // Up to a few points short of the cover.
        state.select_reach = (gap - 4.0).max(0.0);
    } else if let Some(track) = view.track.filter(|_| view.track_card > 0.0) {
        let metadata = Rect::from_min_size(content.min, egui::vec2(content.width(), 52.0));
        // Coming or going, it shows down to where the lines start.
        let room = 62.0 * view.track_card;
        let (clip, opacity) = (ui.clip_rect(), ui.opacity());
        if view.track_card < 1.0 {
            ui.set_clip_rect(clip.intersect(metadata.with_max_y(metadata.top() + room)));
            ui.set_opacity(opacity * view.track_card);
        }
        let cover = Rect::from_min_size(metadata.min, egui::vec2(40.0, 40.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(cover), |ui| {
            if view.hide_cover {
                ui.set_invisible();
            }
            covers.show(ui, cover_url, 40.0);
        });
        state.artwork = Some(cover);
        // From the title's capitals to the artists' baseline, the same
        // space above and below inside the cover.
        let title_rect = caption_job(
            ui,
            Rect::from_min_size(
                metadata.min + egui::vec2(50.0, 0.0),
                egui::vec2((metadata.width() - 50.0).max(0.0), 20.0),
            ),
            theme::track_title(
                track,
                ui.visuals().text_color(),
                FontId::new(14.0, theme::semibold()),
            ),
        );
        if album_link(ui, cover, "cover", view.language)
            || album_link(ui, title_rect, "title", view.language)
        {
            action = Some(Action::Album);
        }
        let artists_line = Rect::from_min_size(
            metadata.min + egui::vec2(50.0, 22.0),
            egui::vec2((metadata.width() - 50.0).max(0.0), 20.0),
        );
        let badge = theme::explicit_badge(ui.ctx(), Some(track), 12.0);
        let artists_line = badge.map_or(artists_line, |size| {
            theme::paint_explicit_badge(
                &ui.painter()
                    .with_clip_rect(ui.clip_rect().intersect(artists_line)),
                Rect::from_center_size(
                    egui::pos2(artists_line.left() + size * 0.5, artists_line.center().y),
                    egui::vec2(size, size),
                ),
            );
            artists_line.with_min_x(
                (artists_line.left() + size + theme::EXPLICIT_GAP).min(artists_line.right()),
            )
        });
        if let Some(artist) = artist_links(ui, artists_line, track, FontId::proportional(12.0)) {
            action = Some(Action::Artist(artist));
        }
        ui.set_clip_rect(clip);
        ui.set_opacity(opacity);
        content.min.y += room;
    }
    if missing {
        // Said under the centred cover.
    } else if let Some(lyrics) = view.lyrics {
        if lyrics.instrumental && lyrics.lines.is_empty() {
            centered(
                ui,
                content,
                t("Инструментальный трек", "Instrumental track"),
            );
        } else {
            let size = if view.fullscreen {
                (content.width() * 0.06).clamp(FULLSCREEN_SIZES.0, FULLSCREEN_SIZES.1)
            } else {
                18.0
            };
            // Fullscreen: the lines and their scrollbar end as far above the
            // player as they start below the top of the screen.
            let mut area = content;
            if view.fullscreen {
                area.max.y = area.max.y.min(rect.bottom() - (area.top() - rect.top()));
            }
            if let Some(at) = lines(
                ui,
                state,
                area,
                lyrics,
                view.position,
                size,
                view.fullscreen,
                view.playing,
            ) {
                action = Some(Action::Seek(at));
            }
            // Selecting text holds the view still only for a moment: while
            // the selection is held and fades, the view will follow again by
            // itself, so it offers no button to.
            let returning = state.selection.anchor.is_some() && state.selection.follow;
            if !state.follow && !returning && lyrics.synced {
                let follow = Rect::from_center_size(
                    content.center_bottom() - egui::vec2(0.0, 20.0 + view.hover_player_room),
                    egui::vec2(content.width().min(220.0), 32.0),
                );
                let response = ui.put(
                    follow,
                    egui::Button::new(theme::on_primary_text(t(
                        "К текущей строке",
                        "Follow current line",
                    )))
                    .fill(theme::primary())
                    .corner_radius(8),
                );
                if response.clicked() {
                    state.follow = true;
                    state.followed = None;
                    response.surrender_focus();
                    action = None;
                }
            }
        }
    } else if view.loading {
        ui.put(content, Spinner::new());
    } else if let Some(error) = view.error {
        let center = content.center();
        ui.put(
            Rect::from_center_size(
                center - egui::vec2(0.0, 58.0),
                egui::vec2(content.width(), 88.0),
            ),
            theme::wrapped_body(
                ui,
                error.message(view.language),
                content.width(),
                Align::Center,
                theme::muted(),
            ),
        );
        if !matches!(error, Error::Auth | Error::Storage)
            && ui
                .add_enabled_ui(view.retry_allowed, |ui| {
                    ui.put(
                        Rect::from_center_size(
                            center + egui::vec2(0.0, 18.0),
                            egui::vec2(content.width().min(220.0), 36.0),
                        ),
                        egui::Button::new(theme::on_primary_text(t("Повторить", "Retry")))
                            .fill(theme::primary())
                            .corner_radius(8),
                    )
                })
                .inner
                .clicked()
        {
            action = Some(Action::Retry);
        }
        if ui
            .put(
                Rect::from_center_size(
                    center + egui::vec2(0.0, 64.0),
                    egui::vec2(content.width().min(220.0), 34.0),
                ),
                egui::Button::new(t("Настройки текстов", "Lyrics settings")).frame(false),
            )
            .clicked()
        {
            action = Some(Action::Settings);
        }
    } else {
        centered(
            ui,
            content,
            t(
                "Включите трек, чтобы увидеть текст.",
                "Play a track to see its lyrics.",
            ),
        );
    }
    if let Some(opacity) = tail_opacity {
        ui.set_opacity(opacity);
    }
    action
}

/// The mini player's lyrics in `rect`: the lines alone, or why there are
/// none. Returns the time of a line clicked.
pub fn compact(ui: &mut egui::Ui, state: &mut State, rect: Rect, view: View<'_>) -> Option<f64> {
    let t = |ru, en| view.language.text(ru, en);
    let Some(lyrics) = view.lyrics else {
        let text = if view.track.is_none() {
            t(
                "Включите трек, чтобы увидеть текст.",
                "Play a track to see its lyrics.",
            )
        } else if let Some(error) = view.error.filter(|_| !view.loading) {
            error.message(view.language)
        } else {
            ui.put(rect, Spinner::new());
            return None;
        };
        centered(ui, rect, text);
        return None;
    };
    if lyrics.instrumental && lyrics.lines.is_empty() {
        centered(ui, rect, t("Инструментальный трек", "Instrumental track"));
        return None;
    }
    // Too small for the "Follow current line" button: the lines scrolled
    // away follow the song again once the pointer leaves them.
    let over = ui.rect_contains_pointer(rect);
    if !state.follow && !over && !state.selecting(ui.ctx()) {
        state.follow = true;
        state.followed = None;
    }
    state.moving = false;
    lines(
        ui,
        state,
        rect,
        lyrics,
        view.position,
        COMPACT_SIZE,
        false,
        view.playing,
    )
}

/// Gives the lines in `rect`, drawn next, the pages' bar: thin and shown only
/// while the user scrolls, never while the lines follow the song.
fn fade_bar(ui: &egui::Ui, rect: Rect) {
    let wheel_here = ui.input(|input| {
        input
            .pointer
            .hover_pos()
            .is_some_and(|point| rect.contains(point))
            && input.events.iter().any(|event| {
                matches!(event, egui::Event::MouseWheel { delta, .. } if *delta != egui::Vec2::ZERO)
            })
    });
    theme::fade_next_scroll_bar_for_user(wheel_here);
}

/// The text size of the mini player's lyrics.
const COMPACT_SIZE: f32 = 16.0;

fn centered(ui: &mut egui::Ui, rect: Rect, text: &str) {
    ui.put(
        Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 72.0)),
        theme::wrapped_body(ui, text, rect.width(), Align::Center, theme::muted()),
    );
}

/// Paint one truncated line and return the rect its text occupies.
fn caption(ui: &mut egui::Ui, rect: Rect, text: &str, font: FontId, color: Color32) -> Rect {
    caption_job(
        ui,
        rect,
        egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color),
    )
}
fn caption_job(ui: &mut egui::Ui, rect: Rect, mut job: egui::text::LayoutJob) -> Rect {
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    let at = egui::pos2(rect.left(), rect.center().y - galley.size().y * 0.5);
    let text = Rect::from_min_size(at, galley.size()).intersect(rect);
    ui.painter()
        .with_clip_rect(ui.clip_rect().intersect(rect))
        .galley(at, galley, Color32::WHITE);
    text
}

/// How far below the middle of a line in `font` its capitals have theirs.
fn capitals(ui: &egui::Ui, font: FontId) -> f32 {
    let letter = ui
        .painter()
        .layout_no_wrap("H".to_owned(), font, Color32::PLACEHOLDER);
    letter.mesh_bounds.center().y - letter.size().y * 0.5
}

/// The name of the source the lyrics are from, at the left of `room` with its
/// capitals in the middle: a click lists the others. Returns the one picked.
fn source_list(ui: &mut egui::Ui, room: Rect, shown: Source, language: Language) -> Option<Source> {
    const PADDING: f32 = 6.0;
    const ARROW: f32 = 7.0;
    let label = language.text("Источник текста", "Lyrics source");
    let font = FontId::proportional(13.0);
    let around = PADDING * 2.0 + 5.0 + ARROW;
    let mut job = egui::text::LayoutJob::simple_singleline(
        shown.name().to_owned(),
        font.clone(),
        Color32::PLACEHOLDER,
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((room.width() - around).max(1.0));
    let name = ui.painter().layout_job(job);
    let plate = Rect::from_min_size(room.min, egui::vec2(name.size().x + around, room.height()));
    let response = ui
        .interact(plate, ui.id().with("lyrics-source"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let popup = egui::Popup::default_response_id(&response);
    let open = egui::Popup::is_id_open(ui.ctx(), popup);
    let lit = open || response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(plate, 7.0, theme::selected());
    }
    let color = if lit { theme::strong() } else { theme::muted() };
    let at = egui::pos2(
        plate.left() + PADDING,
        plate.center().y - name.size().y * 0.5 - capitals(ui, font),
    );
    ui.painter().galley(at, name, color);
    let arrow = egui::pos2(plate.right() - PADDING - ARROW * 0.5, plate.center().y);
    let points = [(-0.5, -0.25), (0.0, 0.25), (0.5, -0.25)]
        .map(|(x, y)| arrow + egui::vec2(x, y) * ARROW)
        .to_vec();
    ui.painter()
        .add(egui::Shape::line(points, egui::Stroke::new(1.4, color)));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ComboBox,
            ui.is_enabled(),
            format!("{label}: {}", shown.name()),
        )
    });
    // The list looks like what it opens over: fullscreen lyrics stay dark in
    // a light theme.
    let style = ui.style().clone();
    let picked = egui::Popup::menu(&response)
        .id(popup)
        .gap(6.0)
        .frame(egui::Frame::popup(&style))
        .show(|ui| {
            ui.set_style(style);
            ui.set_width(200.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            let mut picked = None;
            for source in Source::OFFERED {
                if theme::choice_item(ui, source.name(), source == shown).clicked() {
                    picked = Some(source);
                }
            }
            picked
        })
        .and_then(|shown| shown.inner);
    if !open {
        response.on_hover_text(label);
    }
    picked
}

/// The cover and the title open the track's album or single, like the player.
fn album_link(ui: &mut egui::Ui, rect: Rect, salt: &str, language: Language) -> bool {
    album_link_response(ui, rect, salt, language).is_some_and(|link| link.clicked())
}

fn album_link_response(
    ui: &mut egui::Ui,
    rect: Rect,
    salt: &str,
    language: Language,
) -> Option<egui::Response> {
    if !rect.is_positive() {
        return None;
    }
    let label = language.text("Открыть альбом / сингл", "Open album / single");
    let response = ui.interact(rect, ui.id().with(("lyrics-album", salt)), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, label));
    Some(
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label),
    )
}

/// Each artist name is its own link, vertically centred in `rect`.
fn artist_links(ui: &mut egui::Ui, rect: Rect, track: &Track, font: FontId) -> Option<ArtistRef> {
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(16.0);
    let line = Rect::from_center_size(rect.center(), egui::vec2(rect.width(), height));
    ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| {
        crate::ui::detail_ui::artist_links_with_font(ui, &track.artists, &track.artist, font)
    })
    .inner
}

#[allow(clippy::too_many_arguments)]
fn lines(
    ui: &mut egui::Ui,
    state: &mut State,
    rect: Rect,
    data: &Lyrics,
    position: f64,
    size: f32,
    fullscreen: bool,
    playing: bool,
) -> Option<f64> {
    let mut action = None;
    if state
        .last_position
        .is_some_and(|old| (position - old).abs() > 2.5)
    {
        state.follow = true;
        state.followed = None;
    }
    state.last_position = Some(position);
    // Only the wheel over the lines, or a press that began on them (a drag
    // of the lines or their scrollbar), leaves the current line. A button
    // held down elsewhere, such as on the seek bar, may pass over the lines.
    let manually_scrolling = ui.input(|input| {
        if input.pointer.primary_pressed() {
            let zone = rect.with_min_x(rect.left() - state.select_reach);
            state.press_on_lines = input
                .pointer
                .press_origin()
                .is_some_and(|start| zone.contains(start));
        } else if !input.pointer.primary_down() {
            state.press_on_lines = false;
        }
        let over = input
            .pointer
            .hover_pos()
            .is_some_and(|point| rect.contains(point));
        let wheel = input.events.iter().any(|event| {
            matches!(event, egui::Event::MouseWheel { delta, .. } if *delta != egui::Vec2::ZERO)
        });
        let dragged_here = input.pointer.primary_down()
            && state.press_on_lines
            && input
                .pointer
                .press_origin()
                .zip(input.pointer.interact_pos())
                .is_some_and(|(start, point)| {
                    start.x > rect.right() - 16.0 || point.distance(start) > 4.0
                });
        (over && wheel) || dragged_here
    });
    if manually_scrolling {
        state.follow = false;
    }
    let active = data.active_at(position + AHEAD);
    let gap = active.filter(|index| {
        data.lines
            .get(*index)
            .is_some_and(|line| gap_marker(&line.text))
    });
    let phase = state.gap_clock.advance(
        gap.map(|index| (data as *const Lyrics as usize, index)),
        playing,
        ui.input(|input| input.time),
    );
    // Wake exactly when the next line starts, instead of polling for it.
    if playing && data.synced {
        let next = data
            .lines
            .iter()
            .filter_map(|line| line.at)
            .map(|at| at - AHEAD)
            .find(|at| *at > position);
        if let Some(next) = next {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(
                    (next - position).max(0.01),
                ));
        }
    }
    let should_follow = state.follow && state.followed != Some(active);
    let now = ui.input(|input| input.time);
    // Scrolled by hand, or held still for a selection, it stops where it is.
    state.glide = state.glide.filter(|_| state.follow);
    let offset = state
        .glide
        .map(|glide| glide.moving(now).unwrap_or(glide.target))
        .or(state.view);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(rect));
        fade_bar(ui, rect);
        // A fresh identity also discards the previous track's animated target
        // and kinetic scrolling, which setting only the offset would retain.
        let mut area = egui::ScrollArea::vertical();
        if let Some(offset) = offset {
            area = area.vertical_scroll_offset(offset);
        }
        let mut moved = 0.0;
        let mut shown = theme::scroll_viewport(
            ui,
            // Dragging the lines selects their text; the wheel and the bar
            // scroll them.
            area.id_salt(("lyric-lines", fullscreen, state.scroll_epoch))
                .scroll_source(
                    egui::scroll_area::ScrollSource::SCROLL_BAR
                        | egui::scroll_area::ScrollSource::MOUSE_WHEEL,
                )
                .auto_shrink([false, false]),
            |ui, viewport| {
                let width = ui.available_width().max(1.0);
                let text = laid_out(size, fullscreen);
                let zoom = size / text;
                let stamp = (
                    data as *const Lyrics as usize,
                    text.to_bits(),
                    theme::is_light(),
                );
                let changed = state.stamp != Some(stamp);
                if changed {
                    state.selection = Selection::default();
                    state.rows.clear();
                    state.stamp = Some(stamp);
                }
                // Where the view is, and what stands still in it if it does
                // not follow the current line: the one in its middle.
                let stood = state
                    .view
                    .filter(|view| (view - viewport.top()).abs() < 1.0)
                    .unwrap_or(viewport.top());
                let middle = (!changed && !state.rows.is_empty()).then(|| {
                    let middle = stood + rect.height() * 0.5;
                    let index = state
                        .rows
                        .partition_point(|row| row.top + row.height < middle);
                    let index = index.min(state.rows.len() - 1);
                    (
                        index,
                        state.rows[index].top + state.rows[index].height * 0.5,
                    )
                });
                // Opening, the lines stand in their rows at once.
                let still = changed || state.moving || state.entrance.is_some();
                wrap_lines(ui, state, data, text, (width - 8.0) / zoom, (now, still));
                // `taller` is how much of the way to their last places is left
                // above the current line's middle.
                let (moving, taller) = place_lines(
                    state,
                    (zoom, if fullscreen { 24.0 } else { 16.0 }),
                    ui.ctx().pixels_per_point(),
                    now,
                    active,
                );
                if moving {
                    ui.ctx().request_repaint();
                }
                // Room after the last line.
                state.height += rect.height() * 0.16;
                // Other lyrics light their current line at once; within the
                // same lyrics it fades in as the last one fades out.
                let lit = active.filter(|_| data.synced);
                if changed {
                    state.highlight = Highlight::default();
                    state.highlight.update(lit, now, false);
                } else {
                    state.highlight.update(lit, now, true);
                }
                if state.highlight.animating(now) {
                    ui.ctx().request_repaint();
                }
                let (whole, _) = ui.allocate_exact_size(
                    egui::vec2(width, state.height.max(rect.height())),
                    Sense::hover(),
                );
                // Opened fullscreen, the lines rise in while the window may
                // still be turning fullscreen: they keep standing at theirs.
                if state.jump_line.is_some_and(|line| line != active) {
                    state.standing = false;
                }
                let jump = fullscreen
                    && state.follow
                    && state.standing
                    && (state.jump > 0 || state.entrance.is_some());
                if fullscreen {
                    state.jump = state.jump.saturating_sub(1);
                }
                if jump {
                    state.jump_line = Some(active);
                }
                let target = match active {
                    Some(index) => state
                        .rows
                        .get(index)
                        .map(|row| row.top + (row.height - rect.height()) * 0.5),
                    // Before the first timed line, such as after seeking back
                    // to the start: the top of the lyrics.
                    None => data.synced.then_some(0.0),
                };
                let target = target.filter(|_| state.follow).map(|target| {
                    let most = (whole.height() - rect.height()).max(0.0);
                    // Where the lines stand on whole pixels: they are not
                    // shifted to them once they have arrived.
                    let pixel = 1.0 / ui.ctx().pixels_per_point();
                    let top = (rect.top() - (target - taller).clamp(0.0, most))
                        .round_to_pixels(1.0 / pixel);
                    let last = rect.top() - top;
                    let last = if last > most { last - pixel } else { last };
                    (last + taller).max(0.0)
                });
                let view = match target {
                    Some(target) => {
                        let starts = should_follow || changed;
                        state.followed = Some(active);
                        if jump || state.moving {
                            state.glide = None;
                        } else if starts {
                            state.glide = Some(Glide::to(target, stood, state.glide, now));
                        } else if let Some(glide) = &mut state.glide {
                            // The line itself moved: what is left of the way
                            // to it stays the same.
                            glide.target = target;
                        }
                        // Standing at the line, it stays there, whatever
                        // becomes of the lines above it or of the window.
                        let on_way = state.glide.and_then(|glide| glide.moving(now));
                        if on_way.is_some() {
                            ui.ctx().request_repaint();
                        } else {
                            state.glide = None;
                        }
                        on_way.unwrap_or(target)
                    }
                    None => {
                        // Scrolled by hand: the offset follows what the lines
                        // above have grown by.
                        moved = middle.map_or(0.0, |(index, was)| {
                            let row = &state.rows[index];
                            row.top + row.height * 0.5 - was
                        });
                        rect.top() - whole.top() + moved
                    }
                };
                // The area still has the view where it was last frame, and
                // only ever on whole pixels; the lines are drawn where it
                // really is.
                let drift = rect.top() - view - whole.top();
                let drift = if drift.abs() < 0.01 { 0.0 } else { drift };
                let shown = (target.is_some() && drift != 0.0).then_some(view);
                if shown.is_some() && shown != state.view {
                    ui.ctx().request_repaint();
                }
                state.view = shown;
                let whole = whole.translate(egui::vec2(0.0, drift));
                let viewport = Rect::from_min_size(egui::pos2(0.0, view), rect.size());
                select_text(ui, state, data, rect, whole, zoom);
                let start = state
                    .rows
                    .partition_point(|row| row.top + row.height < viewport.top());
                let end = state
                    .rows
                    .partition_point(|row| row.top < viewport.bottom());
                draw_pictures(ui.ctx(), &mut state.rows, start..end, text, fullscreen);
                for index in start..end {
                    let row = &state.rows[index];
                    let line = Rect::from_min_size(
                        whole.min + egui::vec2(0.0, row.top),
                        egui::vec2(width, row.height),
                    );
                    let response = ui.interact(
                        line,
                        ui.id().with((stamp.0, index)),
                        if data.synced {
                            Sense::click()
                        } else {
                            Sense::hover()
                        },
                    );
                    // The current line grows a little and turns accent blue,
                    // easing in and out.
                    let current = state.highlight.level(Some(index), now);
                    let resting = if !data.synced || response.hovered() {
                        theme::tone(Color32::from_rgb(238, 241, 247))
                    } else {
                        theme::tone(Color32::from_gray(124))
                    };
                    let color = resting.lerp_to_gamma(theme::accent(), current);
                    let scale = 1.0 + (ACTIVE_SCALE - 1.0) * current;
                    paint_selection(ui, state, index, line, scale, zoom);
                    // Opening fullscreen: still rising into place.
                    let rise = state
                        .entrance
                        .map_or(1.0, |entrance| entrance_level(entrance, index - start + 1));
                    let mut painter = ui.painter().clone();
                    let line = if rise < 1.0 {
                        painter.multiply_opacity(rise);
                        line.translate(egui::vec2(0.0, ENTRANCE_RISE * (1.0 - rise)))
                    } else {
                        line
                    };
                    let row = &state.rows[index];
                    if row.gap {
                        let animated = data.synced && active == Some(index);
                        let center = line.min
                            + egui::vec2(
                                4.0 + size * scale * 0.18,
                                row.galley.size().y * zoom * 0.5 + 2.0,
                            );
                        for dot in 0..3 {
                            painter.circle_filled(
                                center + egui::vec2(dot as f32 * size * scale * 0.6, 0.0),
                                dot_radius(size * scale, dot, animated.then_some(phase)),
                                color,
                            );
                        }
                        if animated && playing {
                            ui.ctx().request_repaint();
                        }
                    } else if let Some((picture, places)) = &row.picture {
                        let origin = line.min + egui::vec2(4.0, 2.0);
                        // The part of a pixel it stands off goes apart: the
                        // rows are put on whole ones from there.
                        let whole_pixel = origin.round_to_pixels(painter.pixels_per_point());
                        let look = Look {
                            origin: whole_pixel,
                            zoom,
                            level: current,
                            largest: ACTIVE_SCALE,
                            drift: origin.y - whole_pixel.y,
                            color,
                        };
                        picture.paint(&painter, places, &look, |letter| {
                            row.rewrap
                                .as_ref()
                                .map_or(egui::Vec2::ZERO, |rewrap| rewrap.shift(letter, now))
                        });
                    } else {
                        // A line too large for a texture.
                        let at = line.min + egui::vec2(4.0, 2.0);
                        let mut words = egui::epaint::TextShape::new(at, row.galley.clone(), color)
                            .with_override_text_color(color);
                        words.transform(egui::emath::TSTransform::from_scaling(zoom));
                        words.pos = at;
                        painter.add(words);
                    }
                    if data.synced {
                        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                        // A drag that selected text is not a click to seek.
                        if response.clicked() && !state.selection.dragging {
                            action = data.lines[index].at;
                            state.follow = true;
                            state.followed = None;
                            response.surrender_focus();
                        }
                    }
                }
            },
        );
        if moved != 0.0 {
            // Beside what the wheel did in this frame.
            shown.state.offset.y = (shown.state.offset.y + moved).max(0.0);
            shown.state.store(ui.ctx(), shown.id);
            ui.ctx().request_repaint();
        }
        if let Some(previous) = state.scroll_ids[usize::from(fullscreen)].replace(shown.id)
            && previous != shown.id
        {
            ui.ctx()
                .data_mut(|data| data.remove::<egui::scroll_area::State>(previous));
        }
    });
    action
}

/// Follows a drag over the lines: the press marks where the selection
/// starts, moving past a few points selects up to the pointer, and letting
/// go copies the selected text, which then fades away.
fn select_text(
    ui: &egui::Ui,
    state: &mut State,
    data: &Lyrics,
    rect: Rect,
    whole: Rect,
    zoom: f32,
) {
    let (pressed, down, released, origin, pointer, now) = ui.input(|input| {
        (
            input.pointer.primary_pressed(),
            input.pointer.primary_down(),
            input.pointer.primary_released(),
            input.pointer.press_origin(),
            input.pointer.interact_pos(),
            input.time,
        )
    });
    let rows = &state.rows;
    let hit = |point: egui::Pos2| -> (usize, usize) {
        let Some(last) = rows.len().checked_sub(1) else {
            return (0, 0);
        };
        let y = point.y - whole.top();
        let index = rows
            .partition_point(|row| row.top + row.height <= y)
            .min(last);
        let row = &rows[index];
        if row.gap {
            return (index, 0);
        }
        let local = point - (whole.min + egui::vec2(4.0, row.top + 2.0));
        (index, row.galley.cursor_from_pos(local / zoom).index.0)
    };
    // The bar on the right edge scrolls; it does not select.
    let zone = rect.with_min_x(rect.left() - state.select_reach);
    let on_text = |point: egui::Pos2| zone.contains(point) && point.x < rect.right() - 16.0;
    let selection = &mut state.selection;
    if pressed && let Some(origin) = origin.filter(|origin| on_text(*origin)) {
        let start = hit(origin);
        let follow = if selection.copied_at.is_some() {
            selection.follow
        } else {
            state.follow
        };
        *selection = Selection {
            anchor: Some(start),
            focus: start,
            follow,
            ..Selection::default()
        };
    }
    if selection.anchor.is_some()
        && selection.copied_at.is_none()
        && let Some(point) = pointer
    {
        if down && !selection.dragging && origin.is_some_and(|origin| origin.distance(point) > 6.0)
        {
            selection.dragging = true;
        }
        if selection.dragging && (down || released) {
            selection.focus = hit(point);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
    }
    if released && selection.copied_at.is_none() {
        match selection.span() {
            Some((start, end)) if start != end => {
                let text = selected_text(&data.lines, start, end);
                if !text.is_empty() {
                    ui.ctx().copy_text(text);
                }
                selection.copied_at = Some(now);
            }
            // A click: no selection; the line under it seeks.
            _ => {
                let dragging = selection.dragging;
                *selection = Selection::default();
                selection.dragging = dragging;
            }
        }
    } else if !down && selection.copied_at.is_none() && selection.anchor.is_none() {
        selection.dragging = false;
    }
    if let Some(at) = selection.copied_at {
        if now - at >= SELECTION_HOLD + SELECTION_FADE {
            let follow = selection.follow;
            *selection = Selection::default();
            if follow {
                state.follow = true;
                state.followed = None;
            }
        } else {
            ui.ctx().request_repaint();
        }
    }
}

/// The size the lines are laid out in to be drawn in `size`. Fullscreen it
/// follows the window, and the text is only zoomed: laid out in every size on
/// the way, its letters would all be drawn anew for each, and hop.
fn laid_out(size: f32, fullscreen: bool) -> f32 {
    if fullscreen { FULLSCREEN_TEXT } else { size }
}

/// Wraps the lines to `width`, in the size they are laid out in. Words that
/// find themselves in another row go there from where they are, unless they are
/// to stand `still`.
fn wrap_lines(
    ui: &egui::Ui,
    state: &mut State,
    data: &Lyrics,
    size: f32,
    width: f32,
    (now, still): (f64, bool),
) {
    // Narrower by the active line's growth, so it keeps the same line breaks
    // when it grows.
    let width = (width / ACTIVE_SCALE).max(1.0);
    let pixels = ui.ctx().pixels_per_point();
    if state.rows.len() == data.lines.len() && state.wrapped == (width, pixels) {
        return;
    }
    let redraw = state.wrapped.1 != pixels;
    state.wrapped = (width, pixels);
    let format = theme::soft_text(size, pixels);
    let lay_out = |line: &crate::lyrics::Line| {
        let text = if gap_marker(&line.text) {
            "•••"
        } else {
            line.text.as_str()
        };
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), format.clone());
        job.wrap.max_width = width;
        ui.painter().layout_job(job)
    };
    if state.rows.len() != data.lines.len() {
        state.rows = data
            .lines
            .iter()
            .map(|line| Row {
                galley: lay_out(line),
                picture: None,
                rewrap: None,
                top: 0.0,
                height: 0.0,
                gap: gap_marker(&line.text),
            })
            .collect();
        return;
    }
    for (row, line) in state.rows.iter_mut().zip(&data.lines) {
        // One row that still has its room.
        if !redraw && row.galley.rows.len() == 1 && row.galley.size().x < width {
            continue;
        }
        let galley = lay_out(line);
        if let Some((picture, places)) = &mut row.picture
            && (redraw || !places.same_rows(&galley))
        {
            match picture.places(&galley) {
                Some(new) => {
                    row.rewrap = (!still && !redraw).then(|| {
                        let had = (places.at.as_slice(), places.height);
                        let has = (new.at.as_slice(), new.height);
                        Rewrap::new(had, has, row.rewrap.as_ref(), now)
                    });
                    *places = new;
                }
                None => row.picture = None,
            }
        }
        row.galley = galley;
    }
}

/// Puts the lines one under another, `zoom` times as large as they are laid
/// out, with `room` between them. Says whether any is still on its way to other
/// rows, and how much of that is left above the middle of the `active` one.
fn place_lines(
    state: &mut State,
    (zoom, room): (f32, f32),
    pixels: f32,
    now: f64,
    active: Option<usize>,
) -> (bool, f32) {
    let (mut moving, mut above, mut taller) = (false, 0.0, 0.0);
    state.height = 12.0;
    for (index, row) in state.rows.iter_mut().enumerate() {
        row.rewrap = row.rewrap.take().filter(|rewrap| rewrap.moving(now));
        let more = row.rewrap.as_ref().map_or(0.0, |rewrap| {
            moving = true;
            rewrap.taller(now) * zoom
        });
        if active == Some(index) {
            taller = above + more * 0.5;
        }
        above += more;
        row.top = state.height;
        // In the end they stand on whole pixels.
        row.height = (row.galley.size().y * zoom + room).round_to_pixels(pixels) + more;
        state.height += row.height;
    }
    (moving, taller)
}

/// Draws the pictures of the lines in view that have none, and of some around
/// them: the font's atlas is read once for all of those.
fn draw_pictures(
    ctx: &egui::Context,
    rows: &mut [Row],
    seen: std::ops::Range<usize>,
    size: f32,
    fullscreen: bool,
) {
    let pixels = ctx.pixels_per_point();
    let missing = |row: &Row| {
        !row.gap
            && row
                .picture
                .as_ref()
                .is_none_or(|(picture, _)| !picture.fits(pixels))
    };
    for (index, row) in rows.iter_mut().enumerate() {
        if index + PICTURES_KEPT < seen.start || index > seen.end + PICTURES_KEPT {
            row.picture = None;
            row.rewrap = None;
        }
    }
    if !rows[seen.clone()].iter().any(missing) {
        return;
    }
    let first = seen.start.saturating_sub(PICTURES_AHEAD);
    let last = (seen.end + PICTURES_AHEAD).min(rows.len());
    let rows: Vec<_> = rows[first..last]
        .iter_mut()
        .filter(|row| missing(row))
        .collect();
    let texts: Vec<_> = rows.iter().map(|row| row.galley.clone()).collect();
    let largest = if fullscreen {
        ACTIVE_SCALE * FULLSCREEN_SIZES.1 / FULLSCREEN_TEXT
    } else {
        ACTIVE_SCALE
    };
    let pictures = Picture::all(ctx, &texts, &theme::soft_text(size, pixels), largest);
    for (row, picture) in rows.into_iter().zip(pictures) {
        row.picture = picture.and_then(|picture| {
            let places = picture.places(&row.galley)?;
            Some((picture, places))
        });
    }
}

/// The selection's highlight behind line `index`, drawn at `line`, grown by
/// `scale` like the current line's text.
fn paint_selection(ui: &egui::Ui, state: &State, index: usize, line: Rect, scale: f32, zoom: f32) {
    let Some(((first, from), (last, to))) = state.selection.span() else {
        return;
    };
    let Some(row) = state.rows.get(index) else {
        return;
    };
    if index < first || index > last || row.gap {
        return;
    }
    let from = if index == first { from } else { 0 };
    let to = if index == last { to } else { usize::MAX };
    let strength = state.selection.strength(ui.input(|input| input.time));
    if from >= to || strength <= 0.0 {
        return;
    }
    let origin = line.min + egui::vec2(4.0, 2.0);
    let anchor = origin + egui::vec2(0.0, row.galley.size().y * zoom * 0.5);
    let grow = |point: egui::Pos2| anchor + (point - anchor) * scale;
    let color = theme::accent().gamma_multiply(0.38 * strength);
    let mut start = 0;
    for placed in &row.galley.rows {
        let count = placed.glyphs.len();
        let (low, high) = (from.max(start), to.min(start + count));
        if low < high {
            let first = &placed.glyphs[low - start];
            let last = &placed.glyphs[high - 1 - start];
            let left = origin.x + (placed.pos.x + first.pos.x) * zoom;
            let right = origin.x + (placed.pos.x + last.pos.x + last.advance_width) * zoom;
            let top = origin.y + placed.min_y() * zoom;
            let bottom = origin.y + placed.max_y() * zoom;
            let area =
                Rect::from_min_max(grow(egui::pos2(left, top)), grow(egui::pos2(right, bottom)));
            // A little room on each side, so letters do not touch its edges.
            ui.painter()
                .rect_filled(area.expand2(egui::vec2(4.0, 0.0)), 4.0, color);
        }
        start += placed.char_count_including_newline().0;
    }
}

fn background(painter: &egui::Painter, rect: Rect, color: Option<Color32>) {
    let tint = color.unwrap_or_else(|| theme::accent_tone(Color32::from_rgb(61, 91, 132)));
    let mix = |base: Color32, ratio: f32| {
        Color32::from_rgb(
            (f32::from(base.r()) * (1.0 - ratio) + f32::from(tint.r()) * ratio) as u8,
            (f32::from(base.g()) * (1.0 - ratio) + f32::from(tint.g()) * ratio) as u8,
            (f32::from(base.b()) * (1.0 - ratio) + f32::from(tint.b()) * ratio) as u8,
        )
    };
    let mut mesh = egui::Mesh::default();
    for (pos, color) in [
        (
            rect.left_top(),
            mix(theme::tone(Color32::from_rgb(43, 49, 61)), 0.22),
        ),
        (rect.right_top(), mix(theme::background(), 0.24)),
        (rect.right_bottom(), mix(theme::background(), 0.07)),
        (rect.left_bottom(), mix(theme::background(), 0.18)),
    ] {
        mesh.colored_vertex(pos, color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// The cover fullscreen lyrics show for a track: a found cover in place of
/// VK's stand-in, else the album's large cover, else the track row's own.
/// The app preloads the same one (`CoverCache::preload`).
pub(crate) fn fullscreen_cover(track: &Track) -> Option<String> {
    crate::covers::cover_lookup::large_cover(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_lines_rise_one_after_another_and_all_stand_by_the_end() {
        assert_eq!(entrance_level(0.0, 0), 0.0);
        let early = ENTRANCE_DELAY + ENTRANCE_LINE * 0.5;
        assert!(entrance_level(early, 0) > entrance_level(early, 1));
        assert!(entrance_level(early, 1) > entrance_level(early, 3));
        // Lines far down the view rise with the last staggered one.
        assert_eq!(
            entrance_level(early, ENTRANCE_STAGGERED),
            entrance_level(early, ENTRANCE_STAGGERED + 20)
        );
        for order in [0, 5, ENTRANCE_STAGGERED, 40] {
            assert_eq!(entrance_level(ENTRANCE_TOTAL, order), 1.0);
        }
    }

    fn draw(
        ctx: &egui::Context,
        state: &mut State,
        data: &Lyrics,
        time: f64,
        playing: bool,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 260.0),
                )),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                lines(
                    ui,
                    state,
                    ui.available_rect_before_wrap(),
                    data,
                    1.0,
                    18.0,
                    false,
                    playing,
                );
            },
        );
        output.textures_delta.clear();
        output
    }

    /// One frame of the lines with pointer `events`; returns the frame and
    /// the line time a click asked to seek to.
    fn frame_with(
        ctx: &egui::Context,
        state: &mut State,
        data: &Lyrics,
        time: f64,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<f64>) {
        let mut seek = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 260.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ui| {
                seek = lines(
                    ui,
                    state,
                    ui.available_rect_before_wrap(),
                    data,
                    1.0,
                    18.0,
                    false,
                    false,
                );
            },
        );
        output.textures_delta.clear();
        (output, seek)
    }

    fn button(pos: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn highlights(output: &egui::FullOutput) -> usize {
        output
            .shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::Rect(rect)
                    if rect.fill.a() > 0 && rect.corner_radius == 4.0.into())
            })
            .count()
    }

    #[test]
    fn dragging_over_lines_copies_the_text_and_the_highlight_fades() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        let data = crate::lyrics::test_data(4, true);
        let (output, _) = frame_with(&ctx, &mut state, &data, 1.0, Vec::new());
        let line = |label: &str| {
            texts(&output)
                .into_iter()
                .find(|(text, ..)| text == label)
                .unwrap()
                .1
        };
        let first = line("Synthetic lyric line 0");
        let second = line("Synthetic lyric line 1");
        // From just before "lyric" on the first line to the end of the second.
        let start = egui::pos2(first.left() + 82.0, first.center().y);
        let end = egui::pos2(second.right() + 2.0, second.center().y);
        let mut time = 1.1;
        frame_with(&ctx, &mut state, &data, time, button(start, true));
        let mut copied = None;
        for step in 1..=5 {
            time += 0.05;
            let point = start + (end - start) * (step as f32 / 5.0);
            let (output, _) = frame_with(
                &ctx,
                &mut state,
                &data,
                time,
                vec![egui::Event::PointerMoved(point)],
            );
            if step == 5 {
                assert!(highlights(&output) >= 2, "both lines highlighted");
            }
        }
        time += 0.05;
        let (output, seek) = frame_with(&ctx, &mut state, &data, time, button(end, false));
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command {
                copied = Some(text.clone());
            }
        }
        let copied = copied.expect("letting go copies the selection");
        assert!(
            copied.ends_with("line 0\nSynthetic lyric line 1"),
            "{copied:?}"
        );
        assert!(
            !copied.starts_with("Synthetic"),
            "only from where the drag began"
        );
        assert_eq!(seek, None, "a drag does not seek");
        // Still shown a moment, then faded away.
        let (output, _) = frame_with(&ctx, &mut state, &data, time + 0.1, Vec::new());
        assert!(highlights(&output) >= 2);
        let (output, _) = frame_with(
            &ctx,
            &mut state,
            &data,
            time + SELECTION_HOLD + SELECTION_FADE + 0.05,
            Vec::new(),
        );
        assert_eq!(highlights(&output), 0);
        assert!(state.selection.anchor.is_none());

        // A click on a timed line still seeks to it.
        let mut time = time + 2.0;
        let mut seek = None;
        for pressed in [true, false] {
            time += 0.05;
            seek = seek.or(frame_with(
                &ctx,
                &mut state,
                &data,
                time,
                button(second.center(), pressed),
            )
            .1);
        }
        assert_eq!(seek, data.lines[1].at);
        assert_eq!(
            selected_text(&data.lines, (0, 16), (1, 9)),
            "line 0\nSynthetic"
        );
    }

    fn texts(output: &egui::FullOutput) -> Vec<(String, Rect, Color32, f32)> {
        fn collect(shape: &egui::Shape, found: &mut Vec<(String, Rect, Color32, f32)>) {
            match shape {
                egui::Shape::Text(text) => {
                    let section = text.galley.job.sections.first();
                    found.push((
                        text.galley.text().to_owned(),
                        text.visual_bounding_rect(),
                        text.override_text_color
                            .or_else(|| section.map(|s| s.format.color))
                            .unwrap_or(text.fallback_color),
                        section.map_or(0.0, |s| s.format.font_id.size),
                    ));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, found)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        output
            .shapes
            .iter()
            .for_each(|shape| collect(&shape.shape, &mut found));
        found
    }

    #[test]
    fn the_current_line_grows_a_little_and_turns_accent_blue() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        let data = crate::lyrics::test_data(12, true);
        // Line 3 is current at 35 s; the change eases in over a quarter second.
        let frame = |state: &mut State, time: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 400.0),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        state,
                        ui.available_rect_before_wrap(),
                        &data,
                        35.0,
                        18.0,
                        false,
                        true,
                    );
                },
            );
            output.textures_delta.clear();
            output
        };
        let mut output = frame(&mut state, 1.0);
        // While it grows, the line stays put on the left and keeps its
        // wrapping; only its size changes, a little more each frame.
        let mut sizes = Vec::new();
        for tick in 1..10 {
            output = frame(&mut state, 1.0 + f64::from(tick) * 0.03);
            if let Some((_, rect, ..)) = texts(&output)
                .into_iter()
                .find(|(text, ..)| text == "Synthetic lyric line 3")
            {
                sizes.push(rect);
            }
        }
        let lefts: Vec<_> = sizes.iter().map(|rect| rect.left()).collect();
        assert!(
            lefts
                .windows(2)
                .all(|pair| (pair[0] - pair[1]).abs() < 0.01),
            "{lefts:?}"
        );
        assert!(
            sizes
                .windows(2)
                .all(|pair| pair[1].height() >= pair[0].height() - 0.01),
            "{sizes:?}"
        );
        for _ in 0..10 {
            output = frame(&mut state, 3.0);
        }
        let shown = texts(&output);
        let find = |line: &str| {
            shown
                .iter()
                .find(|(text, ..)| text == line)
                .cloned()
                .unwrap_or_else(|| panic!("missing {line}"))
        };
        let (_, current_rect, current_color, _) = find("Synthetic lyric line 3");
        let (_, other_rect, other_color, _) = find("Synthetic lyric line 5");
        assert_eq!(current_color, theme::accent());
        assert_ne!(other_color, theme::accent());
        let grown = current_rect.width() / other_rect.width();
        assert!((grown - ACTIVE_SCALE).abs() < 0.01, "{grown}");
        assert!(
            (current_rect.left() - other_rect.left()).abs() < 1.0,
            "grows from the left"
        );
    }

    #[test]
    fn a_button_held_down_elsewhere_passes_over_the_lines_without_leaving_the_current_line() {
        let data = crate::lyrics::test_data(80, true);
        let size = egui::vec2(600.0, 400.0);
        // The lines take the top 300 points; below them is, say, the seek bar.
        let area = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 300.0));
        let follows_after = |press: egui::Pos2| {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut state = State::default();
            let mut tick = 0;
            let mut frame = |state: &mut State, events: Vec<egui::Event>| {
                tick += 1;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        time: Some(f64::from(tick) * 0.1),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        lines(ui, state, area, &data, 35.0, 18.0, false, true);
                    },
                );
                output.textures_delta.clear();
            };
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut state, vec![egui::Event::PointerMoved(press)]);
            frame(&mut state, vec![button(press, true)]);
            for y in [250.0, 200.0, 150.0, 100.0] {
                let point = egui::pos2(press.x, y);
                frame(&mut state, vec![egui::Event::PointerMoved(point)]);
            }
            frame(&mut state, vec![button(egui::pos2(press.x, 100.0), false)]);
            state.follow
        };
        assert!(
            follows_after(egui::pos2(300.0, 350.0)),
            "a press below the lines that drifts over them"
        );
        assert!(
            !follows_after(egui::pos2(300.0, 280.0)),
            "dragging the lines themselves"
        );
    }

    #[test]
    fn widening_the_panel_under_the_pointer_keeps_following_the_current_line() {
        let data = crate::lyrics::test_data(80, true);
        let size = egui::vec2(800.0, 400.0);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut state = State::default();
        let mut tick = 0;
        let mut frame = |state: &mut State, left: f32, events: Vec<egui::Event>| {
            tick += 1;
            // The lines fill the panel from `left`: dragging its edge left
            // widens them under the press that started on the edge.
            let area = Rect::from_min_max(egui::pos2(left, 0.0), egui::pos2(800.0, 300.0));
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    lines(ui, state, area, &data, 35.0, 18.0, false, true);
                },
            );
            output.textures_delta.clear();
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let edge = egui::pos2(395.0, 150.0);
        frame(&mut state, 400.0, vec![egui::Event::PointerMoved(edge)]);
        frame(&mut state, 400.0, vec![button(edge, true)]);
        for left in [380.0, 340.0, 300.0, 260.0] {
            let point = egui::pos2(left - 5.0, 150.0);
            frame(&mut state, left, vec![egui::Event::PointerMoved(point)]);
            assert!(state.follow, "the lines grew under the pointer");
        }
        frame(
            &mut state,
            260.0,
            vec![button(egui::pos2(255.0, 150.0), false)],
        );
        assert!(state.follow);
    }

    #[test]
    fn seeking_before_the_first_timed_line_scrolls_back_to_the_top() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut state = State::default();
        // The first line starts at 0:10.
        let mut data = crate::lyrics::test_data(80, true);
        for line in &mut data.lines {
            line.at = line.at.map(|at| at + 10.0);
        }
        let size = egui::vec2(600.0, 400.0);
        let mut tick = 0;
        let mut show_at = |state: &mut State, position: f64| {
            let mut output = egui::FullOutput::default();
            for _ in 0..40 {
                tick += 1;
                output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        time: Some(f64::from(tick) * 0.1),
                        ..Default::default()
                    },
                    |ui| {
                        lines(ui, state, ui.max_rect(), &data, position, 18.0, false, true);
                    },
                );
                output.textures_delta.clear();
            }
            texts(&output)
        };
        let first = |shown: &[(String, Rect, Color32, f32)]| {
            shown
                .iter()
                .find(|(text, ..)| text == "Synthetic lyric line 0")
                .map(|(_, rect, ..)| rect.top())
        };
        assert_eq!(first(&show_at(&mut state, 500.0)), None, "scrolled down");
        let top = first(&show_at(&mut state, 5.0)).expect("back at the first line");
        assert!(top < 40.0, "the first line is at the top: {top}");
    }

    #[test]
    fn fullscreen_scrollbar_shows_only_for_the_user_not_while_following_the_song() {
        theme::fade_bars_in_tests(true);
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut state = State::default();
        let data = crate::lyrics::test_data(80, true);
        let size = egui::vec2(600.0, 400.0);
        let frame = |state: &mut State, time: f64, pointer: Option<egui::Pos2>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(time),
                    events: pointer.map(egui::Event::PointerMoved).into_iter().collect(),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        state,
                        ui.max_rect(),
                        &data,
                        35.0 + time * 20.0,
                        18.0,
                        true,
                        false,
                    );
                },
            );
            output.textures_delta.clear();
            output
        };
        // Visible fills along the bar's column, as tall boxes.
        let bars = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.left() > size.x - 20.0
                            && rect.fill.a() > 0
                            && rect.rect.height() > 20.0 =>
                    {
                        Some((rect.rect, rect.fill))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let mut idle = egui::FullOutput::default();
        for tick in 0..20 {
            idle = frame(
                &mut state,
                f64::from(tick) * 0.1,
                Some(egui::pos2(200.0, 200.0)),
            );
        }
        let mut hovered = egui::FullOutput::default();
        for tick in 20..40 {
            hovered = frame(
                &mut state,
                f64::from(tick) * 0.1,
                Some(egui::pos2(size.x - 7.0, 200.0)),
            );
        }
        let mut wheeled = egui::FullOutput::default();
        for tick in 40..42 {
            wheeled = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(f64::from(tick) * 0.1),
                    events: vec![
                        egui::Event::PointerMoved(egui::pos2(200.0, 200.0)),
                        egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: egui::vec2(0.0, -40.0),
                            modifiers: egui::Modifiers::NONE,
                            phase: egui::TouchPhase::Move,
                        },
                    ],
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        &mut state,
                        ui.max_rect(),
                        &data,
                        35.0,
                        18.0,
                        true,
                        false,
                    );
                },
            );
            wheeled.textures_delta.clear();
        }
        theme::fade_bars_in_tests(false);
        let (idle, hovered, wheeled) = (bars(&idle), bars(&hovered), bars(&wheeled));
        // Following the song (a new line every half second) leaves the bar
        // hidden; the pointer on it shows it with its track, and the
        // wheel shows the handle.
        let track =
            |found: &[(Rect, Color32)]| found.iter().any(|(rect, _)| rect.height() > size.y * 0.9);
        assert!(idle.is_empty(), "no bar while the lines follow: {idle:?}");
        assert!(track(&hovered), "the track shows on the bar: {hovered:?}");
        assert!(!wheeled.is_empty(), "the wheel shows the bar");
    }

    #[test]
    fn fullscreen_scrollbar_ends_as_far_from_the_bottom_as_it_starts_from_the_top() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut state = State::default();
        let data = crate::lyrics::test_data(80, true);
        let size = egui::vec2(1000.0, 600.0);
        let mut output = egui::FullOutput::default();
        for tick in 0..20 {
            output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(f64::from(tick) * 0.1),
                    events: vec![egui::Event::PointerMoved(egui::pos2(size.x - 43.0, 300.0))],
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &mut state,
                        &mut covers,
                        None,
                        View {
                            language: Language::English,
                            track: None,
                            lyrics: Some(&data),
                            error: None,
                            loading: false,
                            position: 0.0,
                            playing: false,
                            fullscreen: true,
                            retry_allowed: true,
                            track_card: 1.0,
                            moving: false,
                            window_buttons: None,
                            hide_cover: false,
                            entrance: None,
                            hover_player_room: 0.0,
                            source: None,
                        },
                    );
                },
            );
            output.textures_delta.clear();
        }
        // The bar's full-height track, shown under the pointer.
        let track = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.rect.width() < 20.0 && rect.rect.height() > size.y * 0.5 =>
                {
                    Some(rect.rect)
                }
                _ => None,
            })
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("the scrollbar track");
        let above = track.top();
        let below = size.y - track.bottom();
        assert!((above - below).abs() < 0.5, "{above} vs {below}");
    }

    #[test]
    fn the_follow_button_stands_above_the_hover_player() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut state = State::default();
        let data = crate::lyrics::test_data(40, true);
        let size = egui::vec2(1000.0, 600.0);
        let mut follow_button = |state: &mut State, room: f32| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        state,
                        &mut covers,
                        None,
                        View {
                            language: Language::English,
                            track: None,
                            lyrics: Some(&data),
                            error: None,
                            loading: false,
                            position: 0.0,
                            playing: false,
                            fullscreen: true,
                            retry_allowed: true,
                            track_card: 1.0,
                            moving: false,
                            window_buttons: None,
                            hide_cover: false,
                            entrance: None,
                            hover_player_room: room,
                            source: None,
                        },
                    );
                },
            );
            output.textures_delta.clear();
            texts(&output)
                .into_iter()
                .find(|(text, ..)| text == "Follow current line")
                .map(|(_, rect, ..)| rect.center().y)
        };
        follow_button(&mut state, 0.0);
        state.follow = false;
        let room = 90.0;
        let plain = follow_button(&mut state, 0.0).expect("the button");
        let above = follow_button(&mut state, room).unwrap();
        // Above the room the bar slides into, whether the bar is there or not.
        assert!((plain - above - room).abs() < 0.5, "{plain} {above}");
    }

    #[test]
    fn in_fullscreen_a_press_just_left_of_the_lines_selects_them_and_offers_no_follow_button() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut state = State::default();
        let data = crate::lyrics::test_data(12, true);
        let size = egui::vec2(1000.0, 600.0);
        let mut run = |state: &mut State, tick: u32, events: Vec<egui::Event>| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(f64::from(tick) * 0.05),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        state,
                        &mut covers,
                        None,
                        View {
                            language: Language::English,
                            track: None,
                            lyrics: Some(&data),
                            error: None,
                            loading: false,
                            position: 0.0,
                            playing: false,
                            fullscreen: true,
                            retry_allowed: true,
                            track_card: 1.0,
                            moving: false,
                            window_buttons: None,
                            hide_cover: false,
                            entrance: None,
                            hover_player_room: 0.0,
                            source: None,
                        },
                    );
                },
            );
            output.textures_delta.clear();
            output
        };
        let mut output = run(&mut state, 0, Vec::new());
        for tick in 1..6 {
            output = run(&mut state, tick, Vec::new());
        }
        let line = |label: &str| {
            texts(&output)
                .into_iter()
                .find(|(text, ..)| text == label)
                .unwrap()
                .1
        };
        let (first, third) = (
            line("Synthetic lyric line 1"),
            line("Synthetic lyric line 3"),
        );
        // A little left of the words, in the empty space before the cover,
        // dragged down to the middle of a lower line.
        let start = egui::pos2(first.left() - 14.0, first.center().y);
        let end = egui::pos2(third.center().x, third.center().y);
        // The view follows the current line again by itself after the
        // selection, so no "Follow current line" button shows meanwhile.
        let offers_follow = |output: &egui::FullOutput| {
            texts(output)
                .iter()
                .any(|(text, ..)| text == "Follow current line")
        };
        let mut tick = 10;
        run(&mut state, tick, button(start, true));
        for step in 1..=8 {
            tick += 1;
            let point = start + (end - start) * (step as f32 / 8.0);
            let output = run(&mut state, tick, vec![egui::Event::PointerMoved(point)]);
            assert!(!offers_follow(&output), "while selecting");
        }
        tick += 1;
        let output = run(&mut state, tick, button(end, false));
        assert!(!offers_follow(&output));
        let copied = output
            .platform_output
            .commands
            .iter()
            .find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            })
            .expect("the drag selected and copied the lines");
        assert!(
            copied.starts_with("Synthetic lyric line 1\nSynthetic lyric line 2\n"),
            "{copied:?}"
        );
        for _ in 0..20 {
            tick += 1;
            let output = run(&mut state, tick, Vec::new());
            assert!(!offers_follow(&output), "while it fades, and after");
        }
        assert!(state.follow);
    }

    #[test]
    fn fullscreen_cover_moves_to_the_middle_when_there_are_no_lines() {
        let track = Track {
            id: 7,
            owner_id: 1,
            artist: "Synthetic artist".into(),
            title: "Centred song".into(),
            subtitle: None,
            duration: 180,
            url: None,
            cover_url: None,
            artists: Vec::new(),
            album: None,
            library_liked: None,
            release_key: None,
            library_source_key: None,
            unavailable: None,
            added: None,
            explicit: false,
        };
        let lines = crate::lyrics::test_data(12, true);
        let mut instrumental = crate::lyrics::test_data(0, false);
        instrumental.instrumental = true;
        let width = 1000.0;
        let draw = |lyrics: Option<&Lyrics>, error: Option<Error>| {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut covers = CoverCache::new();
            let mut state = State::default();
            let mut output = egui::FullOutput::default();
            for tick in 0..3 {
                output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 600.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        ..Default::default()
                    },
                    |ui| {
                        show(
                            ui,
                            &mut state,
                            &mut covers,
                            None,
                            View {
                                language: Language::English,
                                track: Some(&track),
                                lyrics,
                                error,
                                loading: false,
                                position: 0.0,
                                playing: false,
                                fullscreen: true,
                                retry_allowed: true,
                                track_card: 1.0,
                                moving: false,
                                window_buttons: None,
                                hide_cover: false,
                                entrance: None,
                                hover_player_room: 0.0,
                                source: None,
                            },
                        );
                    },
                );
                output.textures_delta.clear();
            }
            texts(&output)
        };
        let title_left = |shown: &[(String, Rect, Color32, f32)]| {
            shown
                .iter()
                .find(|(text, ..)| text == "Centred song")
                .map(|(_, rect, ..)| rect.left())
                .expect("the title")
        };
        let with_lines = draw(Some(&lines), None);
        let beside = title_left(&with_lines);
        assert!(beside < width * 0.25, "beside the lines: {beside}");
        for (shown, reason) in [
            (
                draw(None, Some(Error::NotFound)),
                Error::NotFound.message(Language::English),
            ),
            (draw(Some(&instrumental), None), "Instrumental track"),
        ] {
            let left = title_left(&shown);
            assert!(left > width * 0.3, "the cover moves to the middle: {left}");
            let (_, said, ..) = shown
                .iter()
                .find(|(text, ..)| text == reason)
                .unwrap_or_else(|| panic!("missing {reason}"));
            assert!((said.left() - left).abs() < 1.0, "said under the cover");
            assert!(!shown.iter().any(|(text, ..)| text == "Retry"));
        }
    }

    #[test]
    fn playing_synced_lyrics_wake_when_the_next_line_starts() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        // Lines start every 10 s; at 33 s the next one is 7 s away.
        let data = crate::lyrics::test_data(12, true);
        let mut output = egui::FullOutput::default();
        for tick in 0..30 {
            output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 400.0),
                    )),
                    time: Some(f64::from(tick)),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        &mut state,
                        ui.max_rect(),
                        &data,
                        33.0,
                        18.0,
                        false,
                        true,
                    );
                },
            );
            output.textures_delta.clear();
        }
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        // A little before its words.
        assert!(
            (delay.as_secs_f64() - 7.0 + AHEAD).abs() < 0.05,
            "{delay:?}"
        );
    }

    #[test]
    fn fullscreen_lyrics_open_already_at_the_current_line() {
        for fullscreen in [false, true] {
            let ctx = egui::Context::default();
            let mut state = State::default();
            let data = crate::lyrics::test_data(40, true);
            // The clock stands still: no scroll animation can move.
            for _ in 0..4 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(300.0, 260.0),
                        )),
                        time: Some(0.0),
                        ..Default::default()
                    },
                    |ui| {
                        lines(
                            ui,
                            &mut state,
                            ui.available_rect_before_wrap(),
                            &data,
                            150.0,
                            18.0,
                            fullscreen,
                            false,
                        );
                    },
                );
                output.textures_delta.clear();
            }
            let id = state.scroll_ids[usize::from(fullscreen)].unwrap();
            let offset = egui::scroll_area::State::load(&ctx, id).unwrap().offset.y;
            let row = &state.rows[data.active_at(150.0).unwrap()];
            let middle = row.top + row.height * 0.5 - offset;
            if fullscreen {
                assert!((middle - 130.0).abs() < 2.0, "{middle}");
            } else {
                // The panel still glides there.
                assert_eq!(offset, 0.0);
            }
        }
    }

    /// The offset of the lines `seconds` after the start of a run, and how
    /// lit each of `watched` is.
    fn glide_frame(
        ctx: &egui::Context,
        state: &mut State,
        position: f64,
        seconds: f64,
        watched: &[usize],
    ) -> (f32, Vec<f32>) {
        let data = WATCHED.get_or_init(|| crate::lyrics::test_data(40, true));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(300.0, 260.0),
                )),
                time: Some(seconds),
                ..Default::default()
            },
            |ui| {
                let rect = ui.available_rect_before_wrap();
                lines(ui, state, rect, data, position, 18.0, false, true);
            },
        );
        output.textures_delta.clear();
        let id = state.scroll_ids[0].unwrap();
        let offset = egui::scroll_area::State::load(ctx, id).unwrap().offset.y;
        let lit = watched
            .iter()
            .map(|index| state.highlight.level(Some(*index), seconds))
            .collect();
        (offset, lit)
    }

    static WATCHED: std::sync::OnceLock<Lyrics> = std::sync::OnceLock::new();

    /// How much of its way a line had passed in a recording of the iPhone's
    /// application, `seconds` after it set off.
    const MEASURED: [(f64, f32); 8] = [
        (0.05, 0.097),
        (0.10, 0.286),
        (0.15, 0.477),
        (0.20, 0.636),
        (0.30, 0.844),
        (0.40, 0.941),
        (0.50, 0.980),
        (0.60, 0.995),
    ];

    #[test]
    fn a_line_comes_up_as_in_the_recording_and_lights_up_with_it() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        // Lines begin every ten seconds.
        for tick in 0..100 {
            glide_frame(&ctx, &mut state, 155.0, f64::from(tick) * 0.02, &[]);
        }
        let (rest, _) = glide_frame(&ctx, &mut state, 155.0, 3.0, &[]);
        // On whole pixels, where the lines stand.
        let middle = |state: &State, index: usize| {
            let row = &state.rows[index];
            (row.top + row.height * 0.5 - 130.0).round()
        };
        assert!((rest - middle(&state, 15)).abs() < 0.01);
        // Not yet, and then a little before the words.
        let (waits, _) = glide_frame(&ctx, &mut state, 159.75, 4.0, &[]);
        assert_eq!(waits, rest);
        let (first, lit) = glide_frame(&ctx, &mut state, 159.85, 5.0, &[15, 16]);
        assert_eq!((first, lit), (rest, vec![1.0, 0.0]));
        let way = middle(&state, 16) - rest;
        for (seconds, passed) in MEASURED {
            let (offset, lit) = glide_frame(&ctx, &mut state, 160.0, 5.0 + seconds, &[15, 16]);
            let part = (offset - rest) / way;
            assert!((part - passed).abs() < 0.01, "{seconds}: {part} {passed}");
            assert!((lit[1] - passed).abs() < 0.01, "{seconds}: {lit:?}");
            assert!((lit[0] + lit[1] - 1.0).abs() < 0.001);
        }
        glide_frame(&ctx, &mut state, 161.0, 6.5, &[]);
        let (end, lit) = glide_frame(&ctx, &mut state, 161.0, 6.6, &[15, 16]);
        assert!((end - rest - way).abs() < 0.01);
        assert_eq!(lit, [0.0, 1.0]);
        // Then nothing is drawn for it any more.
        assert!(state.glide.is_none() && !state.highlight.animating(6.6));
    }

    /// A line that had gone back to its size jumped by a pixel or two at the
    /// very end, and its letters blurred on the way: each is one picture now,
    /// whose place and size change by less and less.
    #[test]
    fn no_line_jumps_or_is_drawn_anew_as_it_comes_or_goes() {
        for scale in [1.0, 1.25, 1.5] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            ctx.set_pixels_per_point(scale);
            let mut data = crate::lyrics::test_data(40, true);
            for line in &mut data.lines {
                line.text += " with words enough for a second row of them";
            }
            let mut state = State::default();
            let mut frame = |position: f64, seconds: f64| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(310.0, 430.0),
                        )),
                        time: Some(seconds),
                        ..Default::default()
                    },
                    |ui| {
                        let rect = ui.available_rect_before_wrap();
                        let rect = rect.translate(egui::vec2(0.0, 0.3));
                        lines(ui, &mut state, rect, &data, position, 18.0, false, true);
                    },
                );
                output.textures_delta.clear();
                // The pictures, in pixels, by their textures.
                let shapes: std::collections::HashMap<_, Vec<_>> = output
                    .shapes
                    .iter()
                    .filter_map(|clipped| match &clipped.shape {
                        egui::Shape::Mesh(mesh) if mesh.texture_id != Default::default() => {
                            let corners = mesh.vertices.iter();
                            Some((
                                mesh.texture_id,
                                corners.map(|at| at.pos.to_vec2() * scale).collect(),
                            ))
                        }
                        _ => None,
                    })
                    .collect();
                let of = |line: usize| {
                    let (picture, _) = state.rows[line].picture.as_ref()?;
                    shapes.get(&picture.texture_id()).cloned()
                };
                [15, 16, 18].map(of)
            };
            for tick in 0..120 {
                frame(155.0, f64::from(tick) * 0.02);
            }
            let mut way = vec![frame(155.0, 4.0)];
            for tick in 0..150 {
                way.push(frame(160.0, 5.0 + f64::from(tick) / 60.0));
            }
            // The line that goes, the one that comes and one that only moves
            // along.
            for line in 0..3 {
                let steps: Vec<f32> = way
                    .windows(2)
                    .map(|pair| {
                        let [from, to] = [0, 1].map(|at| {
                            let corners = pair[at][line].as_ref();
                            corners.expect("a line in view has its picture")
                        });
                        from.iter()
                            .zip(to)
                            .map(|(from, to)| (*to - *from).length())
                            .fold(0.0, f32::max)
                    })
                    .collect();
                assert!(steps.iter().any(|step| *step > 1.0), "{steps:?}");
                for pair in steps[15..].windows(2) {
                    assert!(pair[1] <= pair[0] + 0.06, "{scale} {line}: {steps:?}");
                }
                assert!(steps[50..].iter().all(|step| *step < 0.1), "{steps:?}");
                assert_eq!(steps[149], 0.0);
            }
        }
    }

    /// Made narrower, the lines broke into other rows at once: words hopped,
    /// the lines under them too, and the view ran after the current one.
    #[test]
    fn in_a_window_made_narrower_words_go_to_their_rows_and_the_line_stands() {
        for (fullscreen, from, to) in [(false, 420.0, 220.0), (true, 560.0, 300.0)] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut data = crate::lyrics::test_data(40, true);
            for line in &mut data.lines {
                line.text += " with words enough for a second row of them";
            }
            let mut state = State::default();
            let mut frame = |width: f32, height: f32, seconds: f64| {
                let size = if fullscreen {
                    (width * 0.06).clamp(FULLSCREEN_SIZES.0, FULLSCREEN_SIZES.1)
                } else {
                    18.0
                };
                let screen = Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height));
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(seconds),
                        ..Default::default()
                    },
                    |ui| {
                        lines(ui, &mut state, screen, &data, 155.0, size, fullscreen, true);
                    },
                );
                output.textures_delta.clear();
                // The words by their pictures, and the current line's middle.
                let picture = state.rows[15].picture.as_ref();
                let picture = picture.map(|(picture, _)| picture.texture_id());
                let (mut words, mut middle) = (std::collections::HashMap::new(), None);
                let mut current = false;
                for clipped in &output.shapes {
                    match &clipped.shape {
                        egui::Shape::Mesh(mesh) => {
                            current = Some(mesh.texture_id) == picture;
                            for (word, corners) in mesh.vertices.chunks(4).enumerate() {
                                words.insert((mesh.texture_id, word), corners[0].pos);
                            }
                        }
                        egui::Shape::Text(text) if current => {
                            middle = Some(text.pos.y + text.galley.size().y * 0.5);
                            current = false;
                        }
                        _ => {}
                    }
                }
                let taller = state.rows[15]
                    .rewrap
                    .as_ref()
                    .map_or(0.0, |rewrap| rewrap.taller(seconds));
                (
                    words,
                    middle,
                    taller,
                    picture,
                    state.rows[15].galley.rows.len(),
                )
            };
            let mut seconds = 0.0;
            let mut before = frame(from, 430.0, seconds);
            for _ in 0..150 {
                seconds += 1.0 / 60.0;
                before = frame(from, 430.0, seconds);
            }
            let (rows, picture) = (before.4, before.3);
            let mut moved: f32 = 0.0;
            for tick in 1..=120 {
                seconds += 1.0 / 60.0;
                // A second of dragging, lower too, and then it stands.
                let share = (tick as f32 / 60.0).min(1.0);
                let next = frame(
                    egui::lerp(from..=to, share).round(),
                    egui::lerp(430.0..=330.0, share).round(),
                    seconds,
                );
                assert_eq!(next.3, picture, "its words are not drawn anew");
                for (word, at) in &next.0 {
                    if let Some(was) = before.0.get(word) {
                        let step = (*at - *was).length();
                        assert!(step < from * 0.2, "{word:?} hops by {step}");
                        moved = moved.max(step);
                    }
                }
                // The text stands in the upper part of its line's room, whose
                // middle is the view's. Its height is on the way too.
                let height = egui::lerp(430.0..=330.0, share).round();
                let lower = if fullscreen { 10.0 } else { 6.0 };
                let middle = next.1.unwrap() + lower - height * 0.5;
                assert!(middle.abs() <= next.2.abs() * 0.7 + 1.1, "{middle}");
                before = next;
            }
            if !fullscreen {
                assert!(before.4 > rows, "it takes more rows");
                assert!(moved > 4.0);
            }
            assert_eq!(before.0, frame(to, 330.0, seconds + 1.0).0, "it stands");
        }
    }

    #[test]
    fn lines_scrolled_by_hand_stay_in_a_resized_window_and_the_wheel_moves_them() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut data = crate::lyrics::test_data(40, true);
        for line in &mut data.lines {
            line.text += " with words enough for a second row of them";
        }
        let mut state = State::default();
        let mut tick = 0;
        let mut frame = |state: &mut State, width: f32, wheel: f32| {
            tick += 1;
            let screen = Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, 400.0));
            let mut events = vec![egui::Event::PointerMoved(egui::pos2(60.0, 200.0))];
            if wheel != 0.0 {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, wheel),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(tick) / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let rect = screen.translate(egui::vec2(0.0, 0.3));
                    lines(ui, state, rect, &data, 155.0, 18.0, false, true);
                },
            );
            output.textures_delta.clear();
            texts(&output)
                .into_iter()
                .map(|(text, rect, ..)| (text, rect.center().y))
                .collect::<Vec<_>>()
        };
        for _ in 0..150 {
            frame(&mut state, 420.0, 0.0);
        }
        frame(&mut state, 420.0, -7.3);
        assert!(!state.follow);
        let mut before = frame(&mut state, 420.0, 0.0);
        for _ in 0..40 {
            before = frame(&mut state, 420.0, 0.0);
        }
        let find = |shown: &[(String, f32)], line: &str| {
            shown.iter().find(|(text, _)| text == line).map(|(_, y)| *y)
        };
        let middle = |shown: &[(String, f32)]| {
            let near = |y: f32| (y - 200.0).abs();
            let line = shown.iter().min_by(|a, b| near(a.1).total_cmp(&near(b.1)));
            line.unwrap().clone()
        };
        // The wheel, turn after turn.
        let (line, was) = middle(&before);
        for _ in 0..6 {
            frame(&mut state, 420.0, -10.0);
        }
        for _ in 0..40 {
            before = frame(&mut state, 420.0, 0.0);
        }
        let now = find(&before, &line).unwrap();
        assert!((was - now - 60.0).abs() < 2.0, "{was} {now}");
        // Narrower: the line in the middle stays there.
        let (line, was) = middle(&before);
        for step in 1..=90 {
            let width = (420.0 - 4.0 * step as f32).max(220.0);
            let shown = frame(&mut state, width, 0.0);
            let now = find(&shown, &line).unwrap();
            assert!((now - was).abs() < 16.0, "{was} {now}");
        }
    }

    /// Quick words: the next line comes while the view still moves.
    #[test]
    fn a_line_that_comes_halfway_does_not_stop_the_movement() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        for tick in 0..100 {
            glide_frame(&ctx, &mut state, 155.0, f64::from(tick) * 0.02, &[]);
        }
        let frame = 1.0 / 120.0;
        let mut offsets = Vec::new();
        let mut levels: Vec<Vec<f32>> = Vec::new();
        for tick in 0..240 {
            // Three lines within a third of a second.
            let position = match tick {
                0..20 => 160.0,
                20..40 => 170.0,
                _ => 180.0,
            };
            // Further than a seek goes, as the lines of this text stand apart.
            state.last_position = Some(position);
            let seconds = 5.0 + f64::from(tick) * frame;
            let (offset, lit) = glide_frame(&ctx, &mut state, position, seconds, &[15, 16, 17, 18]);
            offsets.push(offset);
            levels.push(lit);
        }
        let speeds: Vec<_> = offsets.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let fastest = speeds.iter().copied().fold(0.0, f32::max);
        // It never halts on the way, nor jerks.
        assert!(speeds[5..60].iter().all(|speed| *speed > fastest * 0.05));
        for pair in speeds.windows(2) {
            assert!((pair[1] - pair[0]).abs() < fastest * 0.2, "{speeds:?}");
        }
        for pair in levels.windows(2) {
            for (before, after) in pair[0].iter().zip(&pair[1]) {
                assert!((before - after).abs() < 0.06, "{before} {after}");
            }
        }
        let row = &state.rows[18];
        let target = (row.top + row.height * 0.5 - 130.0).round();
        assert!((offsets[239] - target).abs() < 0.01);
        assert_eq!(levels[239], [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_new_line_while_fullscreen_lyrics_rise_in_is_glided_to() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        let data = crate::lyrics::test_data(40, true);
        let frame = |state: &mut State, position: f64, time: f64| {
            // The lines are still rising in.
            state.entrance = Some(0.2);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 260.0),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        state,
                        ui.available_rect_before_wrap(),
                        &data,
                        position,
                        18.0,
                        true,
                        true,
                    );
                },
            );
            output.textures_delta.clear();
            let id = state.scroll_ids[1].unwrap();
            egui::scroll_area::State::load(&ctx, id).unwrap().offset.y
        };
        for _ in 0..4 {
            frame(&mut state, 159.0, 0.0);
        }
        let standing = frame(&mut state, 159.0, 0.0);
        // The next line: the view sets off towards it, no jump.
        let first = frame(&mut state, 160.5, 0.0);
        let second = frame(&mut state, 160.5, 0.05);
        let row = &state.rows[16];
        let target = row.top + row.height * 0.5 - 130.0;
        assert!((first - standing).abs() < 1.0, "{standing} {first}");
        assert!(second > first && second < target - 1.0, "{second} {target}");
    }

    #[test]
    fn a_taller_fullscreen_view_keeps_the_line_in_its_middle() {
        let ctx = egui::Context::default();
        let mut state = State::default();
        let data = crate::lyrics::test_data(40, true);
        let frame = |state: &mut State, position: f64, time: f64, height: f32| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, height),
                    )),
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        state,
                        ui.available_rect_before_wrap(),
                        &data,
                        position,
                        18.0,
                        true,
                        true,
                    );
                },
            );
            output.textures_delta.clear();
            let id = state.scroll_ids[1].unwrap();
            egui::scroll_area::State::load(&ctx, id).unwrap().offset.y
        };
        for tick in 0..4 {
            frame(&mut state, 159.0, f64::from(tick) * 0.02, 260.0);
        }
        // The next line, glided to.
        for tick in 0..60 {
            frame(&mut state, 160.5, 1.0 + f64::from(tick) * 0.05, 260.0);
        }
        // The window grows taller only: the lines keep their layout.
        frame(&mut state, 160.5, 4.1, 500.0);
        let offset = frame(&mut state, 160.5, 4.1, 500.0);
        let row = &state.rows[16];
        let middle = row.top + row.height * 0.5 - offset;
        assert!((middle - 250.0).abs() < 2.0, "{middle}");
    }

    #[test]
    fn the_fullscreen_cover_glides_to_the_middle_and_stands_there_when_opened_anew() {
        let ctx = egui::Context::default();
        let mut slot = None;
        let mut at = |time: f64, centred: bool, draw: bool| {
            let mut value = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    time: Some(time),
                    ..Default::default()
                },
                |ui| {
                    if draw {
                        value = Some(centring(ui.ctx(), &mut slot, centred));
                    }
                },
            );
            output.textures_delta.clear();
            value
        };
        assert_eq!(at(0.0, false, true), Some(0.0));
        let midway = at(CENTRING_TIME / 2.0, true, true).unwrap();
        assert!(midway > 0.2 && midway < 0.8, "{midway}");
        // Turned back, it leaves from where it is.
        let back = at(CENTRING_TIME / 2.0 + 0.05, false, true).unwrap();
        assert!(back < midway && back > 0.0, "{back}");
        assert_eq!(at(2.0, true, true), Some(1.0));
        // Not drawn for a frame (fullscreen closed), then opened anew.
        at(2.1, false, false);
        assert_eq!(at(2.2, false, true), Some(0.0));
    }

    #[test]
    fn reset_clears_previous_timed_scroll_before_showing_plain_lyrics() {
        for fullscreen in [false, true] {
            let ctx = egui::Context::default();
            let mut state = State::default();
            let synced = crate::lyrics::test_data(40, true);
            let plain = crate::lyrics::test_data(40, false);
            let frame = |state: &mut State, data: &Lyrics, position: f64, time: f64| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(300.0, 260.0),
                        )),
                        time: Some(time),
                        ..Default::default()
                    },
                    |ui| {
                        lines(
                            ui,
                            state,
                            ui.available_rect_before_wrap(),
                            data,
                            position,
                            18.0,
                            fullscreen,
                            false,
                        );
                    },
                );
                output.textures_delta.clear();
            };
            for tick in 0..12 {
                frame(&mut state, &synced, 150.0, f64::from(tick) * 0.1);
            }
            let previous = state.scroll_ids[usize::from(fullscreen)].unwrap();
            assert!(
                egui::scroll_area::State::load(&ctx, previous)
                    .unwrap()
                    .offset
                    .y
                    > 200.0
            );

            state.reset();
            frame(&mut state, &plain, 0.0, 2.0);
            let current = state.scroll_ids[usize::from(fullscreen)].unwrap();
            assert_ne!(current, previous);
            assert_eq!(
                egui::scroll_area::State::load(&ctx, current)
                    .unwrap()
                    .offset
                    .y,
                0.0
            );
            assert!(egui::scroll_area::State::load(&ctx, previous).is_none());
        }
    }

    #[test]
    fn cover_title_and_artists_open_the_album_and_each_artist_in_both_layouts() {
        let track = Track {
            explicit: false,
            added: None,
            id: 5,
            owner_id: 4,
            artist: "First, Second".into(),
            title: "Linked song".into(),
            subtitle: None,
            duration: 180,
            url: None,
            cover_url: None,
            artists: vec![
                ArtistRef {
                    id: "first".into(),
                    name: "First".into(),
                },
                ArtistRef {
                    id: "second".into(),
                    name: "Second".into(),
                },
            ],
            album: None,
            library_liked: None,
            release_key: None,
            library_source_key: None,
            unavailable: None,
        };
        for fullscreen in [false, true] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut covers = CoverCache::new();
            let mut state = State::default();
            let mut time = 0.0;
            let mut frame = |events: Vec<egui::Event>| {
                time += 0.1;
                let mut action = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(if fullscreen { 1000.0 } else { 320.0 }, 600.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = show(
                            ui,
                            &mut state,
                            &mut covers,
                            None,
                            View {
                                language: Language::English,
                                track: Some(&track),
                                lyrics: None,
                                error: None,
                                loading: false,
                                position: 0.0,
                                playing: false,
                                fullscreen,
                                retry_allowed: true,
                                track_card: 1.0,
                                moving: false,
                                window_buttons: None,
                                hide_cover: false,
                                entrance: None,
                                hover_player_room: 0.0,
                                source: None,
                            },
                        );
                    },
                );
                output.textures_delta.clear();
                (output, action)
            };
            let click = |point: egui::Pos2| {
                [true, false].map(|pressed| {
                    vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]
                })
            };
            let (output, _) = frame(Vec::new());
            let text = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {label}"))
            };
            let title = text("Linked song");
            let second = text("Second");
            let cover = if fullscreen {
                title.left_top() - egui::vec2(-20.0, 40.0)
            } else {
                title.left_center() - egui::vec2(30.0, 0.0)
            };
            for (point, expected) in [
                (title.center(), Action::Album),
                (cover, Action::Album),
                (second.center(), Action::Artist(track.artists[1].clone())),
            ] {
                let [press, release] = click(point);
                frame(press);
                let (_, action) = frame(release);
                assert_eq!(
                    action,
                    Some(expected),
                    "fullscreen={fullscreen} at {point:?}"
                );
            }
        }
    }

    #[test]
    fn the_fullscreen_cover_offers_copy_and_save_on_a_right_click_and_still_opens_the_album() {
        let track = Track {
            explicit: false,
            added: None,
            id: 6,
            owner_id: 4,
            artist: "Synthetic artist".into(),
            title: "Menu song".into(),
            subtitle: None,
            duration: 180,
            url: None,
            cover_url: Some("https://images.example.test/cover.jpg".into()),
            artists: Vec::new(),
            album: None,
            library_liked: None,
            release_key: None,
            library_source_key: None,
            unavailable: None,
        };
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut state = State::default();
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.1;
            let mut action = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 600.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = show(
                        ui,
                        &mut state,
                        &mut covers,
                        None,
                        View {
                            language: Language::English,
                            track: Some(&track),
                            lyrics: None,
                            error: None,
                            loading: false,
                            position: 0.0,
                            playing: false,
                            fullscreen: true,
                            retry_allowed: true,
                            track_card: 1.0,
                            moving: false,
                            window_buttons: None,
                            hide_cover: false,
                            entrance: None,
                            hover_player_room: 0.0,
                            source: None,
                        },
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };
        let press = |point: egui::Pos2, button: egui::PointerButton, pressed: bool| {
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        let (output, _) = frame(Vec::new());
        let title = texts(&output)
            .into_iter()
            .find(|(text, ..)| text == "Menu song")
            .map(|(_, rect, ..)| rect)
            .expect("the title");
        let cover = title.left_top() - egui::vec2(-20.0, 40.0);
        let menu = |output: &egui::FullOutput| {
            let shown: Vec<String> = texts(output).into_iter().map(|(text, ..)| text).collect();
            ["Copy image", "Save as…"]
                .iter()
                .all(|item| shown.iter().any(|text| text == item))
        };
        assert!(!menu(&output));
        let secondary = egui::PointerButton::Secondary;
        frame(press(cover, secondary, true));
        let (_, action) = frame(press(cover, secondary, false));
        let (output, _) = frame(Vec::new());
        assert!(menu(&output), "a right click on the cover opens its menu");
        assert_eq!(action, None, "a right click does not open the album");
        // Escape closes the menu; a left click still opens the album.
        frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        let (output, _) = frame(Vec::new());
        assert!(!menu(&output));
        let primary = egui::PointerButton::Primary;
        frame(press(cover, primary, true));
        let (_, action) = frame(press(cover, primary, false));
        assert_eq!(action, Some(Action::Album));
    }

    fn radii(output: &egui::FullOutput) -> Vec<f32> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) => Some(circle.radius),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn synced_gap_breathes_in_sequence_and_freezes_on_pause_but_plain_lyrics_are_static() {
        for synced in [true, false] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut state = State::default();
            let mut data = crate::lyrics::test_data(3, synced);
            data.lines[0].text.clear();
            let start = draw(&ctx, &mut state, &data, 0.0, true);
            let mut later = start.clone();
            for frame in 1..=8 {
                later = draw(&ctx, &mut state, &data, f64::from(frame) * 0.1, true);
            }
            assert_eq!(radii(&start).len(), 3);
            if synced {
                assert_ne!(radii(&start), radii(&later));
                assert_ne!(radii(&later)[0], radii(&later)[1]);
                let paused = draw(&ctx, &mut state, &data, 5.0, false);
                let still = draw(&ctx, &mut state, &data, 10.0, false);
                assert_eq!(radii(&paused), radii(&still));
                assert_eq!(radii(&later), radii(&paused));
            } else {
                assert_eq!(radii(&start), radii(&later));
                assert!(radii(&later).windows(2).all(|pair| pair[0] == pair[1]));
                assert_eq!(state.gap_clock.elapsed, 0.0);
            }
        }
        // LRCLIB marks a pause with a music note: the same dots.
        for text in ["", "...", "…", "•••", "  ...  ", "♪", " ♪ ", "♫♪", "🎵"] {
            assert!(gap_marker(text), "{text:?}");
        }
        assert!(!gap_marker("A line..."));
        assert!(!gap_marker("♪ la la ♪"), "words stay words");
    }

    #[test]
    fn only_inactive_synced_lines_use_the_darker_color() {
        for synced in [true, false] {
            let ctx = egui::Context::default();
            let mut state = State::default();
            let data = crate::lyrics::test_data(3, synced);
            let output = draw(&ctx, &mut state, &data, 0.0, false);
            let colors: Vec<_> = texts(&output)
                .into_iter()
                .filter(|(text, ..)| text.starts_with("Synthetic lyric line"))
                .map(|(_, _, color, _)| color)
                .collect();
            assert_eq!(colors.len(), 3);
            // The current synced line is accent blue; plain lyrics have none.
            assert_eq!(
                colors[0],
                if synced {
                    theme::accent()
                } else {
                    Color32::from_rgb(238, 241, 247)
                }
            );
            assert_eq!(
                colors[1],
                if synced {
                    Color32::from_gray(124)
                } else {
                    Color32::from_rgb(238, 241, 247)
                }
            );
        }
    }

    #[test]
    fn a_line_that_left_the_view_still_lit_comes_back_plain() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut state = State::default();
        let data = crate::lyrics::test_data(40, true);
        let plain = theme::tone(Color32::from_gray(124));
        let run = |state: &mut State, frame: u32, position: f64| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 260.0),
                    )),
                    time: Some(f64::from(frame) / 60.0),
                    ..Default::default()
                },
                |ui| {
                    lines(
                        ui,
                        state,
                        ui.available_rect_before_wrap(),
                        &data,
                        position,
                        18.0,
                        false,
                        true,
                    );
                },
            );
            output.textures_delta.clear();
            output
                .shapes
                .into_iter()
                .find_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == "Synthetic lyric line 30" => {
                        text.override_text_color
                    }
                    _ => None,
                })
        };
        // Line 30 is current and lit; a seek back to the start takes the
        // view away from it at once, still lit.
        let mut lit = None;
        for frame in 0..60 {
            lit = run(&mut state, frame, 305.0).or(lit);
        }
        assert_eq!(lit, Some(theme::accent()));
        let mut after_seek = None;
        for frame in 60..120 {
            after_seek = run(&mut state, frame, 5.0);
        }
        assert_eq!(after_seek, None, "out of view once the scroll settles");
        // Playing on, the view reaches it again before it is current: it
        // comes into view plain, never lit.
        let mut seen = 0;
        for frame in 120..400 {
            let position = (5.0 + f64::from(frame - 120) * 2.0).min(295.0);
            if let Some(color) = run(&mut state, frame, position) {
                assert_eq!(color, plain, "frame {frame} at {position}");
                seen += 1;
            }
        }
        assert!(seen > 0, "line 30 came back into view");
    }
}
