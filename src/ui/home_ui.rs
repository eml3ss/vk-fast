//! The home page renders data supplied by the application and returns intents.
//! It never invents VK collections or starts authentication or playback itself.
use eframe::egui::{self, Align, Color32, Layout, Response, RichText, Sense, Stroke};

use crate::{
    covers::cover_art::CoverCache,
    i18n::Language,
    model::{AlbumRef, Track},
    ui::carousel::carousel,
    ui::cover_play::{self, PlayState, Playback, state_icon},
    ui::detail_ui::heading_with_link,
    ui::explore_ui,
    ui::flow,
    ui::icons::{self, Icon},
    ui::theme,
    vk::{
        api::{ArtistMix, CatalogMix, FriendPlaylist, HomeCatalog, HomeCollection},
        release_info::counted,
    },
};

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
    /// What the user chose in VK Mix's settings: the first category's
    /// choice, in VK's order (mood, familiarity, language).
    pub mix_choice: Option<&'a str>,
    pub collections: &'a [HomeCollection],
    pub catalog: &'a HomeCatalog,
    /// The Home catalog mix that is current, and whether it is audible.
    pub active_mix: Option<&'a CatalogMix>,
    pub active_mix_playing: bool,
    pub pending_mix: Option<&'a CatalogMix>,
    /// Which album or playlist is current or loading to start.
    pub playback: Playback,
    pub error: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    OpenLibrary,
    OpenRecent,
    /// Play My music or the recent tracks, or pause and resume them.
    PlayLibrary,
    PlayRecent,
    PlayMix,
    PlayCatalogMix(CatalogMix),
    OpenPlaylist(AlbumRef),
    /// Play an album or playlist without opening it, or pause and resume it.
    PlayPlaylist(AlbumRef),
    PlayFriendTrack((i64, i64), (i64, i64)),
    /// More playlists of people with a similar taste.
    OpenFriends,
    /// Everything of VK's own picks.
    OpenEditorial,
    SignIn,
    /// Read Home again after the error it shows.
    Retry,
    /// Open VK Mix settings: mood, familiarity and language.
    ConfigureMix,
    /// Take back everything chosen in VK Mix's settings.
    ResetMix,
    /// Pick the artists "Made for you" is built from.
    ConfigureRecommendations,
}

/// One vertical rhythm for Home: the gap above a section heading equals the
/// gap between that heading and its content (plus egui's item spacing).
pub(crate) const SECTION_GAP: f32 = 10.0;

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
    theme::fade_next_scroll_bar();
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
                    ui.add_space(6.0);
                    if view.connected
                        && ui
                            .button(view.language.text("Повторить", "Retry"))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    {
                        action = Some(Action::Retry);
                    }
                });
        }

        ui.add_space(SECTION_GAP);
        if heading_with_link(
            ui,
            "home-made-for-you",
            view.language.text("Подборки для вас", "Made for you"),
            view.connected.then(|| {
                view.language
                    .text("Настроить рекомендации", "Configure recommendations")
            }),
        ) {
            action = Some(Action::ConfigureRecommendations);
        }
        ui.add_space(SECTION_GAP);
        let opacity = ui.opacity();
        let ready = !view.collections.is_empty() || !view.loading;
        crate::ui::appear::contents(ui, "home-collections", ready);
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
                        let state = view.playback.state(collection.key());
                        let (body, play_clicked) =
                            collection_card(ui, covers, collection, view.language, state);
                        if play_clicked {
                            action = Some(Action::PlayPlaylist(collection.playlist()));
                        } else if body.clicked() {
                            action = Some(Action::OpenPlaylist(collection.playlist()));
                        }
                    });
                },
            );
        }
        ui.set_opacity(opacity);
        let catalog = view.catalog;
        let ready = !catalog.genres.is_empty()
            || !catalog.moods.is_empty()
            || !catalog.friends.is_empty()
            || !catalog.artist_mixes.is_empty()
            || catalog.editorial.is_some();
        crate::ui::appear::contents(ui, "home-catalog", ready);
        action = catalog_sections(ui, covers, &view, rows).or(action.take());
        ui.add_space(8.0);
    });
    action
}

const CARD_GAP: f32 = 16.0;
/// VK's own size for its playlist cards on Home.
pub(crate) const COLLECTION_SIZE: egui::Vec2 = egui::vec2(198.0, 240.0);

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

fn catalog_sections(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &HomeView<'_>,
    rows: &mut TrackRows,
) -> Option<Action> {
    let mut action = None;
    let language = view.language;
    for (key, title, tiles) in [
        (
            "home-genres",
            language.text("Жанры", "Genres"),
            &view.catalog.genres,
        ),
        (
            "home-moods",
            language.text("Настроения и занятия", "Moods and activities"),
            &view.catalog.moods,
        ),
    ] {
        if tiles.is_empty() {
            continue;
        }
        ui.add_space(SECTION_GAP);
        heading_with_link(ui, key, title, None);
        ui.add_space(SECTION_GAP);
        // Two rows filled column by column, like VK: the first tile on top,
        // the second under it, the third on top of the next column.
        let column_count = tiles.len().div_ceil(2);
        let tile_width = flow::columns(ui, key, |room| mix_tile_columns(room, column_count))
            .value(|columns, room| mix_tile_width(room, columns));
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
        let all = view.catalog.friends_all.is_some();
        if heading_with_link(
            ui,
            "home-friends-heading",
            language.text("Слушайте друг друга", "Listen with friends"),
            all.then(|| language.text("Показать все", "Show all")),
        ) {
            action = Some(Action::OpenFriends);
        }
        ui.add_space(SECTION_GAP);
        let friends = &view.catalog.friends;
        let width = flow::columns(ui, "home-friends", |room| {
            friend_columns(room, friends.len())
        })
        .value(|columns, room| cell_width(room, columns));
        let label = match_label_size(ui, width, friends, language);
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
                    if let Some(intent) = friend_card(ui, covers, friend, width, label, view, rows)
                    {
                        action = Some(intent);
                    }
                });
            },
        );
    }

    if !view.catalog.artist_mixes.is_empty() {
        ui.add_space(SECTION_GAP);
        heading_with_link(
            ui,
            "home-artist-mixes-heading",
            language.text("Микс по исполнителям", "Artist mixes"),
            None,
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

    if let Some(block) = &view.catalog.editorial {
        ui.add_space(SECTION_GAP);
        let cards = explore_ui::View {
            language,
            playback: view.playback,
            active_mix: None,
            pending_mix: None,
            audible: view.active_mix_playing,
        };
        ui.push_id("home-editorial", |ui| {
            if explore_ui::heading(ui, language, block) {
                action = Some(Action::OpenEditorial);
            }
            use crate::vk::api::ExploreTarget::Playlist;
            match explore_ui::cards(ui, covers, &cards, block) {
                Some(explore_ui::Action::Open(Playlist(own))) => {
                    action = Some(Action::OpenPlaylist(own));
                }
                Some(explore_ui::Action::Play(Playlist(own))) => {
                    action = Some(Action::PlayPlaylist(own));
                }
                _ => {}
            }
        });
    }
    action
}

/// Minimum genre or mood card size, and its fixed height.
pub(crate) const TILE_SIZE: egui::Vec2 = egui::vec2(198.0, 48.0);
pub(crate) const TILE_GAP: egui::Vec2 = egui::vec2(12.0, 8.0);
const TILE_DISC: f32 = 12.0;

/// Responsive width for a genre/mood tile: fits all columns evenly across the
/// window when they fit at `TILE_SIZE.x`, and only overflows into horizontal
/// scroll when the window is too narrow — snapping visible columns edge to
/// edge like "Listen with friends". This is how many of them are visible.
fn mix_tile_columns(available: f32, total_columns: usize) -> usize {
    let max_fit = ((available + TILE_GAP.x) / (TILE_SIZE.x + TILE_GAP.x))
        .floor()
        .max(1.0) as usize;
    total_columns.max(1).min(max_fit)
}

fn mix_tile_width(available: f32, visible: usize) -> f32 {
    ((available - TILE_GAP.x * visible.saturating_sub(1) as f32) / visible as f32).max(TILE_SIZE.x)
}

/// The shade from the left for a card picture of `color` (a neutral
/// picture has none and gets the default dark blue one): the dark,
/// slightly tinted header shade, fading out along the same S-curve, so the
/// name on the left reads on any picture. Always the dark one, also in a
/// light theme, since the name on the picture is white.
pub(crate) fn tile_shade(color: Option<Color32>) -> Vec<Color32> {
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
    let shade =
        crate::ui::palette::dark_scene(|| crate::ui::detail_ui::fade_color(color)).to_array();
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
pub(crate) fn mix_tile(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    tile: &crate::vk::api::MixTile,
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
    label: f32,
    view: &HomeView<'_>,
    track_rows: &mut TrackRows,
) -> Option<Action> {
    let language = view.language;
    let rows = friend.tracks.len().min(3);
    let height = friend_card_height(friend);
    let (rect, response) = card(ui, egui::vec2(width, height), &friend.playlist.title, false);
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
            .max_rect(egui::Rect::from_min_max(
                header.min + egui::vec2(FRIEND_TEXT, 12.0),
                header.max - egui::vec2(FRIEND_TEXT_END, 12.0),
            ))
            .layout(Layout::top_down(Align::Min)),
    );
    text.set_clip_rect(ui.clip_rect().intersect(header));
    text.spacing_mut().item_spacing.y = 3.0;
    if let Some(percent) = friend.match_percent {
        text.add(
            egui::Label::new(
                RichText::new(match_label(percent, language))
                    .size(label)
                    .color(on_picture(
                        theme::tone(Color32::from_rgb(196, 210, 230)),
                        235,
                    )),
            )
            .truncate()
            .selectable(false),
        );
    }
    // Only the match line may come that near the edge.
    text.set_max_width(width - 2.0 * FRIEND_TEXT);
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
            crate::covers::cover_lookup::cover(track).as_deref(),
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
pub(crate) fn artist_mix_card(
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

/// "97% · совпадение с вашим вкусом" on a friend's playlist card.
fn match_label(percent: u8, language: Language) -> String {
    format!(
        "{percent}% · {}",
        language.text("совпадение с вашим вкусом", "match with your taste")
    )
}

/// How far a friend card's text is from its left edge, and the match line at
/// least from its right one.
const FRIEND_TEXT: f32 = 14.0;
const FRIEND_TEXT_END: f32 = 8.0;

/// The width friend cards stay about as wide as, and their least one.
const FRIEND_WIDTH: f32 = 240.0;
const FRIEND_MIN_WIDTH: f32 = 200.0;

/// Column count for "Listen with friends": the one that brings the cards
/// nearest to `FRIEND_WIDTH`. Past five there are never more columns than
/// cards, which would leave a gap.
fn friend_columns(width: f32, friends: usize) -> usize {
    let mut columns = 1;
    while columns < friends.max(5) {
        let more = cell_width(width, columns + 1);
        // Of the two, the nearer one by ratio.
        if more < FRIEND_MIN_WIDTH
            || cell_width(width, columns) * more < FRIEND_WIDTH * FRIEND_WIDTH
        {
            break;
        }
        columns += 1;
    }
    columns
}

/// The match line's size, the same on every card: a little smaller than
/// usual where the longest one would not fit a card of `width`.
fn match_label_size(
    ui: &egui::Ui,
    width: f32,
    friends: &[FriendPlaylist],
    language: Language,
) -> f32 {
    let font = egui::TextStyle::Small.resolve(ui.style());
    let longest = friends
        .iter()
        .filter_map(|friend| friend.match_percent)
        .map(|percent| match_label_width(ui, percent, language, font.clone()))
        .fold(1.0, f32::max);
    let room = width - FRIEND_TEXT - FRIEND_TEXT_END;
    if longest <= room {
        return font.size;
    }
    // In quarters of a point, so a resized window needs few glyph sizes.
    (font.size * room / longest * 4.0).floor() / 4.0
}

fn match_label_width(ui: &egui::Ui, percent: u8, language: Language, font: egui::FontId) -> f32 {
    let text = match_label(percent, language);
    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font, Color32::WHITE).size().x)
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
/// And how tall its capitals are.
const INTER_CAP_HEIGHT: f32 = 1490.0 / 2048.0;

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
    let moving =
        view.mix_playing && crate::ui::animations::on(crate::ui::animations::Kind::MixCard);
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
    // As on VK's site, a choice made in the settings takes the place of the
    // button that opens them.
    let second = view.mix_choice.unwrap_or(configure);
    let row = icons::button_width(ui, label)
        + if view.connected {
            8.0 + icons::button_width(ui, second)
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
        if let Some(choice) = view.mix_choice {
            // One button: the name opens the settings, the cross in the
            // icon's place takes everything chosen there back.
            let response = icons::button(&mut buttons, Icon::Close, choice, true);
            let cross = response.rect.left() + CHOICE_CROSS;
            let on_cross = |at: Option<egui::Pos2>| at.is_some_and(|at| at.x < cross);
            if response.clicked() {
                clicked = Some(if on_cross(response.interact_pointer_pos()) {
                    Action::ResetMix
                } else {
                    Action::ConfigureMix
                });
            }
            let hint = if on_cross(response.hover_pos()) {
                view.language.text("Сбросить настройки", "Reset settings")
            } else {
                configure
            };
            response.on_hover_text(hint);
        } else if icons::button(&mut buttons, Icon::Sliders, configure, true).clicked() {
            clicked = Some(Action::ConfigureMix);
        }
    }
    clicked
}

/// How much of a choice's button on the VK Mix card, from its left edge,
/// answers for the cross.
const CHOICE_CROSS: f32 = 34.0;

/// How many tracks a collage looks through for four different covers.
const COLLAGE_TRACKS: usize = 32;

/// The covers of a list: four different ones, or the first while there are
/// fewer, since neighbours are often from one album.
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
    let mut urls = Vec::with_capacity(4);
    for track in tracks.iter().take(COLLAGE_TRACKS) {
        if let Some(url) = crate::covers::cover_lookup::cover(track)
            && !urls.contains(&url)
        {
            urls.push(url);
            if urls.len() == 4 {
                break;
            }
        }
    }
    if urls.len() < 4 {
        image(ui, covers, rect, urls.first().map(|url| &**url), 0);
        return;
    }
    let size = (rect.width() - 2.0) * 0.5;
    for (index, url) in urls.iter().enumerate() {
        let origin = rect.min
            + egui::vec2(
                (index % 2) as f32 * (size + 2.0),
                (index / 2) as f32 * (size + 2.0),
            );
        image(
            ui,
            covers,
            egui::Rect::from_min_size(origin, egui::vec2(size, size)),
            Some(url),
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

/// A card that opens something. `whole` keeps it lit while the pointer is
/// over a control inside it.
fn card(ui: &mut egui::Ui, size: egui::Vec2, label: &str, whole: bool) -> (egui::Rect, Response) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        response.request_focus();
    }
    let lit = response.hovered() || response.has_focus() || (whole && response.contains_pointer());
    let fill = if lit {
        theme::tone(Color32::from_rgb(31, 38, 49))
    } else {
        theme::surface()
    };
    ui.painter().rect_filled(rect, 12.0, fill);
    if lit {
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

/// Two lines in the middle of `area`, as the eye sees them: as much space
/// above the title's capitals as below the subtitle's baseline.
fn centred_lines(ui: &egui::Ui, area: egui::Rect, title: &str, subtitle: &str) {
    const GAP: f32 = 3.0;
    const TITLE: f32 = 16.0;
    let line = |text: RichText| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            area.width(),
            egui::TextStyle::Body,
        )
    };
    let title = line(RichText::new(title).size(TITLE).family(theme::semibold()));
    let subtitle = line(RichText::new(subtitle).small().color(theme::muted()));
    let capitals = baseline(&title) - TITLE * INTER_CAP_HEIGHT;
    let below = title.size().y + GAP;
    let height = below + baseline(&subtitle) - capitals;
    let top = area.center().y - height * 0.5 - capitals;
    let painter = ui.painter();
    painter.galley(
        egui::pos2(area.left(), top),
        title,
        ui.visuals().text_color(),
    );
    painter.galley(
        egui::pos2(area.left(), top + below),
        subtitle,
        theme::muted(),
    );
}

/// The covers at the left of a shortcut, and the space around them.
const SHORTCUT_COVERS: f32 = 72.0;
const SHORTCUT_PADDING: f32 = 12.0;
/// The narrowest a shortcut gets: its name and the line under it still fit.
const SHORTCUT_WIDTH: f32 = 220.0;

/// What a shortcut shows at its left.
enum ShortcutArt<'a> {
    /// A list's covers, or the icon while it is empty.
    Tracks(&'a [Track], Icon),
    Cover(Option<&'a str>),
}

struct Shortcut<'a> {
    title: &'a str,
    subtitle: String,
    art: ShortcutArt<'a>,
    state: PlayState,
    open: Action,
    /// Nothing to play yet: the covers are a part of the card.
    play: Option<Action>,
}

/// The row under VK Mix: My music, the recent tracks and the album or
/// playlist VK shows as played lately. The covers are at the left of a low
/// card, the name and a line about it beside them.
fn shortcuts(ui: &mut egui::Ui, covers: &mut CoverCache, view: &HomeView<'_>) -> Option<Action> {
    let language = view.language;
    let tracks = |total: usize| {
        counted(
            total as u64,
            language,
            ["трек", "трека", "треков"],
            ["track", "tracks"],
        )
    };
    let list_state = |origin: &str| {
        PlayState::new(
            false,
            view.queue_origin == Some(origin) && view.playing.is_some(),
            view.active_mix_playing,
        )
    };
    let mut entries = vec![
        Shortcut {
            title: language.text("Моя музыка", "My music"),
            subtitle: view.library_total.map_or_else(|| "—".to_owned(), tracks),
            art: ShortcutArt::Tracks(view.library, Icon::Library),
            state: list_state("library"),
            open: Action::OpenLibrary,
            play: (!view.library.is_empty()).then_some(Action::PlayLibrary),
        },
        Shortcut {
            title: language.text("Недавнее", "Recent"),
            subtitle: if view.recent.is_empty() {
                language
                    .text("История ваших прослушиваний", "Your listening history")
                    .to_owned()
            } else {
                tracks(view.recent.len())
            },
            art: ShortcutArt::Tracks(view.recent, Icon::Clock),
            state: list_state("recent"),
            open: Action::OpenRecent,
            play: (!view.recent.is_empty()).then_some(Action::PlayRecent),
        },
    ];
    if let Some(playlist) = &view.catalog.recent {
        entries.push(Shortcut {
            // VK's own stand-in for a name it has not told yet.
            title: if playlist.title.eq_ignore_ascii_case("unnamed") {
                language.text("Альбом", "Album")
            } else {
                &playlist.title
            },
            subtitle: language
                .text("Недавно слушали", "Recently played")
                .to_owned(),
            art: ShortcutArt::Cover(playlist.cover_url.as_deref()),
            state: view.playback.state((playlist.owner_id, playlist.id)),
            open: Action::OpenPlaylist(playlist.clone()),
            play: Some(Action::PlayPlaylist(playlist.clone())),
        });
    }
    let height = SHORTCUT_COVERS + 2.0 * SHORTCUT_PADDING;
    let count = entries.len();
    let columns = flow::columns(ui, "home-shortcuts", |room| shortcut_columns(room, count));
    let stride = height + ui.spacing().item_spacing.y + 8.0;
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(
            ui.available_width(),
            columns.height(count, None, |_, _| stride, stride - height),
        ),
        Sense::hover(),
    );
    let mut action = None;
    for (index, entry) in entries.iter().enumerate() {
        let rect = columns.rect(|columns, room| {
            let (row, column) = flow::Columns::spot(index, columns, None);
            // A last row with fewer cards is filled by them.
            let width = cell_width(room, columns.min(count - row as usize * columns));
            egui::Rect::from_min_size(
                area.min + egui::vec2(column * (width + 16.0), row * stride),
                egui::vec2(width, height),
            )
        });
        let mut cell = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("home-shortcut", index))
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        let ui = &mut cell;
        let (rect, response) = card(ui, rect.size(), entry.title, true);
        let art = egui::Rect::from_min_size(
            rect.min + egui::Vec2::splat(SHORTCUT_PADDING),
            egui::Vec2::splat(SHORTCUT_COVERS),
        );
        match entry.art {
            ShortcutArt::Tracks(tracks, icon) => collage(ui, covers, art, tracks, icon),
            ShortcutArt::Cover(url) => image(ui, covers, art, url, 0),
        }
        centred_lines(
            ui,
            egui::Rect::from_min_max(
                egui::pos2(art.right() + 14.0, rect.top()),
                egui::pos2(rect.right() - SHORTCUT_PADDING, rect.bottom()),
            ),
            entry.title,
            &entry.subtitle,
        );
        if let Some(play) = &entry.play
            && covers_play(ui, language, art, entry.state)
        {
            action = Some(play.clone());
        }
        if response.clicked() {
            action = Some(entry.open.clone());
        }
    }
    action
}

/// All the shortcuts in one row while each is wide enough.
fn shortcut_columns(width: f32, cards: usize) -> usize {
    (1..=cards)
        .rev()
        .find(|columns| cell_width(width, *columns) >= SHORTCUT_WIDTH)
        .unwrap_or(1)
}

/// The covers of a card that opens a page: under the pointer they darken
/// under Play or Pause, and a click there plays instead of opening it. While
/// its tracks are loading to start, the arc spins there.
fn covers_play(ui: &egui::Ui, language: Language, art: egui::Rect, state: PlayState) -> bool {
    let id = ui.id().with("covers-play");
    let response = ui.interact(art, id, Sense::click());
    if response.clicked() {
        // As on the round buttons: a click leaves no focus behind.
        response.surrender_focus();
    }
    let pause = state == PlayState::Playing;
    if response.hovered() || response.has_focus() || state == PlayState::Pending {
        ui.painter()
            .rect_filled(art, 6.0, Color32::from_black_alpha(165));
        state_icon(ui, id.with("sign"), cover_sign(art), state, Color32::WHITE);
    }
    let label = if pause {
        language.text("Пауза", "Pause")
    } else {
        language.text("Воспроизвести", "Play")
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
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

/// A playlist VK made for the account, the way VK shows it: its picture
/// over the whole card, the name and the subtitle at the bottom on VK Mix's
/// shade, and, as on an artist's releases, the play button in the corner
/// only while the pointer is over the card. While it is the current queue
/// the card has an accent outline.
pub(crate) fn collection_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    collection: &HomeCollection,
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
    let top_crop = if collection.id.ends_with("_-21") {
        0.34
    } else {
        0.0
    };
    let painted = collection
        .cover_url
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
    use crate::ui::carousel::{next_stop, previous_stop};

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
        tuned_hero_frame(context, state, language, tick, events, None)
    }

    fn tuned_hero_frame(
        context: &egui::Context,
        state: PlayState,
        language: Language,
        tick: u32,
        events: Vec<egui::Event>,
        choice: Option<&str>,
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
                        mix_choice: choice,
                        collections: &[],
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        playback: Playback::default(),
                        error: None,
                    },
                );
            },
        );
        output.textures_delta.clear();
        (output, action)
    }

    #[test]
    fn a_choice_takes_the_place_of_the_configure_button_on_the_mix_card() {
        let state = PlayState {
            connected: true,
            loading: false,
            playing: false,
        };
        let context = egui::Context::default();
        theme::install(&context);
        let frame = |tick, events, choice| {
            let russian = Language::Russian;
            tuned_hero_frame(&context, state, russian, tick, events, choice)
        };
        let settled = |tick, choice| {
            for tick in tick..tick + 2 {
                frame(tick, Vec::new(), choice);
            }
            frame(tick + 2, Vec::new(), choice).0
        };
        let second = |output: &egui::FullOutput| {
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
            let [listen, second] = buttons[..] else {
                panic!("two buttons, not {buttons:?}");
            };
            assert!((second.left() - listen.right() - 8.0).abs() < 0.5);
            assert!(((listen.left() + second.right()) / 2.0 - 370.0).abs() < 0.5);
            second
        };
        let shown = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().any(
                |shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label),
            )
        };
        let configure = second(&settled(1, None));
        // The same button, as wide as its name needs.
        let output = settled(4, Some("Грустно"));
        let choice = second(&output);
        assert_eq!(choice.y_range(), configure.y_range());
        assert!(choice.width() < configure.width());
        assert!(shown(&output, "Грустно") && !shown(&output, "Настроить"));
        assert!(shown(&output, "Музыкальные рекомендации для вас"));
        assert!(second(&settled(7, Some("Иностранный"))).width() > configure.width());
        settled(10, Some("Грустно"));
        // The name opens the settings, the cross on the left resets them.
        for (tick, x, expected) in [
            (13, 60.0, Action::ConfigureMix),
            (15, 20.0, Action::ResetMix),
        ] {
            let target = choice.left_center() + egui::vec2(x, 0.0);
            frame(tick, pointer(target, true), Some("Грустно"));
            let (_, action) = frame(tick + 1, pointer(target, false), Some("Грустно"));
            assert_eq!(action, Some(expected));
        }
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
        collection: &HomeCollection,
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
                        mix_choice: None,
                        collections: std::slice::from_ref(collection),
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        playback: Playback::default(),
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
                        mix_choice: None,
                        collections: &[],
                        catalog,
                        active_mix: catalog.genres.first().map(|tile| &tile.mix),
                        active_mix_playing: true,
                        pending_mix: None,
                        playback: Playback::default(),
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
        let cover = 32.0;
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
                        mix_choice: None,
                        collections: &[],
                        catalog: &catalog,
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        playback: Playback::default(),
                        error: None,
                    };
                    let mut rows = Vec::new();
                    friend_card(ui, &mut covers, &friend, 300.0, 12.0, &view, &mut rows);
                    // Its track row goes to the app for the track menu.
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].1.key(), track.key());
                    assert!(rows[0].0.sense.senses_click());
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
            "friend row: above {above}, below {below}"
        );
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
        let tile = |id: &str, title: &str| crate::vk::api::MixTile {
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
        let tile = |room, columns| mix_tile_width(room, mix_tile_columns(room, columns));
        let wide_tile = tile(1340.0, 6);
        assert!((6.0 * wide_tile + 5.0 * TILE_GAP.x - 1340.0).abs() < 0.5);
        let narrow_tile = tile(1000.0, 6);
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
            editorial: None,
            genres: vec![crate::vk::api::MixTile {
                id: "pop_genre".into(),
                title: "Поп".into(),
                image_url: None,
                mix: genre.clone(),
            }],
            moods: vec![crate::vk::api::MixTile {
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
            friends_all: Some(crate::vk::api::ExploreSource::Section("synthetic".into())),
            artist_mixes: vec![ArtistMix {
                title: "Synthetic Mix Artist".into(),
                description: "A, B, C".into(),
                photo_url: None,
                background_url: None,
                mix: artist.clone(),
            }],
            recent: None,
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
        assert_eq!(click("Показать все"), Some(Action::OpenFriends));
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
    fn every_show_all_stands_level_with_its_heading() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let playlist = AlbumRef {
            id: 36,
            owner_id: -7,
            title: "Picked".into(),
            access_key: None,
            cover_url: None,
        };
        let catalog = HomeCatalog {
            editorial: Some(crate::vk::api::ExploreBlock {
                id: "editorial".into(),
                title: "Собрано редакцией".into(),
                subtitle: String::new(),
                all: Some(crate::vk::api::ExploreLink {
                    title: "Собрано редакцией".into(),
                    source: crate::vk::api::ExploreSource::Section("synthetic".into()),
                }),
                list: false,
                items: crate::vk::api::ExploreItems::Cards(
                    crate::vk::api::ExploreLook::Cover,
                    vec![crate::vk::api::ExploreCard {
                        title: "Picked".into(),
                        subtitle: String::new(),
                        image_url: None,
                        target: crate::vk::api::ExploreTarget::Playlist(playlist),
                    }],
                ),
            }),
            ..Default::default()
        };
        let mut output = egui::FullOutput::default();
        for tick in 1..4 {
            output = catalog_frame(&context, &mut covers, &catalog, tick, Vec::new()).0;
        }
        for (heading, link) in [
            ("Подборки для вас", "Настроить рекомендации"),
            ("Собрано редакцией", "Показать все"),
        ] {
            // On one line, and level by the letters as they are drawn.
            let letters = |label: &str| {
                let found = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        let row = &text.galley.rows[0];
                        let line = row.pos.y + row.glyphs[0].pos.y;
                        let middle = text.galley.mesh_bounds.center().y;
                        Some((text.pos.y + line, text.pos.y + middle))
                    }
                    _ => None,
                });
                found.unwrap_or_else(|| panic!("Missing {label}"))
            };
            let (heading, link) = (letters(heading), letters(link));
            assert_eq!(heading.0, link.0);
            assert!((heading.1 - link.1).abs() <= 1.0, "{heading:?} {link:?}");
        }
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
        collections: &[HomeCollection],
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
                        mix_choice: None,
                        collections,
                        catalog: &HomeCatalog::default(),
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        playback: Playback::default(),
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
            mix_choice: None,
            collections: &[],
            catalog: &catalog,
            active_mix: None,
            active_mix_playing: audible,
            pending_mix: None,
            playback: Playback::default(),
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
                            mix_choice: None,
                            collections: &collections,
                            catalog: &HomeCatalog::default(),
                            active_mix: None,
                            active_mix_playing: false,
                            pending_mix: None,
                            playback: Playback::default(),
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
        // On the heading's line, at its right.
        let configure = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Настроить рекомендации" => {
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

    fn eight_collections() -> Vec<HomeCollection> {
        (0..8)
            .map(|index| HomeCollection {
                id: format!("c{index}"),
                owner_id: 42,
                playlist_id: -21 - index,
                title: format!("Collection {index}"),
                subtitle: String::new(),
                cover_url: None,
                access_key: None,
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
    fn shortcuts_play_from_their_covers_and_open_from_the_rest_of_the_card() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let track = crate::model::demo_tracks().remove(0);
        let recent = vec![track.clone()];
        let album = AlbumRef {
            id: 5,
            owner_id: -7,
            title: "Synthetic album".into(),
            access_key: Some("synthetic".into()),
            cover_url: None,
        };
        let catalog = HomeCatalog {
            recent: Some(album.clone()),
            ..Default::default()
        };
        let mut tick = 0;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1;
            let mut action = None;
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
                    action = show(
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
                            mix_choice: None,
                            collections: &[],
                            catalog: &catalog,
                            active_mix: None,
                            active_mix_playing: false,
                            pending_mix: None,
                            playback: Playback::default(),
                            error: None,
                        },
                        &mut Vec::new(),
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };
        let find = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        let dimmed = |output: &egui::FullOutput| {
            output
                .shapes
                .iter()
                .filter(|shape| {
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.fill == Color32::from_black_alpha(165)
                            && (rect.rect.width() - SHORTCUT_COVERS).abs() < 0.1)
                })
                .count()
        };
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        assert_eq!(dimmed(&output), 0);
        assert!(find(&output, "Continue").is_none());
        let recent_card = find(&output, "Recent").expect("Recent shortcut card");
        let library_card = find(&output, "My music").expect("My music shortcut card");
        let album_card = find(&output, "Synthetic album").expect("the album played lately");
        assert!(
            (library_card.y - recent_card.y).abs() < 4.0
                && (recent_card.y - album_card.y).abs() < 4.0,
            "one row, whatever letters hang below the line"
        );
        // The covers are at the left of the card, a third of the row wide.
        let covers_of = |card: egui::Pos2| {
            let step = (1040.0 + 16.0) / 3.0;
            egui::pos2(
                (card.x / step).floor() * step + SHORTCUT_PADDING + SHORTCUT_COVERS * 0.5,
                card.y,
            )
        };
        let mut click = |position: egui::Pos2| {
            frame(pointer(position, true));
            let (output, action) = frame(pointer(position, false));
            (dimmed(&output), action)
        };
        assert_eq!(click(recent_card), (0, Some(Action::OpenRecent)));
        assert_eq!(click(library_card), (0, Some(Action::OpenLibrary)));
        assert_eq!(click(covers_of(recent_card)), (1, Some(Action::PlayRecent)));
        assert_eq!(
            click(album_card),
            (0, Some(Action::OpenPlaylist(album.clone())))
        );
        assert_eq!(
            click(covers_of(album_card)),
            (1, Some(Action::PlayPlaylist(album.clone())))
        );
        // Nothing to play yet: the placeholder is a part of the card.
        assert_eq!(
            click(covers_of(library_card)),
            (0, Some(Action::OpenLibrary))
        );
    }

    #[test]
    fn shortcuts_share_a_row_while_they_fit_and_the_last_fills_its_own() {
        for (width, cards, columns) in [
            (1300.0, 3, 3),
            (700.0, 3, 3),
            (600.0, 3, 2),
            (600.0, 2, 2),
            (300.0, 3, 1),
            (100.0, 2, 1),
        ] {
            assert_eq!(shortcut_columns(width, cards), columns, "{width} {cards}");
        }
    }

    #[test]
    fn a_collage_shows_four_different_covers_or_the_first_one_whole() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let track = |cover: &str| Track {
            cover_url: Some(format!("https://images.example.test/{cover}.jpg")),
            album: None,
            ..crate::model::demo_tracks().remove(0)
        };
        let mut placeholders = |tracks: &[Track]| {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                let art = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(72.0));
                collage(ui, &mut covers, art, tracks, Icon::Clock);
            });
            output.textures_delta.clear();
            // Nothing has loaded: each cover is its placeholder's square.
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) => Some(rect.rect.width()),
                    _ => None,
                })
                .filter(|width| *width == 72.0 || *width == 35.0)
                .collect::<Vec<_>>()
        };
        let list = |names: &[&str]| names.iter().map(|name| track(name)).collect::<Vec<_>>();
        assert_eq!(placeholders(&list(&["a", "a", "b", "b", "c"])), [72.0]);
        assert_eq!(
            placeholders(&list(&["a", "a", "b", "b", "c", "d", "e"])),
            [35.0; 4]
        );
    }

    #[test]
    fn a_shortcuts_lines_stand_in_the_middle_beside_its_covers() {
        let context = egui::Context::default();
        theme::install(&context);
        let area = egui::Rect::from_min_size(egui::pos2(98.0, 20.0), egui::vec2(300.0, 96.0));
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            centred_lines(ui, area, "Моя музыка", "696 треков");
        });
        output.textures_delta.clear();
        let letters = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        let row = &text.galley.rows[0];
                        let glyph = &row.row.glyphs[0];
                        let baseline = text.pos.y + row.pos.y + glyph.pos.y;
                        Some((baseline + glyph.uv_rect.offset.y, baseline))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("Missing {label}"))
        };
        let above = letters("Моя музыка").0 - area.top();
        let below = area.bottom() - letters("696 треков").1;
        assert!((above - below).abs() <= 1.0, "above {above}, below {below}");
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
                                    mix_choice: None,
                                    collections: &[],
                                    catalog: &HomeCatalog::default(),
                                    active_mix: None,
                                    active_mix_playing: false,
                                    pending_mix: None,
                                    playback: Playback::default(),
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
            let collection = HomeCollection {
                id: "42_-24".into(),
                owner_id: 42,
                playlist_id: -24,
                title: "Synthetic playlist".into(),
                subtitle: "Supplied test data".into(),
                cover_url: None,
                access_key: None,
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
            assert_eq!(action, Some(Action::PlayPlaylist(collection.playlist())));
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
            assert_eq!(action, Some(Action::OpenPlaylist(collection.playlist())));
            let (_, action) = collection_frame(
                &context,
                &mut covers,
                &collection,
                language,
                10,
                enter(true),
            );
            assert_eq!(action, Some(Action::OpenPlaylist(collection.playlist())));
        }
    }
}

#[cfg(test)]
mod recent_preview_tests {
    use super::*;

    #[test]
    fn playlist_card_title_and_subtitle_sit_at_the_top_in_vk_style() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let collection = HomeCollection {
            id: "42_-25".into(),
            owner_id: 42,
            playlist_id: -25,
            title: "Плейлист дня 1".into(),
            subtitle: "Вы слушали: kyNZai, pyatno, #вечныйкод".into(),
            cover_url: None,
            access_key: None,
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
    fn friend_cards_stay_about_as_wide_on_any_page_with_the_taste_match_uncut() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let friend = |percent| FriendPlaylist {
            playlist: AlbumRef {
                id: 1,
                owner_id: 2,
                title: "Synthetic playlist".into(),
                access_key: None,
                cover_url: None,
            },
            owner_name: "Synthetic Friend".into(),
            owner_photo: None,
            match_percent: Some(percent),
            color: None,
            tracks: Vec::new(),
        };
        let friends: Vec<_> = (0..8).map(|index| friend(97 - index)).collect();
        for (width, columns) in [(714.0, 3), (931.0, 4), (1056.0, 4)] {
            assert_eq!(friend_columns(width, friends.len()), columns, "{width}");
        }
        // Five cards share a wide page instead of leaving a gap.
        assert_eq!(friend_columns(1800.0, 5), 5);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let usual = egui::TextStyle::Small.resolve(ui.style()).size;
            for width in (500..=1800).step_by(10) {
                let width = width as f32;
                let card = cell_width(width, friend_columns(width, friends.len()));
                assert!((200.0..=310.0).contains(&card), "{width}: {card}");
                for language in [Language::Russian, Language::English] {
                    let size = match_label_size(ui, card, &friends, language);
                    assert!(size <= usual && size > usual * 0.8, "{card}: {size}");
                    let font = egui::FontId::proportional(size);
                    let label = match_label_width(ui, 97, language, font);
                    assert!(FRIEND_TEXT + label < card, "{card}: {label}");
                }
            }
        });
        output.textures_delta.clear();
    }
}
