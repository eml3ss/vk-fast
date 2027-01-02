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
        theme,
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

/// Between the blocks, and between a heading and its cards, as on Home.
pub const BLOCK_GAP: f32 = home_ui::SECTION_GAP;
pub const HEADING_GAP: f32 = home_ui::SECTION_GAP;
/// Between a heading and the line that explains it.
const NOTE_GAP: f32 = 3.0;

/// A block's name with "Show all" beside it. Returns whether that was clicked.
pub fn heading(ui: &mut egui::Ui, language: Language, block: &ExploreBlock) -> bool {
    if block.title.is_empty() && block.all.is_none() {
        return false;
    }
    let all = block
        .all
        .is_some()
        .then(|| language.text("Показать все", "Show all"));
    let (title, clicked) =
        crate::ui::detail_ui::heading_row(ui, "explore-heading", &block.title, all);
    if !block.subtitle.is_empty() {
        // Close under the title's words, as a note to it. By whole points, so
        // that what follows stays on the pixels it was on.
        let apart = ui.next_widget_position().y - title.bottom() - NOTE_GAP;
        ui.add_space(-apart.max(0.0).floor());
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
/// Two banners stay side by side down to this width of each.
const BANNER_PAIR: f32 = 300.0;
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
        let pair = shape.fill && room >= BANNER_PAIR * 2.0 + gap.x;
        let least = if pair { most.min(2) } else { 1 };
        (((room + gap.x) / (shape.width + gap.x)).floor() as usize).clamp(least, most)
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
fn base(ui: &mut egui::Ui, title: &str, fill: bool) -> (Rect, egui::Response) {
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
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), title)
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

/// A release or a playlist, as on an artist's page.
fn cover_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &View<'_>,
    card: &ExploreCard,
) -> Option<Action> {
    let (rect, response) = base(ui, &card.title, true);
    let edge = cover_edge(rect.width());
    let art = Rect::from_min_size(
        rect.min + egui::vec2((rect.width() - edge) * 0.5, 12.0),
        Vec2::splat(edge),
    );
    covers.show(&mut child(ui, "art", art), card.image_url.as_deref(), edge);
    let play = play_button(ui, view, card, rect, art);
    let below = Rect::from_min_max(
        egui::pos2(rect.left() + 12.0, art.bottom() + 9.0),
        rect.max - egui::vec2(12.0, 0.0),
    );
    captions(ui, card, below, false);
    result(card, &response, play)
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
    let collection = crate::vk::api::HomeCollection {
        id: format!("{}_{}", album.owner_id, album.id),
        owner_id: album.owner_id,
        playlist_id: album.id,
        title: card.title.clone(),
        subtitle: card.subtitle.clone(),
        cover_url: card.image_url.clone(),
        access_key: None,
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
    // The name and the line under it end as far from the play button as they
    // start from the card's left. Its place is kept while it is hidden.
    let margin = 18.0;
    let end = if view.state(&card.target).is_some() {
        cover_play::corner(rect).x - cover_play::radius(rect)
    } else {
        rect.right()
    };
    let width = (end - rect.left() - margin * 2.0).max(1.0);
    let lay = |text: &str, font: FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        ui.painter().layout_job(job)
    };
    let name_font = FontId::new(24.0, theme::semibold());
    let name = lay(&card.title, name_font, title);
    let about =
        (!card.subtitle.is_empty()).then(|| lay(&card.subtitle, FontId::proportional(14.0), muted));
    // What is cut is read in full under the pointer.
    let mut cut = Vec::new();
    if name.elided {
        cut.push(card.title.as_str());
    }
    if about.as_ref().is_some_and(|about| about.elided) {
        cut.push(card.subtitle.as_str());
    }
    let clip = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    let write = |at: egui::Pos2, galley: std::sync::Arc<egui::Galley>, color: Color32| {
        // The shade fades out before the text may end: a shadow keeps white
        // letters readable on a light picture there.
        if painted.is_some() {
            clip.galley_with_override_text_color(
                at + egui::vec2(0.0, 1.0),
                galley.clone(),
                Color32::from_black_alpha(130),
            );
        }
        clip.galley(at, galley, color);
    };
    let mut bottom = rect.bottom() - 16.0;
    if let Some(about) = about {
        bottom -= about.size().y;
        write(egui::pos2(rect.left() + margin, bottom), about, muted);
        bottom -= 4.0;
    }
    let at = egui::pos2(rect.left() + margin, bottom - name.size().y);
    write(at, name, title);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &card.title)
    });
    let mut response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !cut.is_empty() {
        response = response.on_hover_text(cut.join("\n"));
    }
    let play = play_button(ui, view, card, rect, rect);
    result(card, &response, play)
}

/// An artist, a community or a curator.
fn round_card(ui: &mut egui::Ui, covers: &mut CoverCache, card: &ExploreCard) -> Option<Action> {
    let (rect, response) = base(ui, &card.title, false);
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
    let (rect, response) = base(ui, &card.title, true);
    let icon = chip_icon(Some(&card.target));
    let art = chip(
        ui,
        covers,
        rect,
        [&card.title, &card.subtitle],
        card.image_url.as_deref(),
        icon,
    );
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
    result(card, &response, play)
}

fn chip_icon(target: Option<&ExploreTarget>) -> Icon {
    match target {
        Some(ExploreTarget::Library) => Icon::Heart,
        Some(ExploreTarget::Recent) => Icon::Clock,
        Some(ExploreTarget::Recommendations) => Icon::Sliders,
        Some(ExploreTarget::Page(ExploreLink {
            source: ExploreSource::Curator { .. },
            ..
        })) => Icon::Account,
        _ => Icon::Headphones,
    }
}

/// A small picture, or `icon` without one, with the name and a line under it
/// beside. Returns the picture's place.
fn chip(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    rect: Rect,
    [title, subtitle]: [&str; 2],
    image_url: Option<&str>,
    icon: Icon,
) -> Rect {
    let art = Rect::from_min_size(rect.min + egui::vec2(8.0, 8.0), Vec2::splat(48.0));
    if image_url.is_some() {
        covers.show_rounded(&mut child(ui, "picture", art), image_url, 48.0, 8);
    } else {
        ui.painter().rect_filled(art, 8.0, theme::selected());
        let sign = Rect::from_center_size(art.center(), Vec2::splat(22.0));
        icons::paint(ui.painter(), sign, icon, theme::muted());
    }
    let left = art.right() + 12.0;
    let width = rect.right() - 12.0 - left;
    let small = egui::TextStyle::Small.resolve(ui.style());
    let font = FontId::new(15.0, theme::semibold());
    let text = ui.visuals().text_color();
    let measure = |font: &FontId| ui.fonts_mut(|fonts| fonts.row_height(font));
    let mut height = measure(&font);
    if !subtitle.is_empty() {
        height += 2.0 + measure(&small);
    }
    let top = egui::pos2(left, rect.center().y - height * 0.5);
    let first = line(ui, title, font, text, top, width, false);
    if !subtitle.is_empty() {
        let at = top + egui::vec2(0.0, first + 2.0);
        line(ui, subtitle, small, theme::muted(), at, width, false);
    }
    art
}

/// A shortcut on My music.
pub struct Tile {
    pub title: String,
    pub subtitle: String,
    pub image_url: Option<String>,
    /// Not known for one saved on disk, until VK answers.
    pub target: Option<ExploreTarget>,
}

impl From<ExploreCard> for Tile {
    fn from(card: ExploreCard) -> Self {
        Self {
            title: card.title,
            subtitle: card.subtitle,
            image_url: card.image_url,
            target: Some(card.target),
        }
    }
}

pub const TILE_HEIGHT: f32 = CHIP_HEIGHT;
/// The narrowest a shortcut gets.
const TILE_WIDTH: f32 = 150.0;

/// Each as wide as its name needs, sharing the room left where all fit.
fn tile_spans(ui: &egui::Ui, tiles: &[Tile], gap: f32) -> Vec<(f32, f32)> {
    let font = FontId::new(15.0, theme::semibold());
    let own: Vec<f32> = tiles
        .iter()
        .map(|tile| {
            let name = tile.title.clone();
            let name = ui
                .painter()
                .layout_no_wrap(name, font.clone(), Color32::PLACEHOLDER);
            // The picture before it and the edges.
            (name.size().x.ceil() + 81.0).max(TILE_WIDTH)
        })
        .collect();
    let gaps = gap * own.len().saturating_sub(1) as f32;
    let left = ui.available_width() - own.iter().sum::<f32>() - gaps;
    let share = (left / own.len().max(1) as f32).max(0.0);
    let mut at = 0.0;
    own.into_iter()
        .map(|width| {
            let span = (at, width + share);
            at += width + share + gap;
            span
        })
        .collect()
}

/// The shortcuts in one row that slides, sharing the width where all of them
/// fit. Returns the one clicked.
pub fn tiles(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    tiles: &[Tile],
) -> Option<usize> {
    let gap = CHIP.gap.x;
    let spans = tile_spans(ui, tiles, gap);
    let mut clicked = None;
    carousel(
        ui,
        "library-tiles",
        &spans,
        TILE_HEIGHT,
        language,
        |ui, index| {
            let tile = &tiles[index];
            let place =
                Rect::from_min_size(ui.max_rect().min, egui::vec2(spans[index].1, TILE_HEIGHT));
            let mut card = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("library-tile", index))
                    .max_rect(place)
                    .layout(Layout::top_down(Align::Min)),
            );
            let (rect, response) = base(&mut card, &tile.title, true);
            let icon = chip_icon(tile.target.as_ref());
            let lines = [tile.title.as_str(), tile.subtitle.as_str()];
            chip(
                &mut card,
                covers,
                rect,
                lines,
                tile.image_url.as_deref(),
                icon,
            );
            if response.clicked() {
                response.surrender_focus();
                clicked = Some(index);
            }
        },
    );
    clicked
}
