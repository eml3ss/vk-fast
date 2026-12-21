//! Music publisher pages use the same artwork cache and theme as release pages.
use crate::{
    covers::cover_art::CoverCache,
    i18n::Language,
    model::AlbumRef,
    ui::cover_play::{self, Playback},
    ui::detail_ui,
    ui::icons::{self, Icon},
    ui::search_ui,
    ui::theme,
    vk::api::{ApiError, OwnerClosed, OwnerPage, PlaylistCreator, UserPlaylist},
};
use eframe::egui::{self, Align, FontId, Layout, RichText, Sense};

pub enum Action {
    OpenPlaylist(AlbumRef),
    PlayPlaylist(AlbumRef),
    /// "Show all" under the rows of the "All" tab.
    ShowAll,
    More,
    Retry,
}

/// Which part of a community or user page is shown. "All" is the default:
/// a couple of playlist rows on top, then the tracks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    Tracks,
    Playlists,
}

impl Tab {
    /// In the order they are shown.
    pub const ALL: [Self; 3] = [Self::All, Self::Tracks, Self::Playlists];
}

/// Between the tabs and a list without a heading, as in the search.
pub const TAB_GAP: f32 = 10.0;

/// Playlist rows "All" shows before the tracks.
const ALL_PLAYLIST_ROWS: usize = 2;

/// The header and the tabs. Returns whether the tabs have contents to show:
/// a closed page only says why it is closed.
pub fn top(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    reference: &PlaylistCreator,
    page: Option<&OwnerPage>,
    tab: &mut Tab,
) -> bool {
    header(
        ui,
        covers,
        language,
        page.map_or(reference, |page| &page.creator),
        page,
    );
    if let Some(description) = page.and_then(|page| page.description.as_deref()) {
        detail_ui::playlist_description(ui, description);
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        for item in Tab::ALL {
            let label = match item {
                Tab::All => language.text("Всё", "All"),
                Tab::Tracks => language.text("Треки", "Tracks"),
                Tab::Playlists => language.text("Плейлисты", "Playlists"),
            };
            ui.selectable_value(tab, item, label);
        }
    });
    if let Some(closed) = page.and_then(|page| page.closed) {
        // Nothing to list in any tab: just why, under the tabs.
        ui.add_space(16.0);
        message(ui, closed_message(closed, language));
        return false;
    }
    true
}

/// The playlists of the tab, unless it is "Tracks". The caller owns the
/// scroll area and draws the tracks below.
pub fn playlists(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    page: Option<&OwnerPage>,
    loading: bool,
    playback: Playback,
    tab: Tab,
) -> Option<Action> {
    if tab == Tab::Tracks {
        return None;
    }
    let mut action = None;
    if tab == Tab::All {
        ui.add_space(16.0);
        theme::inset_heading(ui, |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(language.text("Плейлисты", "Playlists"))
                        .size(20.0)
                        .family(theme::semibold()),
                )
                .selectable(false),
            )
        });
        ui.add_space(10.0);
    } else {
        // The tab itself says what is listed.
        ui.add_space(TAB_GAP);
    }
    let Some(page) = page else {
        if loading {
            // Inset like the page's headings and messages.
            theme::inset_heading(ui, |ui| ui.spinner());
        }
        return action;
    };
    let limit = (tab == Tab::All).then_some(ALL_PLAYLIST_ROWS);
    let (selected, cut) = grid(ui, covers, language, &page.playlists, playback, limit);
    action = selected;
    if cut && detail_ui::expand_button(ui, language, false) {
        action = Some(Action::ShowAll);
    }
    // "All" shows a few rows; when it has none, it says why.
    if tab == Tab::All && !page.playlists.is_empty() {
        return action;
    }
    if let Some(error) = &page.playlists_error {
        if !page.playlists.is_empty() {
            ui.add_space(12.0);
        }
        let text = if *error == ApiError::Rejected {
            language
                .text(
                    "VK не предоставил доступ к плейлистам.",
                    "VK did not grant access to these playlists.",
                )
                .into()
        } else {
            error.localized(language)
        };
        message(ui, text);
        ui.add_space(8.0);
        if theme::inset_heading(ui, |ui| {
            ui.add_enabled(
                !loading,
                egui::Button::new(language.text("Повторить", "Retry")),
            )
        })
        .clicked()
        {
            action = Some(Action::Retry);
        }
    } else if page.playlists.is_empty() && !loading {
        message(
            ui,
            language
                .text("Нет доступных плейлистов.", "No available playlists.")
                .into(),
        );
    }
    if tab == Tab::All {
        return action;
    }
    if page.next_offset.is_some() || loading {
        let (marker, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), Sense::hover());
        if loading {
            ui.put(marker, egui::Spinner::new().size(20.0));
        } else if page.playlists_error.is_none() && ui.is_rect_visible(marker) && action.is_none() {
            action = Some(Action::More);
        }
    }
    // The same space from the bottom edge as between page blocks.
    ui.add_space(22.0);
    action
}

/// A list message, aligned with the section headings above it.
fn message(ui: &mut egui::Ui, text: String) {
    theme::inset_heading(ui, |ui| ui.label(RichText::new(text).color(theme::muted())));
}

fn closed_message(closed: OwnerClosed, language: Language) -> String {
    match closed {
        OwnerClosed::Gone => language.text(
            "Страница удалена или заблокирована.",
            "This page was deleted or blocked.",
        ),
        OwnerClosed::Profile => language.text(
            "Профиль закрыт — его музыка недоступна.",
            "This profile is private, so its music is unavailable.",
        ),
        OwnerClosed::Music => language.text(
            "Пользователь закрыл доступ к своей музыке.",
            "This user has hidden their music.",
        ),
        OwnerClosed::Community => language.text(
            "Сообщество закрыто — его музыка доступна только участникам.",
            "This community is closed; its music is for members only.",
        ),
    }
    .into()
}

fn header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    creator: &PlaylistCreator,
    page: Option<&OwnerPage>,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 182.0), Sense::hover());
    let image = page.and_then(|page| page.image_url.as_deref());
    let color = ui
        .is_rect_visible(rect)
        .then(|| covers.header_color(ui.ctx(), image, 128.0))
        .flatten();
    detail_ui::background(ui.painter(), rect, color);
    let art_size = if width >= 420.0 { 128.0 } else { 80.0 };
    let art = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 20.0 + art_size * 0.5, rect.center().y),
        egui::Vec2::splat(art_size),
    );
    // The avatar rests on the card with a soft shadow beneath it, like a
    // release cover.
    ui.painter().add(
        egui::Shadow {
            offset: [0, 7],
            blur: 24,
            spread: 0,
            color: egui::Color32::from_black_alpha(130),
        }
        .as_shape(art, art_size * 0.5),
    );
    let mut avatar = ui.new_child(egui::UiBuilder::new().id_salt("owner-avatar").max_rect(art));
    avatar.set_clip_rect(ui.clip_rect().intersect(art));
    if image.is_some() {
        covers.show_rounded(&mut avatar, image, art_size, (art_size * 0.5) as u8);
    } else {
        ui.painter()
            .circle_filled(art.center(), art_size * 0.5, theme::surface());
        icons::paint(
            ui.painter(),
            art.shrink(art_size * 0.22),
            Icon::Account,
            theme::muted(),
        );
    }
    let group = creator.owner_id < 0;
    if let Some(url) = image.filter(|url| !url.is_empty()) {
        let title = if creator.name.trim().is_empty() {
            "avatar"
        } else {
            &creator.name
        };
        detail_ui::cover_viewer(ui, covers, art, url, title, language);
    }
    let kicker = if group {
        language.text("СООБЩЕСТВО VK", "VK COMMUNITY")
    } else {
        language.text("ПОЛЬЗОВАТЕЛЬ VK", "VK USER")
    };
    let name = if creator.name.trim().is_empty() {
        language.text("Владелец плейлиста", "Playlist owner")
    } else {
        &creator.name
    };
    let total = page.and_then(|page| counter(language, page));
    let small = egui::TextStyle::Small.resolve(ui.style());
    let title_font = FontId::new(if width >= 520.0 { 30.0 } else { 24.0 }, theme::semibold());
    // The title's letters sit midway between the kicker and the line below.
    let (above, below) = (9.0, 9.0);
    // The letters, not the line boxes, are centred on the avatar: from the
    // top of the kicker's capitals to the baseline of the last line.
    let lay = |text: &str, font: &FontId| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::WHITE)
    };
    let kicker_galley = lay(kicker, &small);
    let cap_top = kicker_galley
        .rows
        .iter()
        .flat_map(|row| {
            row.row
                .glyphs
                .iter()
                .map(move |glyph| row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y)
        })
        .fold(f32::INFINITY, f32::min);
    let cap_top = if cap_top.is_finite() { cap_top } else { 0.0 };
    let baseline = |galley: &std::sync::Arc<egui::Galley>| {
        galley
            .rows
            .first()
            .and_then(|row| row.row.glyphs.first().map(|glyph| row.pos.y + glyph.pos.y))
            .unwrap_or(galley.size().y)
    };
    let title_galley = lay(name, &title_font);
    // egui also puts its item spacing between each pair of lines.
    let gap = ui.spacing().item_spacing.y;
    let title_top = kicker_galley.size().y + gap + above;
    // The counter's line is always reserved, so the name stays in the
    // middle while the page loads and nothing jumps when the count arrives.
    let last_baseline = title_top
        + title_galley.size().y
        + gap
        + below
        + baseline(&lay(total.as_deref().unwrap_or("0"), &small));
    let column = cap_top + last_baseline;
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(art.right() + 20.0, art.center().y - column * 0.5),
        egui::pos2(rect.right() - 20.0, rect.bottom() - 20.0),
    );
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("owner-heading")
            .max_rect(text_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    text.set_clip_rect(ui.clip_rect().intersect(text_rect));
    text.label(RichText::new(kicker).small().color(theme::muted()));
    text.add_space(above);
    // A large first letter starts its ink further in: the title moves left by
    // the difference, in a child of its own, so it lines up with the kicker.
    let shift = (detail_ui::ink_left(&text, name, title_font.clone())
        - detail_ui::ink_left(&text, kicker, small))
    .clamp(0.0, 6.0);
    let mut title_rect = text.available_rect_before_wrap();
    title_rect.min.x -= shift;
    let mut title = text.new_child(
        egui::UiBuilder::new()
            .id_salt("owner-title")
            .max_rect(title_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    title
        .add(
            egui::Label::new(
                RichText::new(name)
                    .size(title_font.size)
                    .family(title_font.family),
            )
            .truncate()
            .selectable(false),
        )
        .on_hover_text(name);
    text.allocate_exact_size(egui::vec2(0.0, title.min_rect().height()), Sense::hover());
    if let Some(total) = total {
        text.add_space(below);
        text.label(RichText::new(total).small().color(theme::muted()));
    }
}

/// "88 треков · 30 плейлистов": what VK counts for the owner, leaving out
/// what it did not report or has none of.
fn counter(language: Language, page: &OwnerPage) -> Option<String> {
    let count = |value: Option<usize>, russian, english| {
        value
            .filter(|value| *value > 0)
            .map(|value| crate::vk::release_info::counted(value as u64, language, russian, english))
    };
    let parts: Vec<String> = [
        count(
            page.track_total,
            ["трек", "трека", "треков"],
            ["track", "tracks"],
        ),
        count(
            page.total,
            ["плейлист", "плейлиста", "плейлистов"],
            ["playlist", "playlists"],
        ),
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The baseline of a galley's first line, from its top.
fn baseline(galley: &egui::Galley) -> f32 {
    galley
        .rows
        .first()
        .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
        .unwrap_or(galley.size().y)
}

/// The title and the track count under a card's cover.
struct Captions {
    title: FontId,
    details: FontId,
    /// The height of the title's capitals.
    capitals: f32,
    /// From the title's baseline to that of the count.
    line: f32,
}

impl Captions {
    fn new(ui: &egui::Ui) -> Self {
        let title = FontId::new(14.0, theme::semibold());
        let details = FontId::proportional(12.0);
        let lay = |font: &FontId| {
            ui.painter()
                .layout_no_wrap("H".into(), font.clone(), egui::Color32::WHITE)
        };
        let letter = lay(&title);
        Self {
            capitals: letter
                .rows
                .first()
                .and_then(|row| row.row.glyphs.first())
                .map_or(0.0, |glyph| -glyph.uv_rect.offset.y),
            line: 22.0 + baseline(&lay(&details)) - baseline(&letter),
            title,
            details,
        }
    }

    /// In the middle of `area` by the letters: as far from the top of the
    /// title's capitals up as from the last baseline down.
    fn paint(&self, ui: &egui::Ui, area: egui::Rect, title: &str, details: Option<&str>) {
        let line = if details.is_some() { self.line } else { 0.0 };
        let first = area.center().y + (self.capitals - line) * 0.5;
        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
        let text = |label: &str, font: &FontId, color, y: f32| {
            let mut job =
                egui::text::LayoutJob::simple_singleline(label.to_owned(), font.clone(), color);
            job.wrap = egui::text::TextWrapping::truncate_at_width(area.width().max(1.0));
            let galley = painter.layout_job(job);
            let top = y - baseline(&galley);
            painter.galley(egui::pos2(area.left(), top), galley, color);
        };
        text(title, &self.title, ui.visuals().text_color(), first);
        if let Some(details) = details {
            text(details, &self.details, theme::muted(), first + line);
        }
    }
}

/// The playlist grid, at most `max_rows` rows; also says whether rows were cut.
fn grid(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    playlists: &[UserPlaylist],
    playback: Playback,
    max_rows: Option<usize>,
) -> (Option<Action>, bool) {
    if playlists.is_empty() {
        return (None, false);
    }
    let columns = ((ui.available_width() + 14.0) / 174.0)
        .floor()
        .clamp(1.0, 16.0) as usize;
    let shown = max_rows.map_or(playlists.len(), |rows| playlists.len().min(rows * columns));
    let cut = shown < playlists.len();
    let playlists = &playlists[..shown];
    let width = ((ui.available_width() - 14.0 * columns.saturating_sub(1) as f32) / columns as f32)
        .max(1.0);
    let art_size = (width - 24.0).clamp(1.0, 200.0);
    let height = art_size + 76.0;
    let rows = playlists.len().div_ceil(columns);
    let stride = height + 10.0;
    let (area, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), rows as f32 * stride - 10.0),
        Sense::hover(),
    );
    let start = (((ui.clip_rect().top() - area.top()) / stride)
        .floor()
        .max(0.0) as usize)
        .min(rows);
    let end = (((ui.clip_rect().bottom() - area.top()) / stride)
        .ceil()
        .max(0.0) as usize)
        .min(rows);
    let captions = Captions::new(ui);
    let mut selected = None;
    for row in start..end {
        for col in 0..columns {
            let Some(playlist) = playlists.get(row * columns + col) else {
                break;
            };
            let rect = egui::Rect::from_min_size(
                area.min + egui::vec2(col as f32 * (width + 14.0), row as f32 * stride),
                egui::vec2(width, height),
            );
            let response = ui.interact(
                rect,
                ui.id()
                    .with(("owner-playlist", playlist.album.owner_id, playlist.album.id)),
                Sense::click(),
            );
            ui.painter().rect_filled(
                rect,
                12,
                if response.hovered() || response.has_focus() {
                    theme::selected()
                } else {
                    theme::surface()
                },
            );
            let art = egui::Rect::from_min_size(
                rect.min + egui::vec2((width - art_size) * 0.5, 12.0),
                egui::Vec2::splat(art_size),
            );
            let mut image = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("owner-playlist-art", row, col))
                    .max_rect(art),
            );
            image.set_clip_rect(ui.clip_rect().intersect(art));
            covers.show(&mut image, playlist.album.cover_url.as_deref(), art_size);
            let key = (playlist.album.owner_id, playlist.album.id);
            let state = playback.state(key);
            // Like VK: only while the pointer is over the card, even when
            // this playlist is the one playing.
            let play = ui
                .rect_contains_pointer(rect)
                .then(|| {
                    cover_play::button(
                        ui,
                        cover_play::corner(art),
                        cover_play::radius(art),
                        ui.id().with(("owner-playlist-play", key)),
                        state,
                        language.text("Слушать", "Play"),
                    )
                })
                .is_some_and(|play| play.clicked());
            if play {
                selected = Some(Action::PlayPlaylist(playlist.album.clone()));
            }
            let below = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 12.0, art.bottom()),
                egui::pos2(rect.right() - 12.0, rect.bottom()),
            );
            captions.paint(
                ui,
                below,
                &playlist.album.title,
                search_ui::playlist_details(language, playlist).as_deref(),
            );
            response.widget_info(|| {
                egui::WidgetInfo::labeled(
                    egui::WidgetType::Button,
                    ui.is_enabled(),
                    &playlist.album.title,
                )
            });
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
                && !play
            {
                selected = Some(Action::OpenPlaylist(playlist.album.clone()));
            }
        }
    }
    (selected, cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page without its tracks, as the application puts it together.
    #[allow(clippy::too_many_arguments)]
    fn show(
        ui: &mut egui::Ui,
        covers: &mut CoverCache,
        language: Language,
        reference: &PlaylistCreator,
        page: Option<&OwnerPage>,
        loading: bool,
        playback: Playback,
        tab: &mut Tab,
    ) -> Option<Action> {
        top(ui, covers, language, reference, page, tab)
            .then(|| playlists(ui, covers, language, page, loading, playback, *tab))
            .flatten()
    }

    fn page(count: usize) -> OwnerPage {
        OwnerPage {
            creator: PlaylistCreator {
                owner_id: -71,
                name: "Test community".into(),
            },
            image_url: None,
            description: None,
            closed: None,
            tracks: Vec::new(),
            track_total: Some(88),
            tracks_error: None,
            playlists: (0..count)
                .map(|index| UserPlaylist {
                    release: Default::default(),
                    kind: crate::vk::api::CollectionKind::Playlist,
                    byline: String::new(),
                    original: None,
                    album: AlbumRef {
                        owner_id: -71,
                        id: index as i64 + 1,
                        title: format!("Collection {index}"),
                        access_key: Some("synthetic-key".into()),
                        cover_url: None,
                    },
                    subtitle: String::new(),
                    track_count: Some(12),
                    can_add_tracks: false,
                })
                .collect(),
            total: Some(count),
            offset: 0,
            next_offset: None,
            playlists_error: None,
            retry_offset: None,
        }
    }

    fn pointer(point: egui::Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(point),
            egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn a_loading_owner_header_keeps_the_name_in_the_middle_of_the_avatar() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let creator = page(0).creator;
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| header(ui, &mut covers, Language::English, &creator, None),
            );
            output.textures_delta.clear();
            let line = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            let row = &text.galley.rows[0];
                            let glyph = &row.row.glyphs[0];
                            let base = text.pos.y + row.pos.y + glyph.pos.y;
                            Some((base + glyph.uv_rect.offset.y, base))
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            // The counter's line stays reserved: the name keeps the place it
            // has once the page loads, its letters about the avatar's middle.
            let (top, baseline) = line("Test community");
            let middle = (top + baseline) * 0.5;
            assert!((middle - 91.0).abs() < 2.0, "{top} {baseline} {middle}");
        }
    }

    #[test]
    fn owner_header_centres_its_text_on_the_avatar_and_lines_up_the_name() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let page = page(3);
        for _ in 0..2 {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    header(
                        ui,
                        &mut covers,
                        Language::English,
                        &page.creator,
                        Some(&page),
                    );
                },
            );
            output.textures_delta.clear();
            let text = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            Some((text.pos, text.galley.clone()))
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            let ink = |label: &str| {
                let (pos, galley) = text(label);
                let glyph = &galley.rows[0].row.glyphs[0];
                pos.x + glyph.pos.x + glyph.uv_rect.offset.x
            };
            assert!((ink("Test community") - ink("VK COMMUNITY")).abs() < 0.75);
            let (kicker, kicker_galley) = text("VK COMMUNITY");
            let (total, total_galley) = text("88 tracks · 3 playlists");
            assert_eq!(total.x, kicker.x);
            // From the top of the kicker's capitals to the last baseline, the
            // letters are centred on the 182-point header.
            let row = &kicker_galley.rows[0];
            let glyph = &row.row.glyphs[0];
            let cap_top = kicker.y + row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y;
            let row = &total_galley.rows[0];
            let baseline = total.y + row.pos.y + row.row.glyphs[0].pos.y;
            let middle = (cap_top + baseline) * 0.5;
            assert!((middle - 91.0).abs() < 1.0, "{middle}");
            // Capital tops and baselines of each line.
            let span = |label: &str| {
                let (pos, galley) = text(label);
                let row = &galley.rows[0];
                let base = pos.y + row.pos.y + row.row.glyphs[0].pos.y;
                let top = row
                    .row
                    .glyphs
                    .iter()
                    .filter(|glyph| glyph.chr.is_uppercase() || glyph.chr.is_ascii_digit())
                    .map(|glyph| pos.y + row.pos.y + glyph.pos.y + glyph.uv_rect.offset.y)
                    .fold(f32::INFINITY, f32::min);
                (top, base)
            };
            let (_, kicker_base) = span("VK COMMUNITY");
            let (name_top, name_base) = span("Test community");
            let (total_top, _) = span("88 tracks · 3 playlists");
            let (above, below) = (name_top - kicker_base, total_top - name_base);
            assert!((above - below).abs() < 1.0, "{above} {below}");
        }
    }

    #[test]
    fn owner_cards_open_exact_playlists_and_large_profiles_only_draw_visible_rows() {
        for width in [320.0, 600.0, 1000.0] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut covers = CoverCache::new();
            let page = page(2000);
            let mut tick = 0;
            let mut render = |events| {
                tick += 1;
                let mut action = None;
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 650.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        action = show(
                            ui,
                            &mut covers,
                            Language::English,
                            &page.creator,
                            Some(&page),
                            false,
                            Playback::default(),
                            &mut Tab::Playlists,
                        )
                    },
                );
                output.textures_delta.clear();
                (output, action)
            };
            render(Vec::new());
            let (output, _) = render(Vec::new());
            let titles: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text().starts_with("Collection ") => {
                        Some(text)
                    }
                    _ => None,
                })
                .collect();
            assert!(!titles.is_empty() && titles.len() < 20);
            let point = titles
                .iter()
                .find(|text| text.galley.text() == "Collection 0")
                .unwrap()
                .visual_bounding_rect()
                .center();
            render(pointer(point, true));
            let (output, action) = render(pointer(point, false));
            assert!(output.platform_output.commands.is_empty());
            assert!(
                matches!(action, Some(Action::OpenPlaylist(album)) if album == page.playlists[0].album)
            );
        }
    }

    #[test]
    fn all_tab_shows_two_playlist_rows_and_never_pages() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut page = page(40);
        page.next_offset = Some(100);
        let mut tab = Tab::default();
        assert_eq!(tab, Tab::All);
        let mut action = None;
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 3000.0),
                )),
                ..Default::default()
            },
            |ui| {
                action = show(
                    ui,
                    &mut covers,
                    Language::English,
                    &page.creator,
                    Some(&page),
                    false,
                    Playback::default(),
                    &mut tab,
                )
            },
        );
        output.textures_delta.clear();
        let cards = output
            .shapes
            .iter()
            .filter(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text)
                    if text.galley.text().starts_with("Collection "))
            })
            .count();
        // Three columns fit 600 px: two rows are six cards.
        assert_eq!(cards, 6);
        assert!(action.is_none(), "All does not load more playlists");
    }

    /// Every text drawn by the page, with its place.
    fn texts(page: &OwnerPage, tab: Tab) -> Vec<(String, egui::Rect)> {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 1000.0),
                )),
                ..Default::default()
            },
            |ui| {
                let mut tab = tab;
                show(
                    ui,
                    &mut covers,
                    Language::English,
                    &page.creator,
                    Some(page),
                    false,
                    Playback::default(),
                    &mut tab,
                );
            },
        );
        output.textures_delta.clear();
        fn collect(shape: &egui::Shape, texts: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => {
                    texts.push((text.galley.text().to_owned(), text.visual_bounding_rect()));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, texts)),
                _ => {}
            }
        }
        let mut texts = Vec::new();
        output
            .shapes
            .iter()
            .for_each(|shape| collect(&shape.shape, &mut texts));
        texts
    }

    #[test]
    fn card_captions_are_centred_under_the_cover_and_only_count_tracks() {
        for count in [Some(12), None] {
            let mut page = page(1);
            page.playlists[0].album.title = "HE".into();
            page.playlists[0].track_count = count;
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut covers = CoverCache::new();
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 400.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    grid(
                        ui,
                        &mut covers,
                        Language::English,
                        &page.playlists,
                        Playback::default(),
                        None,
                    );
                },
            );
            output.textures_delta.clear();
            let card = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.fill == theme::surface() => Some(rect.rect),
                    _ => None,
                })
                .expect("the card");
            // Capital tops and baselines of the lines under the cover.
            let lines: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.pos.y > card.bottom() - 64.0 => {
                        let row = &text.galley.rows[0];
                        let glyph = &row.row.glyphs[0];
                        let base = text.pos.y + row.pos.y + glyph.pos.y;
                        let label = text.galley.text().to_owned();
                        Some((label, base + glyph.uv_rect.offset.y, base))
                    }
                    _ => None,
                })
                .collect();
            let labels: Vec<_> = lines.iter().map(|(label, ..)| label.as_str()).collect();
            assert_eq!(
                labels,
                if count.is_some() {
                    vec!["HE", "12 tracks"]
                } else {
                    vec!["HE"]
                }
            );
            let above = lines[0].1 - (card.bottom() - 64.0);
            let below = card.bottom() - lines.last().unwrap().2;
            assert!((above - below).abs() <= 1.0, "{above} above, {below} below");
        }
    }

    #[test]
    fn show_all_lines_up_with_the_playlists_heading() {
        let texts = texts(&page(40), Tab::All);
        let left = |label: &str| {
            let (_, rect) = texts
                .iter()
                .rfind(|(text, _)| text == label)
                .unwrap_or_else(|| panic!("{label} is drawn"));
            rect.left()
        };
        let (heading, link) = (left("Playlists"), left("Show all"));
        assert!((heading - link).abs() < 1.5, "{heading} {link}");
    }

    #[test]
    fn the_loading_spinner_lines_up_with_the_playlists_heading() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let creator = page(0).creator;
        let mut tab = Tab::All;
        let mut output = egui::FullOutput::default();
        for tick in 0..2 {
            output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    ..Default::default()
                },
                |ui| {
                    show(
                        ui,
                        &mut covers,
                        Language::English,
                        &creator,
                        None,
                        true,
                        Playback::default(),
                        &mut tab,
                    );
                },
            );
            output.textures_delta.clear();
        }
        let heading = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Playlists" => {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the Playlists heading");
        // The spinner's arc moves each frame: its circle, found from three
        // of its points, is what stays put.
        let (centre, radius) = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Path(path)
                    if path.points.len() > 8 && path.points[0].y > heading.bottom() =>
                {
                    let (a, b, c) = (
                        path.points[0],
                        path.points[path.points.len() / 2],
                        path.points[path.points.len() - 1],
                    );
                    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));
                    let square = |p: egui::Pos2| p.x * p.x + p.y * p.y;
                    let centre = egui::pos2(
                        (square(a) * (b.y - c.y)
                            + square(b) * (c.y - a.y)
                            + square(c) * (a.y - b.y))
                            / d,
                        (square(a) * (c.x - b.x)
                            + square(b) * (a.x - c.x)
                            + square(c) * (b.x - a.x))
                            / d,
                    );
                    Some((centre, (a - centre).length()))
                }
                _ => None,
            })
            .expect("the spinner under the heading");
        // Its circle starts where the heading's letters do, not at the page
        // edge.
        let left = centre.x - radius;
        assert!(
            (left - heading.left()).abs() < 2.5,
            "spinner from {left}, heading from {}",
            heading.left()
        );
    }

    #[test]
    fn empty_or_refused_playlists_say_so_on_every_tab_in_line_with_the_heading() {
        let mut empty = page(0);
        empty.total = Some(0);
        let mut refused = page(0);
        refused.playlists_error = Some(ApiError::Rejected);
        for (page, text) in [
            (&empty, "No available playlists."),
            (&refused, "VK did not grant access to these playlists."),
        ] {
            for tab in [Tab::All, Tab::Playlists] {
                let texts = texts(page, tab);
                let find = |caption: &str| {
                    texts
                        .iter()
                        .rfind(|(text, _)| text == caption)
                        .map(|(_, rect)| *rect)
                        .unwrap_or_else(|| panic!("{tab:?}: missing {caption}"))
                };
                // Only "All" names its parts; the tab itself says the rest.
                let names = texts.iter().filter(|(text, _)| text == "Playlists").count();
                assert_eq!(names, if tab == Tab::All { 2 } else { 1 });
                let above = find("Playlists");
                let message = find(text);
                assert!((message.left() - 9.0).abs() < 1.5, "{tab:?} {message:?}");
                if tab == Tab::All {
                    assert!((message.left() - above.left()).abs() < 1.5);
                }
                // 10 px plus the line spacing, no extra 12 px; a tab's text also
                // has the tab's own padding under it.
                let most = if tab == Tab::All { 26.0 } else { 32.0 };
                assert!(
                    message.top() - above.bottom() < most,
                    "{tab:?}: no extra gap {message:?} {above:?}"
                );
                if page.playlists_error.is_some() {
                    assert!((find("Retry").left() - message.left()).abs() < 16.0);
                }
            }
        }
    }

    #[test]
    fn closed_pages_say_why_under_the_tabs_on_every_tab() {
        let mut closed = page(0);
        for (reason, text) in [
            (OwnerClosed::Music, "This user has hidden their music."),
            (
                OwnerClosed::Profile,
                "This profile is private, so its music is unavailable.",
            ),
            (
                OwnerClosed::Community,
                "This community is closed; its music is for members only.",
            ),
            (OwnerClosed::Gone, "This page was deleted or blocked."),
        ] {
            closed.closed = Some(reason);
            for tab in [Tab::All, Tab::Tracks, Tab::Playlists] {
                let texts = texts(&closed, tab);
                assert!(
                    texts.iter().any(|(shown, _)| shown == text),
                    "{tab:?} {reason:?}"
                );
                assert!(
                    !texts
                        .iter()
                        .any(|(shown, _)| shown.starts_with("VK did not grant"))
                );
            }
        }
    }

    #[test]
    fn pagination_stops_on_failure_and_private_profiles_never_offer_more() {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut covers = CoverCache::new();
        let mut page = page(1);
        page.next_offset = Some(100);
        for (error, private, expected) in [
            (None, false, true),
            (Some(ApiError::Network), false, false),
            (None, true, false),
        ] {
            page.playlists_error = error;
            page.closed = private.then_some(OwnerClosed::Music);
            let mut more = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 1000.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    more = matches!(
                        show(
                            ui,
                            &mut covers,
                            Language::Russian,
                            &page.creator,
                            Some(&page),
                            false,
                            Playback::default(),
                            &mut Tab::Playlists,
                        ),
                        Some(Action::More)
                    )
                },
            );
            output.textures_delta.clear();
            assert_eq!(more, expected);
        }
    }
}
