//! The home page renders data supplied by the application and returns intents.
//! It never invents VK collections or starts authentication or playback itself.
use eframe::egui::{self, Align, Color32, Layout, Response, RichText, Sense, Stroke};
use std::collections::{HashMap, HashSet};

use crate::{
    carousel::carousel,
    cover_art::CoverCache,
    cover_play::{self, PlayState, state_icon},
    i18n::Language,
    icons::{self, Icon},
    model::{AlbumRef, Track},
    theme,
    web_audio::{ArtistMix, CatalogMix, FriendPlaylist, HomeCatalog},
};

#[derive(Clone)]
pub struct Collection {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
    pub tracks: Vec<Track>,
}

pub struct HomeView<'a> {
    pub language: Language,
    pub library: &'a [Track],
    pub library_total: Option<usize>,
    pub recent: &'a [Track],
    pub playing: Option<&'a Track>,
    /// Where the playing queue came from: "recent", "friend-playlist:…".
    pub queue_origin: Option<&'a str>,
    pub connected: bool,
    pub loading: bool,
    pub mix_loading: bool,
    pub mix_playing: bool,
    pub collections: &'a [Collection],
    /// The collection whose queue is current, and one loading to autoplay.
    pub active_collection: Option<&'a str>,
    pub pending_collection: Option<&'a str>,
    pub catalog: &'a HomeCatalog,
    /// The Home catalog mix that is current, and whether it is audible.
    pub active_mix: Option<&'a CatalogMix>,
    pub active_mix_playing: bool,
    pub pending_mix: Option<&'a CatalogMix>,
    pub error: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenLibrary,
    OpenRecent,
    PlayMix,
    PlayRecent,
    PlayTrack((i64, i64)),
    OpenCollection(String),
    PlayCollection(String),
    PlayCatalogMix(CatalogMix),
    OpenPlaylist(AlbumRef),
    PlayFriendTrack((i64, i64), (i64, i64)),
    SignIn,
    /// Open VK Mix settings: mood, familiarity and language.
    ConfigureMix,
    /// Pick the artists "Made for you" is built from.
    ConfigureRecommendations,
}

/// One vertical rhythm for Home: the gap above a section heading equals the
/// gap between that heading and its content (plus egui's item spacing).
const SECTION_GAP: f32 = 10.0;

/// Track rows drawn this frame that take the app's track context menu: each
/// row's response and its track.
pub type TrackRows = Vec<(Response, Track)>;

pub fn show(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: HomeView<'_>,
    rows: &mut TrackRows,
) -> Option<Action> {
    let mut action = None;
    let scroll = egui::ScrollArea::vertical()
        .id_salt("home-content")
        .auto_shrink([false, false]);
    #[cfg(feature = "screenshot")]
    let scroll = if ui.ctx().data(|data| {
        data.get_temp::<bool>(egui::Id::new("home-screenshot"))
            .unwrap_or(false)
    }) {
        scroll
            .vertical_scroll_offset(0.0)
            .scroll_source(egui::scroll_area::ScrollSource::NONE)
    } else {
        scroll
    };
    theme::scroll_area(ui, scroll, |ui| {
        // VK Mix's colours keep their white text in a light theme too.
        action = theme::dark_scene(ui, |ui| hero(ui, &view)).or(action.take());
        ui.add_space(SECTION_GAP);
        action = shortcuts(ui, covers, &view).or(action.take());
        if let Some(error) = view.error {
            ui.add_space(SECTION_GAP);
            egui::Frame::new()
                .fill(Color32::from_rgb(54, 35, 39))
                .corner_radius(12)
                .inner_margin(14)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(error).color(theme::error()))
                            .wrap()
                            .selectable(false),
                    );
                });
        }

        if !view.recent.is_empty() {
            ui.add_space(SECTION_GAP);
            if section_heading(
                ui,
                Icon::Clock,
                view.language.text("Недавно слушали", "Recently played"),
                Some((Icon::Play, view.language.text("Слушать", "Play"))),
                true,
            ) {
                action = Some(Action::PlayRecent);
            }
            ui.add_space(SECTION_GAP);
            // Two full rows of at most four: RECENT_CARDS in all.
            let columns = ((ui.available_width() + 16.0) / 216.0)
                .floor()
                .clamp(1.0, (RECENT_CARDS / 2) as f32) as usize;
            let width = cell_width(ui.available_width(), columns);
            let recent = recent_preview(view.recent, columns * 2);
            for (row, tracks) in recent.chunks(columns).enumerate() {
                if row > 0 {
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for (column, track) in tracks.iter().enumerate() {
                        ui.push_id(("home-recent", row, column, track.key()), |ui| {
                            let state = track_state(&view, track.key(), "recent");
                            if recent_card(ui, covers, track, width, state).clicked() {
                                action = Some(Action::PlayTrack(track.key()));
                            }
                        });
                    }
                });
            }
        }

        ui.add_space(SECTION_GAP);
        if section_heading(
            ui,
            Icon::Sparkles,
            view.language.text("Подборки для вас", "Made for you"),
            view.connected
                .then(|| (Icon::Sliders, view.language.text("Настроить", "Configure"))),
            true,
        ) {
            action = Some(Action::ConfigureRecommendations);
        }
        ui.add_space(SECTION_GAP);
        if view.collections.is_empty() {
            empty_collections(ui, &view);
        } else {
            // One row of VK's tall picture cards, as on VK's own page.
            let spans: Vec<(f32, f32)> = (0..view.collections.len())
                .map(|index| {
                    (
                        index as f32 * (COLLECTION_SIZE.x + TILE_GAP.x),
                        COLLECTION_SIZE.x,
                    )
                })
                .collect();
            carousel(
                ui,
                "home-collections",
                &spans,
                COLLECTION_SIZE.y,
                view.language,
                |ui, index| {
                    let collection = &view.collections[index];
                    ui.push_id(("home-collection", &collection.id), |ui| {
                        let state = collection_state(&view, &collection.id);
                        let (body, play_clicked) =
                            collection_card(ui, covers, collection, view.language, state);
                        if play_clicked {
                            action = Some(Action::PlayCollection(collection.id.clone()));
                        } else if body.clicked() {
                            action = Some(Action::OpenCollection(collection.id.clone()));
                        }
                    });
                },
            );
        }
        action = catalog_sections(ui, covers, &view, rows).or(action.take());
        ui.add_space(8.0);
    });
    action
}

const CARD_GAP: f32 = 16.0;
/// VK's own size for its playlist cards on Home.
const COLLECTION_SIZE: egui::Vec2 = egui::vec2(198.0, 240.0);

fn fixed_spans(count: usize, width: f32) -> Vec<(f32, f32)> {
    (0..count)
        .map(|index| (index as f32 * (width + CARD_GAP), width))
        .collect()
}

fn mix_state(view: &HomeView<'_>, mix: &CatalogMix) -> PlayState {
    PlayState::new(
        view.pending_mix == Some(mix),
        view.active_mix == Some(mix),
        view.active_mix_playing,
    )
}

/// A single track on Home: the one playing now, audible or paused, when
/// it was started from this very section (`origin` of the queue).
fn track_state(view: &HomeView<'_>, key: (i64, i64), origin: &str) -> PlayState {
    PlayState::new(
        false,
        view.queue_origin == Some(origin) && view.playing.is_some_and(|track| track.key() == key),
        view.active_mix_playing,
    )
}

fn collection_state(view: &HomeView<'_>, id: &str) -> PlayState {
    PlayState::new(
        view.pending_collection == Some(id),
        view.active_collection == Some(id),
        view.active_mix_playing,
    )
}

fn catalog_sections(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &HomeView<'_>,
    rows: &mut TrackRows,
) -> Option<Action> {
    let mut action = None;
    let language = view.language;
    for (key, icon, title, tiles) in [
        (
            "home-genres",
            Icon::Genres,
            language.text("Жанры", "Genres"),
            &view.catalog.genres,
        ),
        (
            "home-moods",
            Icon::Mood,
            language.text("Настроения и занятия", "Moods and activities"),
            &view.catalog.moods,
        ),
    ] {
        if tiles.is_empty() {
            continue;
        }
        ui.add_space(SECTION_GAP);
        section_heading(ui, icon, title, None, true);
        ui.add_space(SECTION_GAP);
        // Two rows filled column by column, like VK: the first tile on top,
        // the second under it, the third on top of the next column.
        let column_count = tiles.len().div_ceil(2);
        let tile_width = mix_tile_width(ui.available_width(), column_count);
        let spans: Vec<(f32, f32)> = (0..column_count)
            .map(|column| (column as f32 * (tile_width + TILE_GAP.x), tile_width))
            .collect();
        let height = TILE_SIZE.y * 2.0 + TILE_GAP.y;
        carousel(ui, key, &spans, height, language, |ui, column| {
            ui.spacing_mut().item_spacing.y = TILE_GAP.y;
            for tile in tiles.iter().skip(column * 2).take(2) {
                ui.push_id(("home-mix-tile", &tile.id), |ui| {
                    if mix_tile(ui, covers, tile, tile_width, mix_state(view, &tile.mix)).clicked()
                    {
                        action = Some(Action::PlayCatalogMix(tile.mix.clone()));
                    }
                });
            }
        });
    }

    if !view.catalog.friends.is_empty() {
        ui.add_space(SECTION_GAP);
        section_heading(
            ui,
            Icon::Friends,
            language.text("Слушайте друг друга", "Listen with friends"),
            None,
            true,
        );
        ui.add_space(SECTION_GAP);
        let friends = &view.catalog.friends;
        let width = cell_width(
            ui.available_width(),
            friend_columns(ui, ui.available_width(), language),
        );
        let height = friends.iter().map(friend_card_height).fold(0.0, f32::max);
        carousel(
            ui,
            "home-friends",
            &fixed_spans(friends.len(), width),
            height,
            language,
            |ui, index| {
                let friend = &friends[index];
                let key = (friend.playlist.owner_id, friend.playlist.id);
                ui.push_id(("home-friend", key), |ui| {
                    if let Some(intent) = friend_card(ui, covers, friend, width, view, rows) {
                        action = Some(intent);
                    }
                });
            },
        );
    }

    if !view.catalog.artist_mixes.is_empty() {
        ui.add_space(SECTION_GAP);
        section_heading(
            ui,
            Icon::Radio,
            language.text("Микс по исполнителям", "Artist mixes"),
            None,
            true,
        );
        ui.add_space(SECTION_GAP);
        let mixes = &view.catalog.artist_mixes;
        // One row of VK's tall cards, like «Подборки для вас».
        let spans: Vec<(f32, f32)> = (0..mixes.len())
            .map(|index| {
                (
                    index as f32 * (COLLECTION_SIZE.x + TILE_GAP.x),
                    COLLECTION_SIZE.x,
                )
            })
            .collect();
        carousel(
            ui,
            "home-artist-mixes",
            &spans,
            COLLECTION_SIZE.y,
            language,
            |ui, index| {
                let mix = &mixes[index];
                ui.push_id(("home-artist-mix", index), |ui| {
                    let state = mix_state(view, &mix.mix);
                    if artist_mix_card(ui, covers, mix, language, state) {
                        action = Some(Action::PlayCatalogMix(mix.mix.clone()));
                    }
                });
            },
        );
    }
    action
}

/// Minimum genre or mood card size, and its fixed height.
const TILE_SIZE: egui::Vec2 = egui::vec2(198.0, 48.0);
const TILE_GAP: egui::Vec2 = egui::vec2(12.0, 8.0);
const TILE_DISC: f32 = 12.0;

/// Responsive width for a genre/mood tile: fits all columns evenly across the
/// window when they fit at `TILE_SIZE.x`, and only overflows into horizontal
/// scroll when the window is too narrow — snapping visible columns edge to
/// edge like "Listen with friends".
fn mix_tile_width(available: f32, total_columns: usize) -> f32 {
    let max_fit = ((available + TILE_GAP.x) / (TILE_SIZE.x + TILE_GAP.x))
        .floor()
        .max(1.0) as usize;
    let visible = total_columns.max(1).min(max_fit);
    ((available - TILE_GAP.x * visible.saturating_sub(1) as f32) / visible as f32).max(TILE_SIZE.x)
}

/// The shade from the left for a card picture of `color` (a neutral
/// picture has none and gets the default dark blue one): the dark,
/// slightly tinted header shade, fading out along the same S-curve, so the
/// name on the left reads on any picture. Always the dark one, also in a
/// light theme, since the name on the picture is white.
fn tile_shade(color: Option<Color32>) -> Vec<Color32> {
    shade_stops(color, |x| 1.0 - smoothstep(x))
}

/// A soft shade from the top of a playlist card under its name and subtitle,
/// fading to transparent over the lower third so the cover stays vivid.
fn top_shade(color: Option<Color32>) -> Vec<Color32> {
    shade_stops(color, |y| {
        0.70 * smoothstep(((0.7 - y) / 0.7).clamp(0.0, 1.0))
    })
}

fn smoothstep(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// The shade's colour, premultiplied, with `keep` of it at each of the
/// evenly spaced stops across the card (0 at the start, 1 at the end).
fn shade_stops(color: Option<Color32>, keep: impl Fn(f32) -> f32) -> Vec<Color32> {
    const SAMPLES: usize = 33;
    let shade = crate::palette::dark_scene(|| crate::detail_ui::fade_color(color)).to_array();
    (0..SAMPLES)
        .map(|sample| {
            let keep = keep(sample as f32 / (SAMPLES - 1) as f32);
            let [r, g, b, a] = shade.map(|channel| (f32::from(channel) * keep).round() as u8);
            Color32::from_rgba_premultiplied(r, g, b, a)
        })
        .collect()
}

/// A genre or mood card: VK's own picture for it (a colored band with
/// artwork on the right), with the play disc and the name on its left. Until
/// the picture is ready the card is the app's surface. While its mix is the
/// current one the card has an accent outline.
fn mix_tile(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    tile: &crate::web_audio::MixTile,
    width: f32,
    state: PlayState,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, TILE_SIZE.y), Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let radius = 12;
    // As on the artist header: the picture stays a point inside the card and
    // the shade covers the card's full rounded shape, so the picture's
    // antialiased rim is always under the shade's opaque part. Two shapes on
    // one outline otherwise leave the picture's light rim around the dark
    // left corners.
    let picture = rect.shrink(1.0);
    let painted = tile
        .image_url
        .as_deref()
        .and_then(|url| covers.paint_fill_colored(ui, url, picture, radius - 1));
    let pictured = painted.is_some();
    if let Some(color) = painted {
        theme::gradient_stops(ui.painter(), rect, f32::from(radius), &tile_shade(color));
    }
    let painter = ui.painter();
    if !pictured {
        painter.rect_filled(rect, radius, theme::surface());
    }
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        // Over a picture the light stays inside it too, off the dark rim.
        let (lit, lit_radius) = if pictured {
            (picture, radius - 1)
        } else {
            (rect, radius)
        };
        painter.rect_filled(lit, lit_radius, Color32::from_white_alpha(22));
    }
    if state != PlayState::Idle {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(2.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    } else if hovered && !pictured {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, theme::primary()),
            egui::StrokeKind::Inside,
        );
    }
    // The disc is the accent, like every other play button on Home, and so
    // is its sign: white unless the theme's own colour on filled buttons, or
    // the fill itself, asks for another (`theme::on_fill`).
    let disc_fill = if state == PlayState::Idle {
        theme::primary()
    } else {
        theme::accent()
    };
    let sign = theme::on_fill(disc_fill, Color32::WHITE);
    let text = if pictured {
        Color32::WHITE
    } else {
        ui.visuals().text_color()
    };
    let center = egui::pos2(rect.left() + 12.0 + TILE_DISC, rect.center().y);
    painter.circle_filled(center, TILE_DISC, disc_fill);
    state_icon(
        ui,
        response.id.with("play-pause"),
        egui::Rect::from_center_size(center, egui::vec2(13.0, 13.0)),
        state,
        sign,
    );
    let left = center.x + TILE_DISC + 10.0;
    let galley = ui.painter().layout(
        tile.title.clone(),
        egui::FontId::new(15.0, theme::semibold()),
        text,
        (rect.right() - 10.0 - left).max(1.0),
    );
    ui.painter().with_clip_rect(rect).galley(
        egui::pos2(left, rect.center().y - galley.size().y * 0.5),
        galley,
        text,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &tile.title)
    });
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

const FRIEND_HEADER: f32 = 84.0;
const FRIEND_ROW: f32 = 44.0;

/// How far below a cover's top a title line and the small artists line
/// under it start, so that the two sit centred on the cover.
fn centred_text_top(ui: &egui::Ui, cover: f32, title: &egui::FontId, gap: f32) -> f32 {
    let small = egui::TextStyle::Small.resolve(ui.style());
    let height = ui.fonts_mut(|fonts| fonts.row_height(title) + gap + fonts.row_height(&small));
    ((cover - height) * 0.5).max(0.0)
}

fn friend_card_height(friend: &FriendPlaylist) -> f32 {
    FRIEND_HEADER + 6.0 + FRIEND_ROW * friend.tracks.len().min(3) as f32 + 6.0
}

fn friend_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    friend: &FriendPlaylist,
    width: f32,
    view: &HomeView<'_>,
    track_rows: &mut TrackRows,
) -> Option<Action> {
    let language = view.language;
    let rows = friend.tracks.len().min(3);
    let height = friend_card_height(friend);
    let (rect, response) = card(ui, egui::vec2(width, height), &friend.playlist.title);
    let header = egui::Rect::from_min_size(rect.min, egui::vec2(width, FRIEND_HEADER));
    // VK's own picture for the playlist fills the header, rounded at the
    // bottom as at the top; a light shade keeps the white text readable.
    let pictured = friend
        .playlist
        .cover_url
        .as_deref()
        .is_some_and(|url| covers.paint_fill(ui, url, header, 12));
    if pictured {
        ui.painter()
            .rect_filled(header, 12.0, Color32::from_black_alpha(56));
        if response.hovered() || response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                12.0,
                Stroke::new(1.0, theme::primary()),
                egui::StrokeKind::Inside,
            );
        }
    } else if let Some([red, green, blue]) = friend.color {
        ui.painter().rect_filled(
            header,
            12.0,
            Color32::from_rgba_unmultiplied(red, green, blue, 46),
        );
    }
    // On the picture the text is white in every theme.
    let on_picture = |usual: Color32, alpha: u8| {
        if pictured {
            Color32::from_white_alpha(alpha)
        } else {
            usual
        }
    };
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("home-friend-text")
            .max_rect(header.shrink2(egui::vec2(14.0, 12.0)))
            .layout(Layout::top_down(Align::Min)),
    );
    text.set_clip_rect(ui.clip_rect().intersect(header));
    text.spacing_mut().item_spacing.y = 3.0;
    if let Some(percent) = friend.match_percent {
        text.add(
            egui::Label::new(
                RichText::new(format!(
                    "{percent}% · {}",
                    language.text("совпадение с вашим вкусом", "match with your taste")
                ))
                .small()
                .color(on_picture(
                    theme::tone(Color32::from_rgb(196, 210, 230)),
                    235,
                )),
            )
            .truncate()
            .selectable(false),
        );
    }
    text.add(
        egui::Label::new(
            RichText::new(&friend.playlist.title)
                .size(16.0)
                .family(theme::semibold())
                .color(on_picture(text.visuals().text_color(), 255)),
        )
        .truncate()
        .selectable(false),
    );
    text.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if friend.owner_photo.is_some() {
            covers.show_rounded(ui, friend.owner_photo.as_deref(), 16.0, 8);
        }
        ui.add(
            egui::Label::new(
                RichText::new(&friend.owner_name)
                    .small()
                    .color(on_picture(theme::muted(), 215)),
            )
            .truncate()
            .selectable(false),
        );
    });

    let mut intent = None;
    for (index, track) in friend.tracks.iter().take(rows).enumerate() {
        let row = egui::Rect::from_min_size(
            egui::pos2(
                rect.left() + 6.0,
                header.bottom() + 6.0 + FRIEND_ROW * index as f32,
            ),
            egui::vec2(width - 12.0, FRIEND_ROW),
        );
        let hit = ui.interact(row, ui.id().with(("friend-track", index)), Sense::click());
        if hit.hovered() {
            ui.painter()
                .rect_filled(row, 8.0, theme::tone(Color32::from_rgb(36, 44, 57)));
        }
        let art = egui::Rect::from_min_size(row.min + egui::vec2(6.0, 6.0), egui::vec2(32.0, 32.0));
        image(
            ui,
            covers,
            art,
            crate::cover_lookup::cover(track).as_deref(),
            index + 1,
        );
        let state = track_state(
            view,
            track.key(),
            &format!(
                "friend-playlist:{}_{}",
                friend.playlist.owner_id, friend.playlist.id
            ),
        );
        track_cover_state(
            ui.painter(),
            hit.id.with("play-pause"),
            art,
            state,
            hit.hovered(),
        );
        let top = centred_text_top(ui, art.height(), &egui::FontId::proportional(14.0), 1.0);
        let mut line = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("home-friend-track", index))
                .max_rect(egui::Rect::from_min_max(
                    egui::pos2(row.left() + 48.0, art.top() + top),
                    row.max - egui::vec2(8.0, 0.0),
                ))
                .layout(Layout::top_down(Align::Min)),
        );
        line.set_clip_rect(ui.clip_rect().intersect(row));
        line.spacing_mut().item_spacing.y = 1.0;
        line.add(
            egui::Label::new(theme::track_title(
                track,
                if state == PlayState::Idle {
                    line.visuals().text_color()
                } else {
                    theme::accent()
                },
                egui::FontId::proportional(14.0),
            ))
            .truncate()
            .selectable(false),
        );
        let badge = theme::explicit_badge(
            line.ctx(),
            Some(track),
            egui::TextStyle::Small.resolve(line.style()).size,
        );
        theme::badged_line(&mut line, badge, |ui| {
            ui.add(
                egui::Label::new(RichText::new(&track.artist).small().color(theme::muted()))
                    .truncate()
                    .selectable(false),
            )
        });
        hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &track.title));
        // A right click opens the same track menu as any track list.
        track_rows.push((hit.clone(), track.clone()));
        if hit
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            intent = Some(Action::PlayFriendTrack(
                (friend.playlist.owner_id, friend.playlist.id),
                track.key(),
            ));
        }
    }
    intent.or_else(|| {
        response
            .clicked()
            .then(|| Action::OpenPlaylist(friend.playlist.clone()))
    })
}

/// An artist mix card as in VK's phone app: VK's blue background over the
/// whole card, the name and the artists in white at the top, and the
/// artist's round photo centred at the bottom, cut off by the card's lower
/// edge. The play button is the one the other cards have, in the corner and
/// only while the pointer is over the card. The whole card plays the mix.
fn artist_mix_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    mix: &ArtistMix,
    language: Language,
    state: PlayState,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(COLLECTION_SIZE, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let radius = 12;
    // As on the other picture cards: the picture a point inside the card.
    let picture = rect.shrink(1.0);
    let pictured = mix
        .background_url
        .as_deref()
        .and_then(|url| covers.paint_fill_colored(ui, url, picture, radius - 1))
        .is_some();
    if !pictured {
        ui.painter().rect_filled(rect, radius, theme::surface());
    }
    let card = rect.intersect(ui.clip_rect());
    let photo = artist_mix_photo(rect);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("home-artist-photo")
            .max_rect(photo)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(card.intersect(photo));
    covers.show_rounded(
        &mut child,
        mix.photo_url.as_deref(),
        photo.width(),
        (photo.width() / 2.0).round() as u8,
    );
    let painter = ui.painter();
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        painter.rect_filled(picture, radius - 1, Color32::from_white_alpha(22));
    }
    if state != PlayState::Idle {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(2.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    } else if hovered && !pictured {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, theme::primary()),
            egui::StrokeKind::Inside,
        );
    }
    let (title_color, subtitle_color) = if pictured {
        (Color32::WHITE, Color32::from_white_alpha(230))
    } else {
        (ui.visuals().text_color(), theme::muted())
    };
    let inset = 16.0;
    let width = (rect.width() - inset * 2.0).max(1.0);
    let line = |text: &str, font: egui::FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let title = line(
        &mix.title,
        egui::FontId::new(22.0, theme::semibold()),
        title_color,
    );
    let clipped = ui.painter().with_clip_rect(card);
    let mut top = rect.top() + 14.0;
    let title_height = title.size().y;
    clipped.galley(egui::pos2(rect.left() + inset, top), title, title_color);
    top += title_height + 4.0;
    if !mix.description.trim().is_empty() {
        let description = line(
            &mix.description,
            egui::FontId::new(14.0, theme::semibold()),
            subtitle_color,
        );
        clipped.galley(
            egui::pos2(rect.left() + inset, top),
            description,
            subtitle_color,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &mix.title)
    });
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Like «Подборки для вас»: the button shows only while the pointer is
    // over the card, even for the mix that is playing.
    let play = ui
        .rect_contains_pointer(rect)
        .then(|| {
            cover_play::button(
                ui,
                cover_play::corner(rect),
                cover_play::radius(rect),
                ui.id().with("artist-mix-play"),
                state,
                language.text("Слушать микс", "Play mix"),
            )
        })
        .is_some_and(|play| play.clicked());
    response.clicked() || play
}

/// Where an artist mix card's round photo sits: centred, its lower part
/// below the card's edge, as on VK's card.
fn artist_mix_photo(card: egui::Rect) -> egui::Rect {
    const SIZE: f32 = 136.0;
    egui::Rect::from_min_size(
        egui::pos2(card.center().x - SIZE / 2.0, card.top() + 120.0),
        egui::vec2(SIZE, SIZE),
    )
}

fn columns(width: f32) -> usize {
    ((width + 16.0) / 216.0).floor().clamp(1.0, 4.0) as usize
}

/// Column count for "Listen with friends": up to 5 cards, each wide enough
/// to keep "100% · совпадение с вашим вкусом" (or its English text) uncut.
fn friend_columns(ui: &egui::Ui, width: f32, language: Language) -> usize {
    let sample = format!(
        "100% · {}",
        language.text("совпадение с вашим вкусом", "match with your taste")
    );
    let font = egui::TextStyle::Small.resolve(ui.style());
    let text_width =
        ui.fonts_mut(|fonts| fonts.layout_no_wrap(sample, font, Color32::WHITE).size().x);
    let min_card = (text_width + 28.0 + 8.0).max(200.0);
    ((width + 16.0) / (min_card + 16.0)).floor().clamp(1.0, 5.0) as usize
}

fn cell_width(width: f32, columns: usize) -> f32 {
    ((width - 16.0 * columns.saturating_sub(1) as f32) / columns as f32).max(1.0)
}

/// VK Mix's banner: a fixed blend of the "For you" mix cover colors (blue,
/// magenta, cyan, purple), dimmed slightly so white text stays readable.
const MIX_COLORS: [Color32; 4] = [
    Color32::from_rgb(41, 135, 197),
    Color32::from_rgb(158, 48, 180),
    Color32::from_rgb(13, 150, 161),
    Color32::from_rgb(144, 51, 175),
];

/// One soft patch of colour on the VK Mix card: an ellipse, solid in the
/// middle and fading to nothing at its rim with no visible edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Blob {
    center: egui::Pos2,
    radii: egui::Vec2,
    /// Turned by this many radians.
    angle: f32,
    color: Color32,
}

/// The VK Mix card's patches of colour, like a blurred, slowly turning
/// cover behind a player: four large blurred ellipses, one in each of the
/// mix's colours, at different heights and of different sizes across the
/// card `rect`. They may reach past the card: its rounded outline cuts
/// them. While the mix plays they drift, breathe and turn a little
/// (`MixFlow`); at rest they stay put.
fn mix_blobs(rect: egui::Rect, flow: MixFlow) -> Vec<Blob> {
    use std::f32::consts::TAU;
    /// Where each blob sits across the card, its colour, how far above
    /// (−) or below (+) the middle as a share of the card's height, its
    /// size as a share of the card's width and height, and the phases of
    /// its motion.
    struct Place {
        along: f32,
        color: usize,
        lift: f32,
        size: egui::Vec2,
        phases: [f32; 4],
    }
    const PLACES: [Place; 4] = [
        Place {
            along: 0.14,
            color: 0,
            lift: -0.16,
            size: egui::vec2(0.34, 0.9),
            phases: [0.00, 0.31, 0.62, 0.17],
        },
        Place {
            along: 0.38,
            color: 1,
            lift: 0.16,
            size: egui::vec2(0.28, 0.75),
            phases: [0.43, 0.77, 0.08, 0.55],
        },
        Place {
            along: 0.62,
            color: 2,
            lift: -0.14,
            size: egui::vec2(0.3, 0.8),
            phases: [0.21, 0.12, 0.49, 0.83],
        },
        Place {
            along: 0.86,
            color: 3,
            lift: 0.14,
            size: egui::vec2(0.32, 0.95),
            phases: [0.68, 0.46, 0.27, 0.36],
        },
    ];
    let t = flow.played;
    let wave = |period: f32, phase: f32| flow.blend * (TAU * (t / period + phase)).sin();
    PLACES
        .iter()
        .map(|place| {
            let [p1, p2, p3, p4] = place.phases;
            let breath = 1.0 + 0.08 * wave(9.0, p4);
            Blob {
                center: egui::pos2(
                    rect.left() + rect.width() * (place.along + 0.04 * wave(11.0, p1)),
                    rect.center().y + rect.height() * (place.lift + 0.05 * wave(7.0, p2)),
                ),
                radii: egui::vec2(
                    rect.width() * place.size.x * breath,
                    rect.height() * place.size.y * breath,
                ),
                angle: 0.08 * wave(13.0, p3),
                color: MIX_COLORS[place.color],
            }
        })
        .collect()
}

/// How much of a blob covers `point`: all of it through the blob's middle
/// third, then less along a smootherstep, nothing at its rim and beyond.
fn blob_cover(blob: &Blob, point: egui::Pos2) -> f32 {
    if blob.radii.x <= 0.0 || blob.radii.y <= 0.0 {
        return 0.0;
    }
    let (sin, cos) = blob.angle.sin_cos();
    let offset = point - blob.center;
    let local = egui::vec2(
        offset.x * cos + offset.y * sin,
        -offset.x * sin + offset.y * cos,
    );
    let r = egui::vec2(local.x / blob.radii.x, local.y / blob.radii.y).length();
    let fade = ((r - 0.35) / 0.65).clamp(0.0, 1.0);
    1.0 - fade * fade * fade * (fade * (fade * 6.0 - 15.0) + 10.0)
}

/// The VK Mix card's ground where no blob covers it: a deep blue-violet.
const MIX_GROUND: Color32 = Color32::from_rgb(30, 28, 70);

/// The VK Mix card's colour at `point`: the blobs' colours mixed by how
/// much each covers it, so where they overlap their colours run into one
/// another and no blob's outline shows, over the card's ground.
fn mix_cloud(blobs: &[Blob], point: egui::Pos2) -> Color32 {
    let mut weight = 0.0;
    let mut sum = [0.0f32; 3];
    let mut clear = 1.0;
    for blob in blobs {
        let cover = blob_cover(blob, point);
        if cover <= 0.0 {
            continue;
        }
        let [r, g, b, _] = blob.color.to_array();
        for (total, channel) in sum.iter_mut().zip([r, g, b]) {
            *total += cover * f32::from(channel);
        }
        weight += cover;
        clear *= 1.0 - cover;
    }
    let ground = MIX_GROUND.to_array();
    let [r, g, b] = std::array::from_fn(|i| {
        let blobs = if weight > 0.0 { sum[i] / weight } else { 0.0 };
        (blobs * (1.0 - clear) + f32::from(ground[i]) * clear).round() as u8
    });
    Color32::from_rgb(r, g, b)
}

/// The VK Mix card's motion: time that counts only while the mix plays,
/// and how far the motion has taken over. Paused or stopped, the card
/// holds still where it was; the first second and a half of play eases
/// from rest into the motion, so starting the mix never jumps.
#[derive(Clone, Copy, Default)]
struct MixFlow {
    /// The time of the last frame that drew the card.
    seen: f64,
    /// Seconds of play so far.
    played: f32,
    /// 0 at rest, 1 once the motion has fully taken over.
    blend: f32,
}

impl MixFlow {
    const EASE_IN: f32 = 1.5;

    fn advance(ui: &egui::Ui, playing: bool) -> Self {
        let id = egui::Id::new("home-mix-flow");
        let now = ui.input(|input| input.time);
        let mut flow = ui
            .data(|data| data.get_temp::<Self>(id))
            .unwrap_or_default();
        // A long gap (another page, a hidden window) does not jump ahead.
        let step = ((now - flow.seen) as f32).clamp(0.0, 0.1);
        flow.seen = now;
        if playing {
            flow.played += step;
            flow.blend = (flow.blend + step / Self::EASE_IN).min(1.0);
        }
        ui.data_mut(|data| data.insert_temp(id, flow));
        Self {
            blend: smoothstep(flow.blend),
            ..flow
        }
    }
}

/// How tall Inter's small letters are, as a share of the font size (its
/// x-height, 1118 of 2048 units).
const INTER_X_HEIGHT: f32 = 1118.0 / 2048.0;

/// Where the last row of `galley`'s letters stand, from its top.
fn baseline(galley: &egui::Galley) -> f32 {
    galley.rows.last().map_or(galley.size().y, |row| {
        row.pos.y + row.glyphs.first().map_or(row.height(), |glyph| glyph.pos.y)
    })
}

/// The VK Mix card's height: a little lower than it once was (208), so the
/// title, the line under it and the buttons fill it without much empty
/// space.
const HERO_HEIGHT: f32 = 176.0;
/// The VK Mix card's gaps as the eye sees them: from the title's baseline to
/// the top of the subtitle's small letters, and from its baseline to the buttons.
const HERO_GAP: f32 = 20.0;

fn hero(ui: &mut egui::Ui, view: &HomeView<'_>) -> Option<Action> {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), HERO_HEIGHT),
        Sense::hover(),
    );
    // A rounded card like the others on the page, filled like a blurred
    // cover behind a player: soft patches of the mix's colours that run
    // into one another, cut by the card's outline.
    // The colours stand still with the animation turned off.
    let moving = view.mix_playing && crate::animations::on(crate::animations::Kind::MixCard);
    let flow = MixFlow::advance(ui, moving);
    let blobs = mix_blobs(rect, flow);
    theme::rounded_field(ui.painter(), rect, 16.0, |point| mix_cloud(&blobs, point));
    // Repainted only while the mix plays and the card is on screen.
    if moving && ui.is_rect_visible(rect) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f32(1.0 / 30.0));
    }
    // The title, the line under it and the buttons: one block in the
    // middle of the card, each line centred.
    let width = (rect.width() - 48.0).max(1.0);
    let centred = |text: &str, font: egui::FontId, color: Color32| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.halign = Align::Center;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let title_color = ui.visuals().text_color();
    let title = centred(
        view.language.text("Слушать VK Микс", "Listen to VK Mix"),
        egui::FontId::new(30.0, theme::semibold()),
        title_color,
    );
    let subtitle_color = Color32::from_rgba_unmultiplied(255, 255, 255, 215);
    let subtitle = centred(
        view.language.text(
            "Музыкальные рекомендации для вас",
            "Personal music recommendations for you",
        ),
        egui::TextStyle::Body.resolve(ui.style()),
        subtitle_color,
    );
    // Equal gaps as the eye sees them: from the line the title's letters
    // stand on to the top of the small letters under it, and from the line
    // those stand on to the buttons. Measured by the letters, not the text
    // rows (whose spare room made the first gap look smaller), from the
    // baseline, not from tails like «у», and to the small letters, not to
    // a single capital (both made it look larger).
    const BUTTONS_HEIGHT: f32 = 36.0;
    let (title_top, title_base) = (title.mesh_bounds.top(), baseline(&title));
    let subtitle_base = baseline(&subtitle);
    let subtitle_size = egui::TextStyle::Body.resolve(ui.style()).size;
    let subtitle_top = subtitle_base - subtitle_size * INTER_X_HEIGHT;
    let block = (title_base - title_top)
        + HERO_GAP
        + (subtitle_base - subtitle_top)
        + HERO_GAP
        + BUTTONS_HEIGHT;
    let block_top = rect.center().y - block / 2.0;
    let clipped = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let title_y = block_top - title_top;
    clipped.galley(egui::pos2(rect.center().x, title_y), title, title_color);
    let subtitle_y = title_y + title_base + HERO_GAP - subtitle_top;
    clipped.galley(
        egui::pos2(rect.center().x, subtitle_y),
        subtitle,
        subtitle_color,
    );
    let top = subtitle_y + subtitle_base + HERO_GAP;

    let (icon, label, action) = if !view.connected {
        (
            Icon::ArrowRight,
            view.language.text("Войти в VK", "Sign in with VK"),
            Action::SignIn,
        )
    } else if view.mix_loading {
        (
            Icon::Clock,
            view.language.text("Подключаем…", "Connecting…"),
            Action::PlayMix,
        )
    } else if view.mix_playing {
        (
            Icon::Pause,
            view.language.text("Пауза", "Pause"),
            Action::PlayMix,
        )
    } else {
        (
            Icon::Play,
            view.language.text("Слушать", "Listen"),
            Action::PlayMix,
        )
    };
    let configure = view.language.text("Настроить", "Configure");
    let row = icons::button_width(ui, label)
        + if view.connected {
            8.0 + icons::button_width(ui, configure)
        } else {
            0.0
        };
    let mut buttons = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("home-hero-action")
            .max_rect(egui::Rect::from_min_size(
                egui::pos2(rect.center().x - row / 2.0, top),
                egui::vec2(row + 1.0, BUTTONS_HEIGHT),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    // The only gap between the buttons is the one counted in `row`, so the
    // row sits exactly in the middle.
    buttons.spacing_mut().item_spacing.x = 0.0;
    buttons.style_mut().visuals.widgets.inactive.bg_fill = theme::primary();
    buttons.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    buttons.style_mut().visuals.widgets.hovered.bg_fill = theme::accent();
    buttons.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::NONE;
    // Configure sits on a dark veil over the covers: it keeps the light text
    // that Play may give up for dark text on a bright accent.
    let veil_style = buttons.style().clone();
    theme::on_primary_widgets(buttons.style_mut());
    // While the mix connects: the spinner every other loading place shows.
    let response = if view.connected && view.mix_loading {
        icons::busy_button(&mut buttons, label)
    } else {
        icons::button(&mut buttons, icon, label, true)
    };
    // Sign-in buttons show a pointing hand, as in the account menu.
    let response = if view.connected {
        response
    } else {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    };
    let mut clicked = response.clicked().then_some(action);
    if view.connected {
        buttons.add_space(8.0);
        buttons.set_style(veil_style);
        buttons.spacing_mut().item_spacing.x = 0.0;
        let widgets = &mut buttons.style_mut().visuals.widgets;
        widgets.inactive.bg_fill = Color32::from_black_alpha(72);
        widgets.hovered.bg_fill = Color32::from_black_alpha(110);
        widgets.active.bg_fill = Color32::from_black_alpha(140);
        widgets.active.bg_stroke = Stroke::NONE;
        if icons::button(&mut buttons, Icon::Sliders, configure, true).clicked() {
            clicked = Some(Action::ConfigureMix);
        }
    }
    clicked
}

fn collage(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    rect: egui::Rect,
    tracks: &[Track],
    fallback: Icon,
) {
    if tracks.is_empty() {
        ui.painter().rect_filled(rect, 10.0, theme::selected());
        icons::paint(
            ui.painter(),
            rect.shrink(rect.width() * 0.27),
            fallback,
            theme::accent_light(Color32::from_rgb(119, 159, 214)),
        );
        return;
    }
    if tracks.len() < 4 {
        image(
            ui,
            covers,
            rect,
            crate::cover_lookup::cover(&tracks[0]).as_deref(),
            0,
        );
        return;
    }
    let size = (rect.width() - 2.0) * 0.5;
    for (index, track) in tracks.iter().take(4).enumerate() {
        let origin = rect.min
            + egui::vec2(
                (index % 2) as f32 * (size + 2.0),
                (index / 2) as f32 * (size + 2.0),
            );
        image(
            ui,
            covers,
            egui::Rect::from_min_size(origin, egui::vec2(size, size)),
            crate::cover_lookup::cover(track).as_deref(),
            index,
        );
    }
}

fn image(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    rect: egui::Rect,
    url: Option<&str>,
    image_id: usize,
) {
    let mut image = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("home-art", image_id))
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    image.set_clip_rect(ui.clip_rect().intersect(rect));
    covers.show(&mut image, url, rect.width());
}

fn card(ui: &mut egui::Ui, size: egui::Vec2, label: &str) -> (egui::Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let fill = if response.hovered() || response.has_focus() {
        theme::tone(Color32::from_rgb(31, 38, 49))
    } else {
        theme::surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::primary()),
            egui::StrokeKind::Inside,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    (
        rect,
        response.on_hover_cursor(egui::CursorIcon::PointingHand),
    )
}

fn card_text(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: impl Into<egui::WidgetText>,
    subtitle: &str,
) {
    card_text_badged(ui, rect, title, subtitle, None);
}

/// The card's text with the track's explicit badge before the subtitle.
fn card_text_badged(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    title: impl Into<egui::WidgetText>,
    subtitle: &str,
    badge: Option<f32>,
) {
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("home-card-text")
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text.set_clip_rect(ui.clip_rect().intersect(rect));
    text.spacing_mut().item_spacing.y = 3.0;
    text.add(egui::Label::new(title).truncate().selectable(false));
    theme::badged_line(&mut text, badge, |ui| {
        ui.add(
            egui::Label::new(RichText::new(subtitle).small().color(theme::muted()))
                .truncate()
                .selectable(false),
        )
    });
}

fn shortcuts(ui: &mut egui::Ui, covers: &mut CoverCache, view: &HomeView<'_>) -> Option<Action> {
    let library_subtitle = view.library_total.map_or_else(
        || "—".to_owned(),
        |total| {
            let noun = match view.language {
                Language::Russian => match (total % 100, total % 10) {
                    (11..=14, _) => "треков",
                    (_, 1) => "трек",
                    (_, 2..=4) => "трека",
                    _ => "треков",
                },
                Language::English => {
                    if total == 1 {
                        "track"
                    } else {
                        "tracks"
                    }
                }
            };
            format!("{total} {noun}")
        },
    );
    let recent_subtitle = if view.recent.is_empty() {
        view.language
            .text("История ваших прослушиваний", "Your listening history")
            .to_owned()
    } else {
        format!(
            "{} {}",
            view.recent.len(),
            view.language.text("недавних треков", "recent tracks")
        )
    };
    let mut entries = vec![
        (
            view.language.text("Моя музыка", "My music"),
            library_subtitle,
            view.library,
            Icon::Library,
            Action::OpenLibrary,
        ),
        (
            view.language.text("Недавнее", "Recent"),
            recent_subtitle,
            view.recent,
            Icon::Clock,
            Action::OpenRecent,
        ),
    ];
    if let Some(track) = view.playing {
        entries.push((
            view.language.text("Продолжить", "Continue"),
            format!("{} · {}", track.artist, track.display_title()),
            std::slice::from_ref(track),
            Icon::Play,
            Action::PlayTrack(track.key()),
        ));
    }
    let columns = columns(ui.available_width()).min(entries.len());
    let width = cell_width(ui.available_width(), columns);
    let mut action = None;
    for (row, entries) in entries.chunks(columns).enumerate() {
        if row > 0 {
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            for (column, (title, subtitle, tracks, icon, intent)) in entries.iter().enumerate() {
                ui.push_id(("home-shortcut", row * columns + column), |ui| {
                    let (rect, response) = card(ui, egui::vec2(width, 152.0), title);
                    let art = egui::Rect::from_min_size(
                        rect.min + egui::vec2(14.0, 14.0),
                        egui::vec2(64.0, 64.0),
                    );
                    collage(ui, covers, art, tracks, *icon);
                    if response.hovered() && matches!(intent, Action::PlayTrack(_)) {
                        // "Continue" plays its track, as a recent card does.
                        hover_play(ui.painter(), art);
                    }
                    icons::paint(
                        ui.painter(),
                        egui::Rect::from_min_size(
                            egui::pos2(rect.right() - 34.0, rect.top() + 18.0),
                            egui::vec2(18.0, 18.0),
                        ),
                        Icon::ArrowRight,
                        theme::muted(),
                    );
                    card_text(
                        ui,
                        egui::Rect::from_min_max(
                            rect.min + egui::vec2(14.0, 92.0),
                            rect.max - egui::vec2(14.0, 12.0),
                        ),
                        RichText::new(*title).size(16.0).family(theme::semibold()),
                        subtitle,
                    );
                    if response.clicked() {
                        action = Some(intent.clone());
                    }
                });
            }
        });
    }
    action
}

/// A hovered track's cover, as in a queue row: dimmed under a play sign
/// half its size.
fn hover_play(painter: &egui::Painter, art: egui::Rect) {
    painter.rect_filled(art, 6.0, Color32::from_black_alpha(165));
    icons::paint_play_pause_icon(painter, cover_sign(art), false, Color32::WHITE);
}

/// Where the sign goes on a dimmed cover: half its size.
fn cover_sign(art: egui::Rect) -> egui::Rect {
    art.shrink(art.width() * 0.25)
}

/// A darkened cover under Play or Pause, flowing into each other for `id`.
fn cover_play_pause(painter: &egui::Painter, id: egui::Id, art: egui::Rect, pause: bool) {
    painter.rect_filled(art, 6.0, Color32::from_black_alpha(165));
    icons::play_pause(painter, id, cover_sign(art), pause, Color32::WHITE);
}

/// A darkened cover under an icon half its size.
pub(crate) fn cover_icon_in(painter: &egui::Painter, art: egui::Rect, icon: Icon, color: Color32) {
    painter.rect_filled(art, 6.0, Color32::from_black_alpha(165));
    icons::paint(painter, cover_sign(art), icon, color);
}

/// The cover of a track on Home: Pause over the one playing, Play over the
/// paused one and over any other under the pointer. Track lists in windows
/// draw theirs the same way.
/// `id` keeps the sign flowing between Play and Pause.
pub(crate) fn track_cover_state(
    painter: &egui::Painter,
    id: egui::Id,
    art: egui::Rect,
    state: PlayState,
    hovered: bool,
) {
    match state {
        PlayState::Playing => cover_play_pause(painter, id, art, true),
        PlayState::Paused | PlayState::Pending => cover_play_pause(painter, id, art, false),
        PlayState::Idle if hovered => cover_play_pause(painter, id, art, false),
        PlayState::Idle => {}
    }
}

fn recent_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    track: &Track,
    width: f32,
    state: PlayState,
) -> Response {
    let (rect, response) = card(ui, egui::vec2(width, 72.0), &track.title);
    if state != PlayState::Idle {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    let art = egui::Rect::from_min_size(rect.min + egui::vec2(12.0, 12.0), egui::vec2(48.0, 48.0));
    image(
        ui,
        covers,
        art,
        crate::cover_lookup::cover(track).as_deref(),
        0,
    );
    track_cover_state(
        ui.painter(),
        response.id.with("play-pause"),
        art,
        state,
        response.hovered(),
    );
    let badge = theme::explicit_badge(
        ui.ctx(),
        Some(track),
        egui::TextStyle::Small.resolve(ui.style()).size,
    );
    let title_font = egui::FontId::new(16.0, theme::semibold());
    let top = centred_text_top(ui, art.height(), &title_font, 3.0);
    card_text_badged(
        ui,
        egui::Rect::from_min_max(
            egui::pos2(rect.left() + 72.0, art.top() + top),
            rect.max - egui::vec2(12.0, 0.0),
        ),
        theme::track_title(
            track,
            if state == PlayState::Idle {
                ui.visuals().text_color()
            } else {
                theme::accent()
            },
            title_font,
        ),
        &track.artist,
        badge,
    );
    response
}

/// A playlist VK made for the account, the way VK shows it: its picture
/// over the whole card, the name and the subtitle at the bottom on VK Mix's
/// shade, and, as on an artist's releases, the play button in the corner
/// only while the pointer is over the card. While it is the current queue
/// the card has an accent outline.
fn collection_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    collection: &Collection,
    language: Language,
    state: PlayState,
) -> (Response, bool) {
    let (rect, response) = ui.allocate_exact_size(COLLECTION_SIZE, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let radius = 12;
    // As on the genre cards: the picture a point inside, the shade over the
    // card's full shape, so the picture's rim never shows past the shade.
    let picture = rect.shrink(1.0);
    // Collections without their own picture show their first track's cover.
    let url = collection.cover_url.clone().or_else(|| {
        collection
            .tracks
            .first()
            .and_then(crate::cover_lookup::cover)
            .map(std::borrow::Cow::into_owned)
    });
    let top_crop = if collection.id.ends_with("_-21") {
        0.34
    } else {
        0.0
    };
    let painted = url
        .as_deref()
        .and_then(|url| covers.paint_fill_colored_crop(ui, url, picture, radius - 1, top_crop));
    let pictured = painted.is_some();
    let painter = ui.painter();
    if let Some(color) = painted {
        theme::vertical_gradient_stops(painter, rect, f32::from(radius), &top_shade(color));
    } else {
        painter.rect_filled(rect, radius, theme::surface());
        icons::paint(
            painter,
            egui::Rect::from_center_size(
                egui::pos2(rect.center().x, rect.bottom() - 62.0),
                egui::vec2(56.0, 56.0),
            ),
            Icon::Headphones,
            theme::accent_light(Color32::from_rgb(119, 159, 214)),
        );
    }
    let hovered = response.hovered() || response.has_focus();
    if hovered {
        let (lit, lit_radius) = if pictured {
            (picture, radius - 1)
        } else {
            (rect, radius)
        };
        painter.rect_filled(lit, lit_radius, Color32::from_white_alpha(22));
    }
    if state != PlayState::Idle {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(2.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    } else if hovered && !pictured {
        painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0, theme::primary()),
            egui::StrokeKind::Inside,
        );
    }
    let (title_color, subtitle_color) = if pictured {
        (Color32::WHITE, Color32::from_white_alpha(230))
    } else {
        (ui.visuals().text_color(), theme::muted())
    };
    let button = cover_play::radius(rect);
    let inset = 16.0;
    let width = (rect.width() - inset * 2.0).max(1.0);
    let lines = |text: &str, font: egui::FontId, color: Color32, max_rows: usize| {
        let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width);
        job.wrap.max_rows = max_rows;
        job.wrap.break_anywhere = false;
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let title = lines(
        &collection.title,
        egui::FontId::new(24.0, theme::semibold()),
        title_color,
        2,
    );
    let subtitle = (!collection.subtitle.trim().is_empty()).then(|| {
        lines(
            &collection.subtitle,
            egui::FontId::new(13.5, theme::semibold()),
            subtitle_color,
            3,
        )
    });
    let top = rect.top() + inset;
    let clipped = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let title_height = title.size().y;
    clipped.galley(egui::pos2(rect.left() + inset, top), title, title_color);
    if let Some(subtitle) = subtitle {
        clipped.galley(
            egui::pos2(rect.left() + inset, top + title_height + 6.0),
            subtitle,
            subtitle_color,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &collection.title)
    });
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    // Like VK and the artist's releases: the button shows only while the
    // pointer is over the card, even for the playlist that is playing.
    let play = ui
        .rect_contains_pointer(rect)
        .then(|| {
            cover_play::button(
                ui,
                cover_play::corner(rect),
                button,
                ui.id().with("collection-play"),
                state,
                language.text("Слушать подборку", "Play playlist"),
            )
        })
        .is_some_and(|play| play.clicked());
    (response, play)
}

/// The labels of the buttons beside Home's section headings.
const HEADING_ACTIONS: [&str; 4] = ["Слушать", "Play", "Настроить", "Configure"];

fn section_heading(
    ui: &mut egui::Ui,
    icon: Icon,
    title: &str,
    action: Option<(Icon, &str)>,
    enabled: bool,
) -> bool {
    let mut clicked = false;
    theme::inset_heading(ui, |ui| {
        ui.horizontal(|ui| {
            icons::show(ui, icon, theme::muted(), 20.0);
            ui.add(
                egui::Label::new(RichText::new(title).size(20.0).family(theme::semibold()))
                    .selectable(false),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if let Some((icon, label)) = action {
                    clicked = if matches!(icon, Icon::Refresh) {
                        icons::compact_button(ui, icon, label, enabled, false).clicked()
                    } else {
                        // Recently played's Play and Made for you's Configure
                        // share one width, in either language.
                        let width = HEADING_ACTIONS
                            .iter()
                            .map(|label| icons::button_width(ui, label))
                            .fold(0.0, f32::max);
                        icons::button_at_least(ui, icon, label, enabled, width).clicked()
                    };
                }
            });
        })
    });
    clicked
}

/// Presentation-only: keep the full history intact. Only exact IDs and an
/// acknowledged library-copy relation identify the same recording.
fn recent_preview(recent: &[Track], limit: usize) -> Vec<&Track> {
    type Key = (i64, i64);
    fn root(parents: &HashMap<Key, Key>, mut key: Key) -> Key {
        while let Some(parent) = parents.get(&key).filter(|parent| **parent != key) {
            key = *parent;
        }
        key
    }
    let mut parents = HashMap::new();
    for track in recent {
        if let Some(source) = track.library_source_key {
            let a = root(&parents, track.key());
            let b = root(&parents, source);
            if a != b {
                parents.insert(a.max(b), a.min(b));
            }
        }
    }
    let mut seen = HashSet::new();
    recent
        .iter()
        .filter(|track| seen.insert(root(&parents, track.key())))
        .take(limit.min(RECENT_CARDS))
        .collect()
}

/// At most this many recently played tracks on Home; the history itself
/// keeps more.
const RECENT_CARDS: usize = 8;

fn empty_collections(ui: &mut egui::Ui, view: &HomeView<'_>) {
    egui::Frame::new()
        .fill(theme::surface())
        .corner_radius(12)
        .inner_margin(18)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let message = if !view.connected {
                view.language.text(
                    "Подключите VK, чтобы увидеть свои подборки.",
                    "Connect VK to see your collections.",
                )
            } else if view.loading {
                view.language
                    .text("Загружаем подборки…", "Loading collections…")
            } else {
                view.language.text(
                    "Подборок пока нет. Попробуйте обновить страницу.",
                    "No collections yet. Try refreshing the page.",
                )
            };
            ui.add(
                egui::Label::new(RichText::new(message).color(theme::muted()))
                    .wrap()
                    .selectable(false),
            );
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::carousel::{next_stop, previous_stop};

    #[test]
    fn the_mix_cards_patches_of_colour_stay_together_and_fill_the_card() {
        // A wide window and a narrow one.
        for rect in [
            egui::Rect::from_min_size(egui::pos2(260.0, 120.0), egui::vec2(1207.0, HERO_HEIGHT)),
            egui::Rect::from_min_size(egui::pos2(16.0, 80.0), egui::vec2(560.0, HERO_HEIGHT)),
        ] {
            for played in (0..400).map(|step| step as f32 * 0.37) {
                for blend in [0.0, 0.5, 1.0] {
                    let flow = MixFlow {
                        seen: 0.0,
                        played,
                        blend,
                    };
                    let blobs = mix_blobs(rect, flow);
                    assert_eq!(blobs.len(), 4);
                    // Neighbours never drift apart: halfway between them
                    // the colour stays nearly solid.
                    for pair in blobs.windows(2) {
                        let halfway = pair[0].center + (pair[1].center - pair[0].center) / 2.0;
                        let clear = (1.0 - blob_cover(&pair[0], halfway))
                            * (1.0 - blob_cover(&pair[1], halfway));
                        assert!(clear < 0.1, "a gap at {played} s: {pair:?}");
                    }
                    // Across the card's middle band no point is left to
                    // the bare ground.
                    for step in 0..=40 {
                        let point = egui::pos2(
                            rect.left() + rect.width() * (0.05 + 0.9 * step as f32 / 40.0),
                            rect.center().y,
                        );
                        let clear: f32 = blobs
                            .iter()
                            .map(|blob| 1.0 - blob_cover(blob, point))
                            .product();
                        assert!(clear < 0.5, "a hole at {played} s, {point:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_blobs_fade_to_nothing_and_mix_their_colours_where_they_overlap() {
        let blob = |x: f32, color: Color32| Blob {
            center: egui::pos2(x, 100.0),
            radii: egui::vec2(150.0, 80.0),
            angle: 0.05,
            color,
        };
        let (blue, red) = (Color32::from_rgb(0, 0, 255), Color32::from_rgb(255, 0, 0));
        let first = blob(200.0, blue);
        assert_eq!(blob_cover(&first, first.center), 1.0, "solid in the middle");
        assert_eq!(
            blob_cover(&first, egui::pos2(200.0, 181.0)),
            0.0,
            "nothing past the rim"
        );
        // The fade has no step anywhere along a radius.
        let covers: Vec<f32> = (0..=90)
            .map(|step| blob_cover(&first, egui::pos2(200.0 + step as f32 * 2.0, 100.0)))
            .collect();
        for pair in covers.windows(2) {
            assert!(pair[0] >= pair[1] && pair[0] - pair[1] < 0.06, "{covers:?}");
        }
        let blobs = [first, blob(400.0, red)];
        // Halfway between the two the colours mix evenly; far from both
        // the card's ground shows.
        let middle = mix_cloud(&blobs, egui::pos2(300.0, 100.0));
        assert!(middle.r().abs_diff(middle.b()) < 16, "{middle:?}");
        assert_eq!(mix_cloud(&blobs, egui::pos2(900.0, 100.0)), MIX_GROUND);
        assert_eq!(mix_cloud(&blobs, first.center), blue);
    }

    #[test]
    fn the_mix_cards_buttons_stand_exactly_in_the_middle() {
        let context = egui::Context::default();
        theme::install(&context);
        let state = PlayState {
            connected: true,
            loading: false,
            playing: false,
        };
        let mut output = hero_frame(&context, state, Language::Russian, 1, Vec::new()).0;
        for tick in 2..4 {
            output = hero_frame(&context, state, Language::Russian, tick, Vec::new()).0;
        }
        let buttons: Vec<egui::Rect> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.5 => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        assert_eq!(buttons.len(), 2, "Listen and Configure");
        let left = buttons
            .iter()
            .map(|rect| rect.left())
            .fold(f32::INFINITY, f32::min);
        let right = buttons.iter().map(|rect| rect.right()).fold(0.0, f32::max);
        // The card spans the whole 740-point frame.
        assert!(
            ((left + right) / 2.0 - 370.0).abs() < 0.5,
            "{left}..{right}"
        );
        assert!((buttons[1].left() - buttons[0].right() - 8.0).abs() < 0.5);
    }

    #[test]
    fn the_mix_cards_lines_and_buttons_are_equally_far_apart() {
        let context = egui::Context::default();
        theme::install(&context);
        let state = PlayState {
            connected: true,
            loading: false,
            playing: false,
        };
        for language in [Language::Russian, Language::English] {
            let mut output = hero_frame(&context, state, language, 1, Vec::new()).0;
            for tick in 2..4 {
                output = hero_frame(&context, state, language, tick, Vec::new()).0;
            }
            // A line's drawn letters and the line they stand on.
            let ink = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some((
                            text.visual_bounding_rect(),
                            text.pos.y + baseline(&text.galley),
                        )),
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("Missing {label}"))
            };
            let (_, title_base) = ink(language.text("Слушать VK Микс", "Listen to VK Mix"));
            let (_, subtitle_base) = ink(language.text(
                "Музыкальные рекомендации для вас",
                "Personal music recommendations for you",
            ));
            let buttons = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.5 => {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("the buttons");
            let size = egui::TextStyle::Body.resolve(&context.global_style()).size;
            let first = subtitle_base - size * INTER_X_HEIGHT - title_base;
            let second = buttons.top() - subtitle_base;
            assert!((first - second).abs() < 1.0, "{first} vs {second}");
            assert!((first - HERO_GAP).abs() < 1.0, "{first}");
        }
    }

    #[test]
    fn the_mix_card_moves_only_while_the_mix_plays_and_eases_in() {
        let context = egui::Context::default();
        theme::install(&context);
        // The colours of the cloud, point by point.
        let card = |output: &egui::FullOutput| -> Vec<Color32> {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) => Some(
                        mesh.vertices
                            .iter()
                            .map(|vertex| vertex.color)
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .max_by_key(Vec::len)
                .expect("the card")
        };
        let state = |playing| PlayState {
            connected: true,
            loading: false,
            playing,
        };
        let frame = |tick, playing| {
            card(
                &hero_frame(
                    &context,
                    state(playing),
                    Language::English,
                    tick,
                    Vec::new(),
                )
                .0,
            )
        };
        let moved = |a: &[Color32], b: &[Color32]| {
            a.iter()
                .zip(b)
                .map(|(a, b)| {
                    (0..4)
                        .map(|i| a.to_array()[i].abs_diff(b.to_array()[i]))
                        .max()
                        .unwrap()
                })
                .max()
                .unwrap()
        };
        let resting = frame(1, false);
        for tick in 2..6 {
            assert_eq!(frame(tick, false), resting, "still until the mix plays");
        }
        // The first frame of play is barely off the resting card.
        let first = frame(6, true);
        assert!(moved(&first, &resting) <= 3, "no jump when the mix starts");
        let mut last = first;
        for tick in 7..60 {
            let next = frame(tick, true);
            assert_ne!(next, last, "the patches move while it plays");
            let step = moved(&next, &last);
            // Frames here are 0.1 s apart; on screen (30 a second) a third.
            assert!(step <= 24, "and move smoothly: {step} at {tick}");
            last = next;
        }
        assert!(moved(&last, &resting) > 20, "the motion has taken over");
        // Paused, it holds where it was.
        let held = frame(60, false);
        for tick in 61..65 {
            assert_eq!(frame(tick, false), held);
        }
    }

    #[derive(Clone, Copy)]
    struct PlayState {
        connected: bool,
        loading: bool,
        playing: bool,
    }

    fn hero_frame(
        context: &egui::Context,
        state: PlayState,
        language: Language,
        tick: u32,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<Action>) {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(740.0, 240.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| {
                action = hero(
                    ui,
                    &HomeView {
                        language,
                        library: &[],
                        library_total: None,
                        recent: &[],
                        playing: None,
                        queue_origin: None,
                        connected: state.connected,
                        loading: true,
                        mix_loading: state.loading,
                        mix_playing: state.playing,
                        collections: &[],
                        active_collection: None,
                        pending_collection: None,
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        error: None,
                    },
                );
            },
        );
        output.textures_delta.clear();
        (output, action)
    }

    #[test]
    fn hero_controls_vk_mix_independently_of_library_and_collection_loading() {
        for language in [Language::Russian, Language::English] {
            for (state, label, expected) in [
                (
                    PlayState {
                        connected: false,
                        loading: true,
                        playing: false,
                    },
                    language.text("Войти в VK", "Sign in with VK"),
                    Some(Action::SignIn),
                ),
                (
                    PlayState {
                        connected: true,
                        loading: false,
                        playing: false,
                    },
                    language.text("Слушать", "Listen"),
                    Some(Action::PlayMix),
                ),
                (
                    PlayState {
                        connected: true,
                        loading: false,
                        playing: true,
                    },
                    language.text("Пауза", "Pause"),
                    Some(Action::PlayMix),
                ),
                (
                    PlayState {
                        connected: true,
                        loading: true,
                        playing: false,
                    },
                    language.text("Подключаем…", "Connecting…"),
                    None,
                ),
            ] {
                let context = egui::Context::default();
                theme::install(&context);
                let mut output = hero_frame(&context, state, language, 1, Vec::new()).0;
                for tick in 2..4 {
                    output = hero_frame(&context, state, language, tick, Vec::new()).0;
                }
                let text_position = |label: &str| {
                    output.shapes.iter().find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some(text.visual_bounding_rect().center())
                        }
                        _ => None,
                    })
                };
                // No small label over the title any more; the title and the
                // line under it stand centred, one above the other, above
                // the buttons.
                assert!(text_position("VK MIX").is_none());
                let title = text_position(language.text("Слушать VK Микс", "Listen to VK Mix"))
                    .expect("Missing the title");
                let subtitle = text_position(language.text(
                    "Музыкальные рекомендации для вас",
                    "Personal music recommendations for you",
                ))
                .expect("Missing the line under the title");
                assert!((title.x - subtitle.x).abs() < 1.0 && title.y < subtitle.y);
                let target = text_position(label).expect("Missing VK Mix state label");
                assert!(target.y > subtitle.y);
                hero_frame(&context, state, language, 4, pointer(target, true));
                let (_, action) = hero_frame(&context, state, language, 5, pointer(target, false));
                assert_eq!(action, expected);
                // Settings sit next to Listen once VK is connected, even while
                // the mix is loading.
                let configure = text_position(language.text("Настроить", "Configure"));
                assert_eq!(configure.is_some(), state.connected);
                if let Some(target) = configure {
                    assert!(target.x > text_position(label).unwrap().x);
                    hero_frame(&context, state, language, 6, pointer(target, true));
                    let (_, action) =
                        hero_frame(&context, state, language, 7, pointer(target, false));
                    assert_eq!(action, Some(Action::ConfigureMix));
                }
            }
        }
    }

    fn collection_frame(
        context: &egui::Context,
        covers: &mut CoverCache,
        collection: &Collection,
        language: Language,
        tick: u32,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<Action>) {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1100.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| {
                action = show(
                    ui,
                    covers,
                    HomeView {
                        language,
                        library: &[],
                        library_total: None,
                        recent: &[],
                        playing: None,
                        queue_origin: None,
                        connected: true,
                        loading: true,
                        mix_loading: false,
                        mix_playing: false,
                        collections: std::slice::from_ref(collection),
                        active_collection: None,
                        pending_collection: None,
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        error: None,
                    },
                    &mut Vec::new(),
                );
            },
        );
        output.textures_delta.clear();
        (output, action)
    }

    fn catalog_frame(
        context: &egui::Context,
        covers: &mut CoverCache,
        catalog: &HomeCatalog,
        tick: u32,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<Action>) {
        let mut action = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 2000.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| {
                action = show(
                    ui,
                    covers,
                    HomeView {
                        language: Language::Russian,
                        library: &[],
                        library_total: None,
                        recent: &[],
                        playing: None,
                        queue_origin: None,
                        connected: true,
                        loading: false,
                        mix_loading: false,
                        mix_playing: false,
                        collections: &[],
                        active_collection: None,
                        pending_collection: None,
                        catalog,
                        active_mix: catalog.genres.first().map(|tile| &tile.mix),
                        active_mix_playing: true,
                        pending_mix: None,
                        error: None,
                    },
                    &mut Vec::new(),
                );
            },
        );
        output.textures_delta.clear();
        (output, action)
    }

    fn text_center(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing {label}"))
    }

    #[test]
    fn recent_and_friend_track_text_sits_centred_on_the_cover() {
        let template = crate::model::demo_tracks().remove(0);
        let track = Track {
            title: "Centred title".into(),
            artist: "Centred artist".into(),
            cover_url: None,
            ..template
        };
        let friend = FriendPlaylist {
            playlist: AlbumRef {
                id: 36,
                owner_id: 7,
                title: "Friend list".into(),
                access_key: None,
                cover_url: None,
            },
            owner_name: "Synthetic Friend".into(),
            owner_photo: None,
            match_percent: None,
            color: None,
            tracks: vec![track.clone()],
        };
        for (friend_row, cover) in [(false, 48.0), (true, 32.0)] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut covers = CoverCache::new();
            let mut output = egui::FullOutput::default();
            for tick in 0..3 {
                output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(600.0, 400.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        ..Default::default()
                    },
                    |ui| {
                        if friend_row {
                            let catalog = HomeCatalog::default();
                            let view = HomeView {
                                language: Language::English,
                                library: &[],
                                library_total: None,
                                recent: &[],
                                playing: None,
                                queue_origin: None,
                                connected: true,
                                loading: false,
                                mix_loading: false,
                                mix_playing: false,
                                collections: &[],
                                active_collection: None,
                                pending_collection: None,
                                catalog: &catalog,
                                active_mix: None,
                                active_mix_playing: false,
                                pending_mix: None,
                                error: None,
                            };
                            let mut rows = Vec::new();
                            friend_card(ui, &mut covers, &friend, 300.0, &view, &mut rows);
                            // Its track row goes to the app for the track menu.
                            assert_eq!(rows.len(), 1);
                            assert_eq!(rows[0].1.key(), track.key());
                            assert!(rows[0].0.sense.senses_click());
                        } else {
                            recent_card(
                                ui,
                                &mut covers,
                                &track,
                                300.0,
                                cover_play::PlayState::Idle,
                            );
                        }
                    },
                );
                output.textures_delta.clear();
            }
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
            let (title, artist) = (text("Centred title"), text("Centred artist"));
            let art = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some(rect.rect),
                    egui::Shape::Mesh(mesh) => Some(mesh.calc_bounds()),
                    _ => None,
                })
                .find(|rect| {
                    (rect.width() - cover).abs() < 0.6
                        && (rect.height() - cover).abs() < 0.6
                        && rect.right() < title.left()
                })
                .expect("the cover");
            // From the title's capitals to the artists' baseline, the same
            // space above and below inside the cover.
            let above = title.top() - art.top();
            let below = art.bottom() - artist.bottom();
            assert!(
                (above - below).abs() <= 1.0,
                "friend row {friend_row}: above {above}, below {below}"
            );
        }
    }

    #[test]
    fn a_card_picture_is_shaded_from_the_left() {
        let shade = tile_shade(Some(Color32::from_rgb(250, 200, 40)));
        let first = shade.first().unwrap();
        assert!(first.a() > 200, "nearly opaque on the left: {first:?}");
        assert!(
            first.r().max(first.g()).max(first.b()) < 90,
            "dark even for a bright yellow picture: {first:?}"
        );
        assert_eq!(
            *shade.last().unwrap(),
            Color32::TRANSPARENT,
            "none on the right"
        );
        assert!(shade.windows(2).all(|pair| pair[1].a() <= pair[0].a()));
    }

    #[test]
    fn heading_play_and_configure_buttons_share_one_width() {
        for language in [Language::Russian, Language::English] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut output: Option<egui::FullOutput> = None;
            for _ in 0..2 {
                if let Some(previous) = &mut output {
                    previous.textures_delta.clear();
                }
                output = Some(context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 400.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        section_heading(
                            ui,
                            Icon::Clock,
                            "Recent",
                            Some((Icon::Play, language.text("Слушать", "Play"))),
                            true,
                        );
                        section_heading(
                            ui,
                            Icon::Sparkles,
                            "Made",
                            Some((Icon::Sliders, language.text("Настроить", "Configure"))),
                            true,
                        );
                    },
                ));
            }
            let mut output = output.unwrap();
            output.textures_delta.clear();
            let buttons: Vec<f32> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.1 => {
                        Some(rect.rect.width())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(buttons.len(), 2, "{buttons:?}");
            assert!((buttons[0] - buttons[1]).abs() < 0.1, "{buttons:?}");
        }
    }

    #[test]
    fn a_playlist_card_is_shaded_from_the_top_under_its_name() {
        let shade = top_shade(Some(Color32::from_rgb(40, 220, 230)));
        assert_eq!(
            *shade.last().unwrap(),
            Color32::TRANSPARENT,
            "the picture's bottom is clear"
        );
        let lower_third = shade.len() * 7 / 10;
        assert!(shade[lower_third..].iter().all(|color| color.a() == 0));
        assert!(shade[0].a() > 100, "soft tint at the top: {:?}", shade[0]);
        assert!(shade.windows(2).all(|pair| pair[0].a() >= pair[1].a()));
    }

    #[test]
    fn genre_cards_fill_two_rows_column_by_column_like_vks() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let tile = |id: &str, title: &str| crate::web_audio::MixTile {
            id: id.into(),
            title: title.into(),
            image_url: Some(format!("https://example.com/{id}.png")),
            mix: CatalogMix::Common {
                options: vec![("additionals".into(), id.into())],
            },
        };
        let catalog = HomeCatalog {
            genres: vec![tile("a", "Alfa"), tile("b", "Beta"), tile("c", "Cello")],
            ..Default::default()
        };
        let mut output = catalog_frame(&context, &mut covers, &catalog, 1, Vec::new()).0;
        for tick in 2..4 {
            output = catalog_frame(&context, &mut covers, &catalog, tick, Vec::new()).0;
        }
        let first = text_center(&output, "Alfa");
        let second = text_center(&output, "Beta");
        let third = text_center(&output, "Cello");
        // Text centres differ by a pixel with the letters' shapes and widths.
        assert!((second.y - first.y - TILE_SIZE.y - TILE_GAP.y).abs() < 1.0);
        assert!(
            (third.y - first.y).abs() < 1.0,
            "the third card starts the next column"
        );
        let step = third.x - first.x;
        assert!(step >= TILE_SIZE.x + TILE_GAP.x - 1.0, "step={step}");
        // On a wide window with 6 columns (12 tiles), all 6 fit edge to edge
        // without a right gap; on a narrower window they snap to fewer visible
        // columns and the rest overflow into scroll.
        let wide_tile = mix_tile_width(1340.0, 6);
        assert!((6.0 * wide_tile + 5.0 * TILE_GAP.x - 1340.0).abs() < 0.5);
        let narrow_tile = mix_tile_width(1000.0, 6);
        assert!((4.0 * narrow_tile + 3.0 * TILE_GAP.x - 1000.0).abs() < 0.5);
    }

    #[test]
    fn an_artist_mix_card_is_vks_tall_card_with_the_play_button_on_hover() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let artist = CatalogMix::Artist {
            entity_id: "3424231346320955355".into(),
        };
        let catalog = HomeCatalog {
            artist_mixes: vec![ArtistMix {
                title: "Synthetic Mix Artist".into(),
                description: "Artist A, Artist B, Artist C".into(),
                photo_url: None,
                background_url: None,
                mix: artist.clone(),
            }],
            ..Default::default()
        };
        let mut output = catalog_frame(&context, &mut covers, &catalog, 1, Vec::new()).0;
        for tick in 2..4 {
            output = catalog_frame(&context, &mut covers, &catalog, tick, Vec::new()).0;
        }
        let card = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect.size() == COLLECTION_SIZE => Some(rect.rect),
                _ => None,
            })
            .expect("Missing the card");
        // The name and the artists stand at the top, one under the other.
        let title = text_center(&output, "Synthetic Mix Artist");
        let artists = text_center(&output, "Artist A, Artist B, Artist C");
        assert!(card.contains(title) && card.contains(artists));
        assert!(title.y < artists.y && artists.y < card.top() + 70.0);
        // The round photo is centred and runs past the card's lower edge.
        let photo = artist_mix_photo(card);
        assert!((photo.center().x - card.center().x).abs() < 0.5);
        assert!(photo.top() > artists.y && photo.bottom() > card.bottom());
        let play_button = |output: &egui::FullOutput| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == theme::accent() => {
                    Some(circle.center)
                }
                _ => None,
            })
        };
        assert_eq!(play_button(&output), None, "hidden without hover");
        catalog_frame(
            &context,
            &mut covers,
            &catalog,
            4,
            vec![egui::Event::PointerMoved(title)],
        );
        let output = catalog_frame(&context, &mut covers, &catalog, 5, Vec::new()).0;
        let play = play_button(&output).expect("Missing the play button on hover");
        assert!(card.contains(play) && play.x > card.center().x && play.y > card.center().y);
        catalog_frame(&context, &mut covers, &catalog, 6, pointer(play, true));
        let (_, action) = catalog_frame(&context, &mut covers, &catalog, 7, pointer(play, false));
        assert_eq!(action, Some(Action::PlayCatalogMix(artist)));
    }

    #[test]
    fn catalog_chips_friend_rows_and_artist_mixes_produce_their_own_intents() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let template = crate::model::demo_tracks().remove(0);
        let track = |id: i64, title: &str| Track {
            id,
            owner_id: 7,
            title: title.into(),
            artist: "Synthetic Artist".into(),
            cover_url: None,
            ..template.clone()
        };
        let genre = CatalogMix::Common {
            options: vec![("additionals".into(), "pop".into())],
        };
        let mood = CatalogMix::Common {
            options: vec![("vibes".into(), "happy".into())],
        };
        let artist = CatalogMix::Artist {
            entity_id: "3424231346320955355".into(),
        };
        let playlist = AlbumRef {
            id: 36,
            owner_id: 7,
            title: "Friend list".into(),
            access_key: None,
            cover_url: None,
        };
        let catalog = HomeCatalog {
            genres: vec![crate::web_audio::MixTile {
                id: "pop_genre".into(),
                title: "Поп".into(),
                image_url: None,
                mix: genre.clone(),
            }],
            moods: vec![crate::web_audio::MixTile {
                id: "happy_vibe".into(),
                title: "Радостно".into(),
                image_url: None,
                mix: mood.clone(),
            }],
            friends: vec![FriendPlaylist {
                playlist: playlist.clone(),
                owner_name: "Synthetic Friend".into(),
                owner_photo: None,
                match_percent: Some(96),
                color: Some([0x36, 0x81, 0xFF]),
                tracks: vec![track(1, "Friend track one"), track(2, "Friend track two")],
            }],
            artist_mixes: vec![ArtistMix {
                title: "Synthetic Mix Artist".into(),
                description: "A, B, C".into(),
                photo_url: None,
                background_url: None,
                mix: artist.clone(),
            }],
        };
        let mut output = catalog_frame(&context, &mut covers, &catalog, 1, Vec::new()).0;
        for tick in 2..4 {
            output = catalog_frame(&context, &mut covers, &catalog, tick, Vec::new()).0;
        }
        for heading in [
            "Жанры",
            "Настроения и занятия",
            "Слушайте друг друга",
            "Микс по исполнителям",
        ] {
            text_center(&output, heading);
        }
        text_center(&output, "96% · совпадение с вашим вкусом");
        let mut tick = 4;
        let mut click = |label: &str| {
            let position = text_center(&output, label);
            catalog_frame(
                &context,
                &mut covers,
                &catalog,
                tick,
                pointer(position, true),
            );
            let (_, action) = catalog_frame(
                &context,
                &mut covers,
                &catalog,
                tick + 1,
                pointer(position, false),
            );
            tick += 2;
            action
        };
        assert_eq!(click("Поп"), Some(Action::PlayCatalogMix(genre)));
        assert_eq!(click("Радостно"), Some(Action::PlayCatalogMix(mood)));
        assert_eq!(
            click("Friend track two"),
            Some(Action::PlayFriendTrack((7, 36), (7, 2)))
        );
        assert_eq!(click("Friend list"), Some(Action::OpenPlaylist(playlist)));
        assert_eq!(
            click("Synthetic Mix Artist"),
            Some(Action::PlayCatalogMix(artist))
        );
        // A friend's track dims its cover under a play sign on hover.
        let dimmed = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.fill == Color32::from_black_alpha(165)
                            && (rect.rect.width() - 32.0).abs() < 0.1)
                })
                .count()
        };
        let row = text_center(&output, "Friend track one");
        catalog_frame(
            &context,
            &mut covers,
            &catalog,
            40,
            vec![egui::Event::PointerMoved(row)],
        );
        let hovered = catalog_frame(
            &context,
            &mut covers,
            &catalog,
            41,
            vec![egui::Event::PointerMoved(row)],
        )
        .0;
        assert_eq!(dimmed(&hovered), 1);
    }

    #[test]
    fn carousel_stops_page_by_whole_items_and_keep_the_last_page_full() {
        // Four cards of 200 with 16 gaps; three are visible in 632.
        let spans = fixed_spans(8, 200.0);
        let visible = 632.0;
        let max = spans.last().map(|(x, w)| x + w).unwrap() - visible;
        assert_eq!(next_stop(&spans, 0.0, visible, max), 648.0);
        assert_eq!(next_stop(&spans, 648.0, visible, max), max);
        assert_eq!(next_stop(&spans, max, visible, max), max);
        assert_eq!(previous_stop(&spans, max, visible), 432.0);
        assert_eq!(previous_stop(&spans, 648.0, visible), 0.0);
        assert_eq!(previous_stop(&spans, 0.0, visible), 0.0);

        // Variable chip widths stop at the first chip cut by the edge.
        let chips = [(0.0, 90.0), (98.0, 120.0), (226.0, 70.0), (304.0, 140.0)];
        assert_eq!(next_stop(&chips, 0.0, 300.0, 144.0), 144.0_f32.min(226.0));
        assert_eq!(next_stop(&chips, 0.0, 400.0, 44.0), 44.0);
    }

    fn collections_frame(
        context: &egui::Context,
        covers: &mut CoverCache,
        collections: &[Collection],
        tick: u32,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(660.0, 1100.0),
                )),
                time: Some(f64::from(tick) / 60.0),
                events,
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    covers,
                    HomeView {
                        language: Language::Russian,
                        library: &[],
                        library_total: None,
                        recent: &[],
                        playing: None,
                        queue_origin: None,
                        connected: true,
                        loading: false,
                        mix_loading: false,
                        mix_playing: false,
                        collections,
                        active_collection: None,
                        pending_collection: None,
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        error: None,
                    },
                    &mut Vec::new(),
                );
            },
        );
        output.textures_delta.clear();
        output
    }

    #[test]
    fn a_track_shows_as_playing_on_home_only_in_the_section_it_was_started_from() {
        let tracks = crate::model::demo_tracks();
        let catalog = HomeCatalog::default();
        let view = |audible: bool| HomeView {
            language: Language::Russian,
            library: &[],
            library_total: None,
            recent: &tracks,
            playing: Some(&tracks[1]),
            queue_origin: Some("recent"),
            connected: true,
            loading: false,
            mix_loading: false,
            mix_playing: false,
            collections: &[],
            active_collection: None,
            pending_collection: None,
            catalog: &catalog,
            active_mix: None,
            active_mix_playing: audible,
            pending_mix: None,
            error: None,
        };
        assert_eq!(
            track_state(&view(true), tracks[1].key(), "recent"),
            cover_play::PlayState::Playing
        );
        assert_eq!(
            track_state(&view(false), tracks[1].key(), "recent"),
            cover_play::PlayState::Paused
        );
        assert_eq!(
            track_state(&view(true), tracks[0].key(), "recent"),
            cover_play::PlayState::Idle
        );
        // The same track playing from elsewhere (My music, a friend's
        // playlist) does not light up Recently played.
        assert_eq!(
            track_state(&view(true), tracks[1].key(), "friend-playlist:1_2"),
            cover_play::PlayState::Idle
        );
    }

    #[test]
    fn made_for_you_has_a_configure_button_that_opens_recommendation_settings() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let collections = eight_collections();
        let mut frame = |tick: u32, events: Vec<egui::Event>| {
            let mut action = None;
            let output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(660.0, 1100.0),
                    )),
                    time: Some(f64::from(tick) / 60.0),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = show(
                        ui,
                        &mut covers,
                        HomeView {
                            language: Language::Russian,
                            library: &[],
                            library_total: None,
                            recent: &[],
                            playing: None,
                            queue_origin: None,
                            connected: true,
                            loading: false,
                            mix_loading: false,
                            mix_playing: false,
                            collections: &collections,
                            active_collection: None,
                            pending_collection: None,
                            catalog: &HomeCatalog::default(),
                            active_mix: None,
                            active_mix_playing: false,
                            pending_mix: None,
                            error: None,
                        },
                        &mut Vec::new(),
                    );
                },
            );
            let mut output = output;
            output.textures_delta.clear();
            (output, action)
        };
        let mut output = frame(1, Vec::new()).0;
        for tick in 2..4 {
            output = frame(tick, Vec::new()).0;
        }
        let heading = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Подборки для вас" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("Made for you heading");
        // The VK Mix card has its own Configure above; this one shares the
        // heading's line on the right.
        let configure = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Настроить" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .find(|center| (center.y - heading.y).abs() < 6.0 && center.x > heading.x)
            .expect("Configure next to Made for you");
        frame(4, pointer(configure, true));
        let (_, action) = frame(5, pointer(configure, false));
        assert_eq!(action, Some(Action::ConfigureRecommendations));
    }

    fn eight_collections() -> Vec<Collection> {
        (0..8)
            .map(|index| Collection {
                id: format!("c{index}"),
                title: format!("Collection {index}"),
                subtitle: String::new(),
                cover_url: None,
                tracks: Vec::new(),
            })
            .collect()
    }

    fn fully_visible(output: &egui::FullOutput, label: &str) -> bool {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, egui::Shape::Text(text)
                if text.galley.text() == label
                    && text.visual_bounding_rect().left() >= 0.0
                    && text.visual_bounding_rect().right() <= 660.0)
        })
    }

    #[test]
    fn shift_wheel_scrolls_only_the_hovered_row_sideways() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let collections = eight_collections();
        let output = collections_frame(&context, &mut covers, &collections, 1, Vec::new());
        let first = text_center(&output, "Collection 0");
        assert!(!fully_visible(&output, "Collection 3"));
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            modifiers: egui::Modifiers::SHIFT,
            phase: egui::TouchPhase::Move,
        };
        collections_frame(
            &context,
            &mut covers,
            &collections,
            2,
            vec![egui::Event::PointerMoved(first), wheel],
        );
        let mut output = collections_frame(&context, &mut covers, &collections, 3, Vec::new());
        for tick in 4..90 {
            output = collections_frame(&context, &mut covers, &collections, tick, Vec::new());
        }
        assert!(
            fully_visible(&output, "Collection 3"),
            "the row moved sideways"
        );
    }

    #[test]
    fn hovering_a_row_shows_an_edge_arrow_that_slides_to_the_next_cards() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        // One row of four: one slide reaches its end.
        let mut collections = eight_collections();
        collections.truncate(4);
        let mut frame = |tick: u32, events: Vec<egui::Event>| {
            collections_frame(&context, &mut covers, &collections, tick, events)
        };
        let arrows = |output: &egui::FullOutput| -> Vec<egui::Pos2> {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle)
                        if circle.radius == 13.0 && circle.fill != Color32::TRANSPARENT =>
                    {
                        Some(circle.center)
                    }
                    _ => None,
                })
                .collect()
        };
        let output = frame(1, Vec::new());
        assert!(
            arrows(&output).is_empty(),
            "arrows stay hidden without hover"
        );
        let first = text_center(&output, "Collection 0");
        let hidden = |output: &egui::FullOutput| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text() == "Collection 3"
                        && text.visual_bounding_rect().right() <= 660.0)
            })
        };
        assert!(!hidden(&output), "the fourth column starts off screen");
        let output = frame(2, vec![egui::Event::PointerMoved(first)]);
        let shown = arrows(&output);
        assert_eq!(shown.len(), 1, "only the next arrow on the first page");
        let next = shown[0];
        assert!(next.x > 600.0);
        frame(3, pointer(next, true));
        frame(4, pointer(next, false));
        let mut output = frame(5, Vec::new());
        for tick in 6..20 {
            output = frame(tick, Vec::new());
        }
        assert!(hidden(&output), "the row slid to the next cards");
        let output = frame(
            20,
            vec![egui::Event::PointerMoved(text_center(
                &output,
                "Collection 3",
            ))],
        );
        assert_eq!(arrows(&output).len(), 1, "only the back arrow at the end");
        assert!(arrows(&output)[0].x < 300.0);
    }

    fn pointer(position: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(position),
            egui::Event::PointerButton {
                pos: position,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn the_continue_card_dims_its_cover_on_hover_but_the_recent_card_does_not() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let track = crate::model::demo_tracks().remove(0);
        let recent = vec![track.clone()];
        let mut tick = 0;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1040.0, 1400.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &mut covers,
                        HomeView {
                            language: Language::English,
                            library: &[],
                            library_total: None,
                            recent: &recent,
                            playing: Some(&track),
                            queue_origin: None,
                            connected: true,
                            loading: false,
                            mix_loading: false,
                            mix_playing: false,
                            collections: &[],
                            active_collection: None,
                            pending_collection: None,
                            catalog: &HomeCatalog::default(),
                            active_mix: None,
                            active_mix_playing: false,
                            pending_mix: None,
                            error: None,
                        },
                        &mut Vec::new(),
                    );
                },
            );
            output.textures_delta.clear();
            output
        };
        let at = |output: &egui::FullOutput, label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let dimmed = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.fill == Color32::from_black_alpha(165)
                            && (rect.rect.width() - 64.0).abs() < 0.1)
                })
                .count()
        };
        frame(Vec::new());
        let output = frame(Vec::new());
        assert_eq!(dimmed(&output), 0);
        let (resume, recent_card) = (at(&output, "Continue"), at(&output, "Recent"));
        frame(vec![egui::Event::PointerMoved(resume)]);
        assert_eq!(dimmed(&frame(vec![egui::Event::PointerMoved(resume)])), 1);
        frame(vec![egui::Event::PointerMoved(recent_card)]);
        assert_eq!(
            dimmed(&frame(vec![egui::Event::PointerMoved(recent_card)])),
            0,
            "the Recent card opens a page; it plays nothing"
        );
    }

    #[test]
    fn recent_cards_fill_two_responsive_rows_and_keep_each_tracks_play_action() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let template = crate::model::demo_tracks().remove(0);
        let recent: Vec<_> = (1..=32)
            .map(|id| Track {
                id,
                owner_id: 42,
                title: format!("R{id:02}"),
                artist: "Artist".into(),
                ..template.clone()
            })
            .collect();
        let mut tick = 0;
        let mut frame = |width: f32, tracks: &[Track], events: Vec<egui::Event>| {
            tick += 1;
            let mut action = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 2000.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = show(
                        ui,
                        &mut covers,
                        HomeView {
                            language: Language::English,
                            library: &[],
                            library_total: None,
                            recent: tracks,
                            playing: None,
                            queue_origin: None,
                            connected: true,
                            loading: false,
                            mix_loading: false,
                            mix_playing: false,
                            collections: &[],
                            active_collection: None,
                            pending_collection: None,
                            catalog: &HomeCatalog::default(),
                            active_mix: None,
                            active_mix_playing: false,
                            pending_mix: None,
                            error: None,
                        },
                        &mut Vec::new(),
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };

        for (width, columns) in [
            (330.0, 1),
            (700.0, 3),
            (1040.0, 4),
            (1480.0, 4),
            (2200.0, 4),
        ] {
            frame(width, &recent, Vec::new());
            frame(width, &recent, Vec::new());
            let output = frame(width, &recent, Vec::new()).0;
            let mut cards: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if (rect.rect.height() - 72.0).abs() < 0.1 => {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .collect();
            cards.sort_by(|a, b| {
                a.top()
                    .total_cmp(&b.top())
                    .then(a.left().total_cmp(&b.left()))
            });
            assert_eq!(
                cards.len(),
                columns * 2,
                "Wrong card count at width {width}"
            );
            let (first, second) = cards.split_at(columns);
            assert!(
                first
                    .iter()
                    .all(|card| (card.top() - first[0].top()).abs() < 0.1)
            );
            assert!(
                second
                    .iter()
                    .all(|card| (card.top() - second[0].top()).abs() < 0.1)
            );
            assert!(second[0].top() > first[0].bottom());
            for (left, right) in first.iter().zip(second) {
                assert!((left.left() - right.left()).abs() < 0.1);
                assert!((left.right() - right.right()).abs() < 0.1);
                assert!(
                    left.right() <= width + 0.1,
                    "Card overflows width {width}: {left:?}"
                );
            }
        }

        frame(1040.0, &recent, Vec::new());
        let output = frame(1040.0, &recent, Vec::new()).0;
        let eighth = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "R08" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .expect("The eighth recent listen must fill the second row");
        frame(1040.0, &recent, pointer(eighth, true));
        assert_eq!(
            frame(1040.0, &recent, pointer(eighth, false)).1,
            Some(Action::PlayTrack((42, 8)))
        );

        // Hovering a card dims its cover under a play sign, as in the queue.
        let dimmed = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.fill == Color32::from_black_alpha(165)
                            && (rect.rect.width() - 48.0).abs() < 0.1)
                })
                .count()
        };
        frame(1040.0, &recent, vec![egui::Event::PointerGone]);
        let still = frame(1040.0, &recent, Vec::new()).0;
        assert_eq!(dimmed(&still), 0);
        frame(1040.0, &recent, vec![egui::Event::PointerMoved(eighth)]);
        let hovered = frame(1040.0, &recent, vec![egui::Event::PointerMoved(eighth)]).0;
        assert_eq!(dimmed(&hovered), 1, "only the hovered card dims");

        let output = frame(1040.0, &recent[..3], Vec::new()).0;
        let count = output.shapes.iter().filter(|shape| matches!(&shape.shape, egui::Shape::Rect(rect) if (rect.rect.height() - 72.0).abs() < 0.1)).count();
        assert_eq!(count, 3, "A short history must not invent extra cards");
    }

    fn enter(pressed: bool) -> Vec<egui::Event> {
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: Some(egui::Key::Enter),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]
    }

    #[test]
    fn library_shortcut_shows_the_total_not_the_loaded_preview_and_keeps_unknown_distinct_from_empty()
     {
        for language in [Language::Russian, Language::English] {
            for (total, expected) in [
                (Some(638), language.text("638 треков", "638 tracks")),
                (Some(0), language.text("0 треков", "0 tracks")),
                (Some(1), language.text("1 трек", "1 track")),
                (None, "—"),
            ] {
                let context = egui::Context::default();
                theme::install(&context);
                let mut covers = CoverCache::new();
                let tracks = crate::model::demo_tracks();
                let mut latest = None;
                for tick in 1..=3 {
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(740.0, 200.0),
                            )),
                            time: Some(f64::from(tick) * 0.1),
                            ..Default::default()
                        },
                        |ui| {
                            shortcuts(
                                ui,
                                &mut covers,
                                &HomeView {
                                    language,
                                    library: &tracks[..2],
                                    library_total: total,
                                    recent: &[],
                                    playing: None,
                                    queue_origin: None,
                                    connected: true,
                                    loading: false,
                                    mix_loading: false,
                                    mix_playing: false,
                                    collections: &[],
                                    active_collection: None,
                                    pending_collection: None,
                                    catalog: &HomeCatalog::default(),
                                    active_mix: None,
                                    active_mix_playing: false,
                                    pending_mix: None,
                                    error: None,
                                },
                            );
                        },
                    );
                    output.textures_delta.clear();
                    latest = Some(output);
                }
                let output = latest.unwrap();
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) => Some(text.galley.text()),
                        _ => None,
                    })
                    .collect();
                assert!(
                    labels.contains(&expected),
                    "Missing total {expected}: {labels:?}"
                );
                assert!(!labels.contains(&language.text("2 трека", "2 tracks")));
                assert!(!labels.contains(&language.text("2 треков", "2 tracks")));
                assert!(labels.contains(
                    &language.text("История ваших прослушиваний", "Your listening history")
                ));
            }
        }
    }

    #[test]
    fn playlist_play_button_and_card_body_produce_separate_intents_without_a_click_focus_ring() {
        for language in [Language::Russian, Language::English] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut covers = CoverCache::new();
            let collection = Collection {
                id: "synthetic-playlist".into(),
                title: "Synthetic playlist".into(),
                subtitle: "Supplied test data".into(),
                cover_url: None,
                tracks: Vec::new(),
            };
            let mut output =
                collection_frame(&context, &mut covers, &collection, language, 1, Vec::new()).0;
            for tick in 2..4 {
                output = collection_frame(
                    &context,
                    &mut covers,
                    &collection,
                    language,
                    tick,
                    Vec::new(),
                )
                .0;
            }
            let play_button = |output: &egui::FullOutput| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Circle(circle) if circle.fill == theme::accent() => {
                        Some(circle.center)
                    }
                    _ => None,
                })
            };
            // Like an artist's releases: no button until the pointer is over
            // the card.
            assert_eq!(play_button(&output), None, "hidden without hover");
            let body = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == collection.title => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("Missing playlist title");
            collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                3,
                vec![egui::Event::PointerMoved(body)],
            );
            let output =
                collection_frame(&context, &mut covers, &collection, language, 3, Vec::new()).0;
            let play = play_button(&output).expect("Missing blue playlist play button");
            let card = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.rect.size() == COLLECTION_SIZE => {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .expect("Missing the card");
            assert!(
                card.contains(play) && play.x > card.center().x && play.y > card.center().y,
                "the button sits in the card's bottom-right corner"
            );

            collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                4,
                pointer(play, true),
            );
            let (output, action) = collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                5,
                pointer(play, false),
            );
            assert_eq!(action, Some(Action::PlayCollection(collection.id.clone())));
            let label = language.text("Слушать подборку", "Play playlist");
            assert!(output.platform_output.events.iter().any(|event| matches!(
                event, egui::output::OutputEvent::Clicked(info)
                    if info.label.as_deref() == Some(label) && info.typ == egui::WidgetType::Button
            )));
            // A mouse click leaves no focus ring, so Enter does not replay it.
            let (_, action) =
                collection_frame(&context, &mut covers, &collection, language, 6, enter(true));
            assert_eq!(action, None);
            collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                7,
                enter(false),
            );

            collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                8,
                pointer(body, true),
            );
            let (_, action) = collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                9,
                pointer(body, false),
            );
            assert_eq!(action, Some(Action::OpenCollection(collection.id.clone())));
            let (_, action) = collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                10,
                enter(true),
            );
            assert_eq!(action, Some(Action::OpenCollection(collection.id.clone())));
        }
    }
}

#[cfg(test)]
mod recent_preview_tests {
    use super::*;

    #[test]
    fn preview_limits_only_home_and_retains_distinct_versions_with_matching_titles() {
        let template = crate::model::demo_tracks().remove(0);
        let recent: Vec<_> = (1..=32)
            .map(|id| Track {
                id,
                owner_id: 42,
                title: "Same title".into(),
                release_key: Some((-9, 999)),
                library_source_key: None,
                ..template.clone()
            })
            .collect();
        let preview = recent_preview(&recent, 100);
        assert_eq!(preview.len(), 8);
        assert_eq!(
            preview.iter().map(|track| track.id).collect::<Vec<_>>(),
            (1..=8).collect::<Vec<_>>()
        );
        assert_eq!(recent.len(), 32);
    }

    #[test]
    fn repeated_ids_and_confirmed_library_copies_share_one_preview_card() {
        let original = Track {
            id: 7,
            owner_id: -9,
            library_source_key: None,
            ..crate::model::demo_tracks().remove(0)
        };
        let owned = Track {
            id: 8,
            owner_id: 42,
            library_source_key: Some(original.key()),
            ..original.clone()
        };
        let older = Track {
            library_source_key: None,
            ..owned.clone()
        };
        let other = Track {
            id: 9,
            ..original.clone()
        };
        let recent = vec![older, original.clone(), original, owned, other];
        let preview = recent_preview(&recent, 10);
        assert_eq!(
            preview.iter().map(|track| track.key()).collect::<Vec<_>>(),
            vec![(42, 8), (-9, 9)]
        );
        assert_eq!(recent.len(), 5);
    }

    #[test]
    fn playlist_card_title_and_subtitle_sit_at_the_top_in_vk_style() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let collection = Collection {
            id: "daily-1".into(),
            title: "Плейлист дня 1".into(),
            subtitle: "Вы слушали: kyNZai, pyatno, #вечныйкод".into(),
            cover_url: None,
            tracks: Vec::new(),
        };
        let mut covers = CoverCache::new();
        let mut card_rect = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(400.0, 400.0),
                )),
                ..Default::default()
            },
            |ui| {
                let (response, _) = collection_card(
                    ui,
                    &mut covers,
                    &collection,
                    Language::Russian,
                    PlayState::Idle,
                );
                card_rect = response.rect;
            },
        );
        output.textures_delta.clear();
        let title = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Плейлист дня 1" => {
                    Some(text)
                }
                _ => None,
            })
            .expect("title drawn");
        let subtitle = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text)
                    if text.galley.text() == "Вы слушали: kyNZai, pyatno, #вечныйкод" =>
                {
                    Some(text)
                }
                _ => None,
            })
            .expect("subtitle drawn");
        assert!((title.pos.y - (card_rect.top() + 16.0)).abs() < 1.0);
        assert_eq!(title.galley.rows.len(), 2, "wraps before 'дня 1'");
        assert!(subtitle.pos.y > title.pos.y + title.galley.size().y);
        assert!(subtitle.pos.y + subtitle.galley.size().y < card_rect.center().y);
    }

    #[test]
    fn friend_cards_fit_up_to_five_without_truncating_taste_match_text() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let wide_cols = friend_columns(ui, 1400.0, Language::Russian);
            assert_eq!(wide_cols, 5);
            let card_w = cell_width(1400.0, wide_cols);
            let font = egui::TextStyle::Small.resolve(ui.style());
            let match_w = ui.fonts_mut(|fonts| {
                fonts
                    .layout_no_wrap(
                        "100% · совпадение с вашим вкусом".into(),
                        font,
                        Color32::WHITE,
                    )
                    .size()
                    .x
            });
            assert!(
                card_w >= match_w + 28.0,
                "card_w={card_w} match_w={match_w}"
            );
            assert!(friend_columns(ui, 1000.0, Language::Russian) < 5);
        });
        output.textures_delta.clear();
    }
}
