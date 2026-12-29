//! The blocks of VK's music catalog on Explore: headings, tabs and cards.
//! Draws what the application gives it and tells what was clicked; the rows
//! of tracks are the application's own.
use eframe::egui::{self, Align, Color32, FontId, Layout, Rect, RichText, Sense, Stroke, Vec2};

use crate::{
    covers::cover_art::CoverCache,
    i18n::Language,
    ui::{
        carousel::carousel,
        cover_play::{self, PlayState, Playback},
        flow, home_ui,
        icons::{self, Icon},
        nav_pill, theme,
    },
    vk::api::{
        CatalogMix, ExploreBlock, ExploreCard, ExploreItems, ExploreLink, ExploreLook,
        ExploreSource, ExploreTarget,
    },
};

#[derive(Clone, PartialEq, Eq)]
pub enum Action {
    Open(ExploreTarget),
    /// Play an album or playlist without opening it, or pause and resume it.
    Play(ExploreTarget),
    PlayMix(CatalogMix, String),
}

pub struct View<'a> {
    pub language: Language,
    pub playback: Playback,
    /// The catalog mix that is current, and one on its way.
    pub active_mix: Option<&'a CatalogMix>,
    pub pending_mix: Option<&'a CatalogMix>,
    pub audible: bool,
}

impl View<'_> {
    fn mix_state(&self, mix: &CatalogMix) -> PlayState {
        PlayState::new(
            self.pending_mix == Some(mix),
            self.active_mix == Some(mix),
            self.audible,
        )
    }

    fn state(&self, target: &ExploreTarget) -> Option<PlayState> {
        match target {
            ExploreTarget::Album(album) | ExploreTarget::Playlist(album) => {
                Some(self.playback.state((album.owner_id, album.id)))
            }
            _ => None,
        }
    }
}

/// Between the blocks, and between a heading and its cards.
pub const BLOCK_GAP: f32 = 22.0;
pub const HEADING_GAP: f32 = 10.0;

const TAB_HEIGHT: f32 = 32.0;

/// The catalog's tabs in a row, wrapped where the window is narrow. The pill
/// under the open one moves to the one clicked.
pub fn tabs(ui: &mut egui::Ui, tabs: &[ExploreLink], selected: usize) -> Option<usize> {
    let group = egui::Id::new("explore-tabs");
    let mut clicked = None;
    nav_pill::begin(ui, group);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (index, tab) in tabs.iter().enumerate() {
            let font = FontId::new(15.0, theme::semibold());
            let galley = ui
                .painter()
                .layout_no_wrap(tab.title.clone(), font, Color32::PLACEHOLDER);
            let size = egui::vec2(galley.size().x + 28.0, TAB_HEIGHT);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            let open = index == selected;
            let radius = TAB_HEIGHT * 0.5;
            if open {
                nav_pill::select(ui, group, response.id, rect, radius);
            } else if response.hovered() || response.has_focus() {
                nav_pill::hover(ui, group, rect, radius, theme::panel_hover());
            }
            let covered = nav_pill::coverage(ui.ctx(), group, rect, open);
            let text = ui.visuals().text_color();
            let color = nav_pill::blend(theme::muted(), theme::on_active(text), covered);
            ui.painter()
                .galley(rect.center() - galley.size() * 0.5, galley, color);
            response.widget_info(|| {
                egui::WidgetInfo::selected(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    open,
                    &tab.title,
                )
            });
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                clicked = Some(index);
            }
        }
    });
    nav_pill::finish(ui, group, theme::active());
    clicked
}

/// A block's name with "Show all" beside it. Returns whether that was clicked.
pub fn heading(ui: &mut egui::Ui, language: Language, block: &ExploreBlock) -> bool {
    if block.title.is_empty() && block.all.is_none() {
        return false;
    }
    let all = block
        .all
        .is_some()
        .then(|| language.text("Показать все", "Show all"));
    let clicked = crate::ui::detail_ui::heading_with_link(ui, "explore-heading", &block.title, all);
    if !block.subtitle.is_empty() {
        theme::inset_heading(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&block.subtitle).small().color(theme::muted()))
                    .truncate()
                    .selectable(false),
            )
        });
    }
    ui.add_space(HEADING_GAP);
    clicked
}

/// How the cards of a kind stand: at least `width` wide and, if they
/// `stretch`, sharing the room between them; `rows` of them in one line that
/// slides.
struct Shape {
    width: f32,
    stretch: bool,
    /// Never more columns than cards: a lone banner takes the whole row.
    fill: bool,
    rows: usize,
    gap: Vec2,
    height: fn(f32) -> f32,
}

const fn shape(width: f32, height: fn(f32) -> f32) -> Shape {
    Shape {
        width,
        stretch: true,
        fill: false,
        rows: 1,
        gap: Vec2::new(14.0, 14.0),
        height,
    }
}

/// Picture cards of Home, as large as there.
const POSTER: Shape = Shape {
    stretch: false,
    gap: Vec2::new(12.0, 12.0),
    ..shape(home_ui::COLLECTION_SIZE.x, |_| home_ui::COLLECTION_SIZE.y)
};
const COVER: Shape = shape(160.0, |width| cover_edge(width) + 65.0);
const ROUND: Shape = shape(136.0, |width| round_edge(width) + 62.0);
const BANNER: Shape = Shape {
    fill: true,
    ..shape(400.0, |width| (width * 0.42).clamp(150.0, 230.0))
};
const CHIP: Shape = Shape {
    rows: 2,
    gap: Vec2::new(12.0, 8.0),
    ..shape(230.0, |_| CHIP_HEIGHT)
};
const MIX: Shape = Shape {
    rows: 2,
    gap: home_ui::TILE_GAP,
    ..shape(home_ui::TILE_SIZE.x, |_| home_ui::TILE_SIZE.y)
};
const CHIP_HEIGHT: f32 = 64.0;

fn cover_edge(width: f32) -> f32 {
    (width - 24.0).clamp(1.0, 200.0)
}

fn round_edge(width: f32) -> f32 {
    (width - 20.0).clamp(1.0, 150.0)
}

/// The cards of a block in a sliding row, or all of them down the page when
/// it is a list. `draw` fills the place of a card.
fn arrange(
    ui: &mut egui::Ui,
    language: Language,
    block: &ExploreBlock,
    count: usize,
    shape: &Shape,
    mut draw: impl FnMut(&mut egui::Ui, usize),
) {
    let gap = shape.gap;
    let fit = |room: f32| {
        let most = if shape.fill { count.clamp(1, 3) } else { 16 };
        (((room + gap.x) / (shape.width + gap.x)).floor() as usize).clamp(1, most)
    };
    let cell = |columns: usize, room: f32| {
        let width = if shape.stretch {
            ((room - gap.x * (columns - 1) as f32) / columns as f32).max(1.0)
        } else {
            shape.width
        };
        egui::vec2(width, (shape.height)(width))
    };
    let columns = flow::columns(ui, "explore-cards", fit);
    if block.list {
        flow::grid(ui, columns, count, cell, gap, draw);
        return;
    }
    let width = columns.value(|columns, room| cell(columns, room).x);
    let height = (shape.height)(width);
    // Not by the width: the page must not change its height as it is resized.
    let rows = if count >= shape.rows * 4 {
        shape.rows
    } else {
        1
    };
    let spans: Vec<(f32, f32)> = (0..count.div_ceil(rows))
        .map(|column| (column as f32 * (width + gap.x), width))
        .collect();
    let tall = height * rows as f32 + gap.y * (rows - 1) as f32;
    let key = format!("explore:{}", block.id);
    carousel(ui, &key, &spans, tall, language, |ui, column| {
        let top = ui.max_rect().min;
        for row in 0..rows {
            let index = column * rows + row;
            if index >= count {
                break;
            }
            let place = Rect::from_min_size(
                top + egui::vec2(0.0, row as f32 * (height + gap.y)),
                egui::vec2(width, height),
            );
            let mut card = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("explore-card", index))
                    .max_rect(place)
                    .layout(Layout::top_down(Align::Min)),
            );
            draw(&mut card, index);
        }
    });
}

/// The cards of a block; tracks are drawn by the application.
pub fn cards(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    block: &ExploreBlock,
) -> Option<Action> {
    let language = view.language;
    let mut action = None;
    match &block.items {
        ExploreItems::Tracks(_) => {}
        ExploreItems::Mixes(tiles) => {
            arrange(ui, language, block, tiles.len(), &MIX, |ui, index| {
                let tile = &tiles[index];
                let width = ui.max_rect().width();
                let state = view.mix_state(&tile.mix);
                if home_ui::mix_tile(ui, covers, tile, width, state).clicked() {
                    action = Some(Action::PlayMix(tile.mix.clone(), tile.title.clone()));
                }
            });
        }
        ExploreItems::ArtistMixes(mixes) => {
            arrange(ui, language, block, mixes.len(), &POSTER, |ui, index| {
                let mix = &mixes[index];
                let state = view.mix_state(&mix.mix);
                if home_ui::artist_mix_card(ui, covers, mix, language, state) {
                    action = Some(Action::PlayMix(mix.mix.clone(), mix.title.clone()));
                }
            });
        }
        ExploreItems::Cards(look, cards) => {
            let shape = match look {
                ExploreLook::Cover => &COVER,
                ExploreLook::Poster => &POSTER,
                ExploreLook::Banner => &BANNER,
                ExploreLook::Round => &ROUND,
                ExploreLook::Chip => &CHIP,
            };
            arrange(ui, language, block, cards.len(), shape, |ui, index| {
                let card = &cards[index];
                let clicked = match look {
                    ExploreLook::Cover => cover_card(ui, covers, view, card),
                    ExploreLook::Poster => poster_card(ui, covers, view, card),
                    ExploreLook::Banner => banner_card(ui, covers, view, card),
                    ExploreLook::Round => round_card(ui, covers, card),
                    ExploreLook::Chip => chip_card(ui, covers, view, card),
                };
                if let Some(clicked) = clicked {
                    action = Some(clicked);
                }
            });
        }
    }
    action
}

/// The card's place, lit under the pointer.
fn base(ui: &mut egui::Ui, card: &ExploreCard, fill: bool) -> (Rect, egui::Response) {
    let rect = ui.max_rect();
    let response = ui.interact(rect, ui.id().with("card"), Sense::click());
    let lit = response.hovered() || response.has_focus();
    if fill || lit {
        let color = if lit {
            theme::tone(Color32::from_rgb(31, 38, 49))
        } else {
            theme::surface()
        };
        ui.painter().rect_filled(rect, 12.0, color);
    }
    focus(ui, &response, rect);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &card.title)
    });
    (
        rect,
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

fn focus(ui: &egui::Ui, response: &egui::Response, rect: Rect) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
}

/// Play in the corner of `art` while the pointer is over the card.
fn play_button(
    ui: &mut egui::Ui,
    view: &View<'_>,
    card: &ExploreCard,
    rect: Rect,
    art: Rect,
) -> bool {
    let Some(state) = view.state(&card.target) else {
        return false;
    };
    ui.rect_contains_pointer(rect)
        && cover_play::button(
            ui,
            cover_play::corner(art),
            cover_play::radius(art),
            ui.id().with("play"),
            state,
            view.language.text("Слушать", "Play"),
        )
        .clicked()
}

fn result(card: &ExploreCard, response: &egui::Response, play: bool) -> Option<Action> {
    if play {
        return Some(Action::Play(card.target.clone()));
    }
    let clicked = response.clicked();
    if clicked {
        response.surrender_focus();
    }
    clicked.then(|| Action::Open(card.target.clone()))
}

/// One line cut to `width`, from its left end or in the middle.
fn line(
    ui: &egui::Ui,
    text: &str,
    font: FontId,
    color: Color32,
    at: egui::Pos2,
    width: f32,
    centred: bool,
) -> f32 {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    let shift = if centred { (width - size.x) * 0.5 } else { 0.0 };
    ui.painter()
        .galley(at + egui::vec2(shift.max(0.0), 0.0), galley, color);
    size.y
}

fn child(ui: &mut egui::Ui, id: &'static str, rect: Rect) -> egui::Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child
}

/// The name and the line under it, below a cover.
fn captions(ui: &egui::Ui, card: &ExploreCard, area: Rect, centred: bool) {
    let small = egui::TextStyle::Small.resolve(ui.style());
    let title = FontId::new(14.0, theme::semibold());
    let text = ui.visuals().text_color();
    let width = area.width();
    let height = line(ui, &card.title, title, text, area.min, width, centred);
    if !card.subtitle.is_empty() {
        let at = area.min + egui::vec2(0.0, height + 2.0);
        line(
            ui,
            &card.subtitle,
            small,
            theme::muted(),
            at,
            width,
            centred,
        );
    }
}

/// A release or a playlist, as on an artist's page; its cover flies into the
/// page it opens.
fn cover_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    card: &ExploreCard,
) -> Option<Action> {
    use crate::ui::page_flight;
    let (rect, response) = base(ui, card, true);
    let edge = cover_edge(rect.width());
    let art = Rect::from_min_size(
        rect.min + egui::vec2((rect.width() - edge) * 0.5, 12.0),
        Vec2::splat(edge),
    );
    let album = match &card.target {
        ExploreTarget::Album(album) | ExploreTarget::Playlist(album) => Some(album),
        _ => None,
    };
    let key = album.map(|album| (album.owner_id, album.id));
    let slot = ui.id().with("cover");
    let url = card.image_url.as_deref();
    let arriving = ui.is_rect_visible(art)
        && key.is_some_and(|key| {
            page_flight::arrive(ui.ctx(), page_flight::Place::Card, slot, key, url, art)
        });
    if !arriving {
        covers.show(&mut child(ui, "art", art), url, edge);
    }
    let play = play_button(ui, view, card, rect, art);
    let below = Rect::from_min_max(
        egui::pos2(rect.left() + 12.0, art.bottom() + 9.0),
        rect.max - egui::vec2(12.0, 0.0),
    );
    captions(ui, card, below, false);
    let action = result(card, &response, play);
    if let (Some(Action::Open(_)), Some(key)) = (&action, key) {
        page_flight::launch(ui.ctx(), key, slot, url, art);
    }
    action
}

/// One of the tall cards of Home's «Подборки для вас».
fn poster_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    card: &ExploreCard,
) -> Option<Action> {
    let (ExploreTarget::Album(album) | ExploreTarget::Playlist(album)) = &card.target else {
        return None;
    };
    let collection = home_ui::Collection {
        id: format!("{}_{}", album.owner_id, album.id),
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        cover_url: card.image_url.clone(),
        tracks: Vec::new(),
    };
    let state = view.state(&card.target).unwrap_or(PlayState::Idle);
    let (response, play) = home_ui::collection_card(ui, covers, &collection, view.language, state);
    result(card, &response, play)
}

/// VK's wide picture with the name in white at its lower left, on a shade.
fn banner_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    card: &ExploreCard,
) -> Option<Action> {
    let rect = ui.max_rect();
    let response = ui.interact(rect, ui.id().with("card"), Sense::click());
    let radius = 12;
    // As on Home's picture cards: the picture a point inside the shade.
    let picture = rect.shrink(1.0);
    let painted = card
        .image_url
        .as_deref()
        .and_then(|url| covers.paint_fill_colored(ui, url, picture, radius - 1));
    if let Some(color) = painted {
        let shade = home_ui::tile_shade(color);
        theme::gradient_stops(ui.painter(), rect, f32::from(radius), &shade);
    } else {
        ui.painter().rect_filled(rect, radius, theme::surface());
    }
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(picture, radius - 1, Color32::from_white_alpha(18));
    }
    focus(ui, &response, rect);
    let (title, muted) = if painted.is_some() {
        (Color32::WHITE, Color32::from_white_alpha(220))
    } else {
        (ui.visuals().text_color(), theme::muted())
    };
    let width = (rect.width() * 0.62).max(120.0).min(rect.width() - 36.0);
    let lay = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.wrap.max_rows = 2;
        ui.painter().layout_job(job)
    };
    let name = lay(&card.title, FontId::new(24.0, theme::semibold()), title);
    let about =
        (!card.subtitle.is_empty()).then(|| lay(&card.subtitle, FontId::proportional(14.0), muted));
    let clip = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let mut bottom = rect.bottom() - 16.0;
    if let Some(about) = about {
        bottom -= about.size().y;
        clip.galley(egui::pos2(rect.left() + 18.0, bottom), about, muted);
        bottom -= 4.0;
    }
    let at = egui::pos2(rect.left() + 18.0, bottom - name.size().y);
    clip.galley(at, name, title);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &card.title)
    });
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let play = play_button(ui, view, card, rect, rect);
    result(card, &response, play)
}

/// An artist, a community or a curator.
fn round_card(ui: &mut egui::Ui, covers: &mut CoverCache, card: &ExploreCard) -> Option<Action> {
    let (rect, response) = base(ui, card, false);
    let edge = round_edge(rect.width());
    let art = Rect::from_min_size(
        egui::pos2(rect.center().x - edge * 0.5, rect.top() + 10.0),
        Vec2::splat(edge),
    );
    covers.show_rounded(
        &mut child(ui, "photo", art),
        card.image_url.as_deref(),
        edge,
        (edge * 0.5).round() as u8,
    );
    let below = Rect::from_min_max(
        egui::pos2(rect.left() + 8.0, art.bottom() + 9.0),
        rect.max - egui::vec2(8.0, 0.0),
    );
    captions(ui, card, below, true);
    result(card, &response, false)
}

/// A page of the catalog: a genre, a mood, a category.
fn chip_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    card: &ExploreCard,
) -> Option<Action> {
    let (rect, response) = base(ui, card, true);
    let art = Rect::from_min_size(rect.min + egui::vec2(8.0, 8.0), Vec2::splat(48.0));
    if let Some(url) = &card.image_url {
        covers.show_rounded(&mut child(ui, "picture", art), Some(url), 48.0, 8);
    } else {
        ui.painter().rect_filled(art, 8.0, theme::selected());
        let icon = match &card.target {
            ExploreTarget::Library => Icon::Heart,
            ExploreTarget::Recent => Icon::Clock,
            ExploreTarget::Recommendations => Icon::Sliders,
            ExploreTarget::Page(ExploreLink {
                source: ExploreSource::Curator { .. },
                ..
            }) => Icon::Account,
            _ => Icon::Headphones,
        };
        let sign = Rect::from_center_size(art.center(), Vec2::splat(22.0));
        icons::paint(ui.painter(), sign, icon, theme::muted());
    }
    let state = view
        .state(&card.target)
        .filter(|_| ui.rect_contains_pointer(rect));
    let play = state.is_some_and(|state| {
        cover_play::button(
            ui,
            art.center(),
            14.0,
            ui.id().with("play"),
            state,
            view.language.text("Слушать", "Play"),
        )
        .clicked()
    });
    let left = art.right() + 12.0;
    let width = rect.right() - 12.0 - left;
    let small = egui::TextStyle::Small.resolve(ui.style());
    let title = FontId::new(15.0, theme::semibold());
    let text = ui.visuals().text_color();
    let measure = |font: &FontId| ui.fonts_mut(|fonts| fonts.row_height(font));
    let mut height = measure(&title);
    if !card.subtitle.is_empty() {
        height += 2.0 + measure(&small);
    }
    let top = egui::pos2(left, rect.center().y - height * 0.5);
    let first = line(ui, &card.title, title, text, top, width, false);
    if !card.subtitle.is_empty() {
        let at = top + egui::vec2(0.0, first + 2.0);
        line(ui, &card.subtitle, small, theme::muted(), at, width, false);
    }
    result(card, &response, play)
}
