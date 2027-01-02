//! Artist and album presentation. Networking, history and playback stay with the
//! application; these widgets only return the action the user chose.
use crate::ui::dialog::Fading;
use eframe::egui::{self, Align, Color32, FontId, Layout, RichText, Sense, Stroke};

use crate::ui::spinner;
use crate::{
    covers::cover_art::CoverCache,
    i18n::Language,
    model::{AlbumRef, ArtistRef},
    ui::cover_play::{self, Playback},
    ui::flow,
    ui::icons::{self, Icon},
    ui::reveal::Opening,
    ui::theme,
    ui::track_menu,
    vk::artist_releases::{Kind as ReleaseKind, Release},
};

pub struct ArtistView<'a> {
    pub language: Language,
    pub name: &'a str,
    pub image_url: Option<&'a str>,
    pub track_count: usize,
    pub loading: bool,
    pub playing: bool,
    pub follow: Option<FollowView>,
    /// The artist's mix can start: a VK artist ID and a connected account.
    pub mix: bool,
    pub more: MoreView,
}

pub struct AlbumView<'a> {
    /// The release's owner and ID, when it is one: its cover flies between
    /// its card and this header (`page_flight`).
    pub cover_key: Option<(i64, i64)>,
    pub language: Language,
    pub title: &'a str,
    pub artists: &'a [ArtistRef],
    pub creator: Option<&'a crate::vk::api::PlaylistCreator>,
    pub image_url: Option<&'a str>,
    pub subtitle: &'a str,
    pub track_count: usize,
    pub loading: bool,
    pub playing: bool,
    pub can_edit_playlist: bool,
    pub follow: Option<FollowView>,
    /// The album's or playlist's mix can start: a connected account.
    pub mix: bool,
    pub more: MoreView,
}

/// What the header's menu can do with the page's whole list.
#[derive(Clone, Copy, Default)]
pub struct MoreView {
    pub play_next: bool,
    pub download: bool,
    /// The list is being downloaded: the menu offers to stop.
    pub downloading: bool,
    /// Whether the page's artist is blocked here; none on other pages.
    pub blocked: Option<bool>,
}

/// Whose mix the header's menu starts.
#[derive(Clone, Copy)]
enum MixKind {
    Artist,
    /// Has none: their header is an artist's otherwise.
    Curator,
    Album,
    Playlist,
}

#[derive(Clone, Copy)]
pub struct FollowView {
    /// In the library, or on its way there: shown before VK answers.
    pub saved: bool,
    /// VK is being asked about this or another one: nothing can be pressed.
    pub busy: bool,
    /// It is this one VK is asked about: its heart is not greyed out.
    pub pending: bool,
    pub motion: icons::HeartMotion,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Play,
    Shuffle,
    OpenAlbum(AlbumRef),
    /// Start a release from its card without opening it.
    PlayAlbum(AlbumRef),
    OpenArtist(ArtistRef),
    OpenCreator(crate::vk::api::PlaylistCreator),
    EditPlaylist,
    ToggleLibraryLike,
    CopyLink,
    /// The name in the header: a title, or an artist's name.
    CopyName(String),
    /// The open artist's mix.
    ArtistMix,
    /// Blocks the open artist on this computer, or unblocks a blocked one.
    ToggleBlock,
    /// The open album's or playlist's mix.
    CollectionMix,
    /// Add tracks to the account's own playlist.
    AddTracks,
    /// Play the page's tracks after the current one.
    PlayNext,
    /// Download the page's tracks, or stop doing so.
    Download,
    StopDownload,
    ReloadReleases,
    /// "Open list" by "Latest releases": the artist's whole discography.
    OpenDiscography,
    /// The folder item of the local files' menu.
    OpenLocalFolder,
}

/// The names remain separate click targets even when VK supplies one combined
/// display string. Legacy metadata is resolved by its full name by the caller;
/// commas and ampersands inside an artist name are never guessed separators.
pub fn artist_links(ui: &mut egui::Ui, artists: &[ArtistRef], fallback: &str) -> Option<ArtistRef> {
    artist_links_with_font(
        ui,
        artists,
        fallback,
        egui::TextStyle::Small.resolve(ui.style()),
    )
}

/// Uses the same canonical links at a caller-selected caption size.
pub fn artist_links_with_font(
    ui: &mut egui::Ui,
    artists: &[ArtistRef],
    fallback: &str,
    font: FontId,
) -> Option<ArtistRef> {
    artist_links_clicks(ui, artists, fallback, font).0
}

/// The same links, telling apart the artist clicked and the one right-clicked
/// (whose own menu a track row opens instead of the track's).
pub fn artist_links_clicks(
    ui: &mut egui::Ui,
    artists: &[ArtistRef],
    fallback: &str,
    font: FontId,
) -> (Option<ArtistRef>, Option<ArtistRef>) {
    let fallback_artist;
    let artists = if artists.is_empty() && !fallback.trim().is_empty() {
        fallback_artist = [ArtistRef {
            id: String::new(),
            name: fallback.to_owned(),
        }];
        &fallback_artist[..]
    } else {
        artists
    };
    let height = ui.fonts_mut(|fonts| fonts.row_height(&font)).max(16.0);
    let (line, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width().max(0.0), height),
        Sense::hover(),
    );
    let mut left = line.left();
    let mut action = None;
    let mut secondary = None;
    for (index, artist) in artists.iter().enumerate() {
        if left >= line.right() - 1.0 {
            break;
        }
        if index != 0 {
            let separator = ui
                .painter()
                .layout_no_wrap(", ".into(), font.clone(), theme::muted());
            if left + separator.size().x >= line.right() {
                break;
            }
            ui.painter().galley(
                egui::pos2(left, line.center().y - separator.size().y * 0.5),
                separator.clone(),
                theme::muted(),
            );
            left += separator.size().x;
        }
        let mut job = egui::text::LayoutJob::simple_singleline(
            artist.name.clone(),
            font.clone(),
            theme::muted(),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(line.right() - left);
        let galley = ui.painter().layout_job(job);
        let rect = egui::Rect::from_min_size(
            egui::pos2(left, line.top()),
            egui::vec2(galley.size().x.min(line.right() - left), line.height()),
        );
        let response = ui.interact(
            rect,
            ui.id()
                .with(("artist-link", index, &artist.id, &artist.name)),
            Sense::click(),
        );
        if response.clicked() {
            response.request_focus();
            action = Some(artist.clone());
        }
        if response.secondary_clicked() {
            secondary = Some(artist.clone());
        }
        let color = if response.hovered() || response.has_focus() {
            ui.visuals().text_color()
        } else {
            theme::muted()
        };
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(line))
            .galley_with_override_text_color(
                egui::pos2(left, line.center().y - galley.size().y * 0.5),
                galley.clone(),
                color,
            );
        if response.hovered() || response.has_focus() {
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left(), rect.bottom() - 1.0),
                    egui::pos2(rect.right(), rect.bottom() - 1.0),
                ],
                Stroke::new(0.7, color),
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), &artist.name)
        });
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
        left += galley.size().x;
        if galley.elided {
            break;
        }
    }
    (action, secondary)
}

pub fn artist_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: ArtistView<'_>,
) -> Option<Action> {
    person_header(ui, covers, view, MixKind::Artist)
}

/// A curator of VK Music: an artist's header without a mix of theirs.
pub fn curator_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: ArtistView<'_>,
) -> Option<Action> {
    person_header(ui, covers, view, MixKind::Curator)
}

fn person_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: ArtistView<'_>,
    kind: MixKind,
) -> Option<Action> {
    let (kicker_text, line) = match kind {
        MixKind::Curator => (
            view.language.text("КУРАТОР", "CURATOR"),
            view.language
                .text("Треки и плейлисты", "Tracks and playlists"),
        ),
        _ => (
            view.language.text("ИСПОЛНИТЕЛЬ", "ARTIST"),
            view.language
                .text("Популярные треки и релизы", "Popular tracks and releases"),
        ),
    };
    let width = ui.available_width();
    // As tall as a wide album page's header.
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 226.0), Sense::hover());
    let portrait_size = 214.0_f32.min((width * 0.43).max(0.0));
    let color = if ui.is_rect_visible(rect) {
        covers.header_color(ui.ctx(), view.image_url, portrait_size)
    } else {
        None
    };
    background(ui.painter(), rect.shrink(1.0), color);
    let inner = rect.shrink(22.0);
    // As an album page's header: the picture 20 points in and in the middle
    // of the card's height, the text 24 points past it (so it never moves
    // while the picture loads) and with the buttons spanning its top to its
    // bottom; but round, as on community and user pages. Behind
    // them, the same picture blurred and dimmed fills the header (a pixel
    // inside it, so its antialiased rim never shows as a light outline). A
    // click on the picture opens it large.
    let art_size_at = |width: f32| if width >= 420.0 { 180.0 } else { 104.0 };
    let art_size = flow::by_width(ui.ctx(), ui.id().with("art"), width, art_size_at);
    let text_left = match view.image_url {
        Some(url) => {
            covers.paint_blurred(ui, url, rect.shrink(1.0), 15);
            let art = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 20.0 + art_size * 0.5, rect.center().y),
                egui::Vec2::splat(art_size),
            );
            ui.painter().add(
                egui::Shadow {
                    offset: [0, 7],
                    blur: 24,
                    spread: 0,
                    color: Color32::from_black_alpha(130),
                }
                .as_shape(art, art_size * 0.5),
            );
            let mut avatar = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("artist-avatar")
                    .max_rect(art),
            );
            avatar.set_clip_rect(ui.clip_rect().intersect(art));
            covers.show_avatar(&mut avatar, Some(url), art_size);
            let title = if view.name.trim().is_empty() {
                "artist"
            } else {
                view.name
            };
            cover_viewer(ui, covers, art, url, title, view.language);
            art.right() + 24.0
        }
        None => inner.left(),
    };
    // The name, the line below it and the buttons stay within the avatar's
    // height (at least the room they need), the kicker 2 points under its top.
    let column = art_size.max(112.0);
    let inner = egui::Rect::from_min_max(
        egui::pos2(text_left, rect.center().y - column * 0.5 + 2.0),
        egui::pos2(inner.right(), rect.center().y + column * 0.5),
    );
    let mut text = child(
        ui,
        "artist-heading",
        egui::Rect::from_min_max(inner.min, egui::pos2(inner.right(), inner.bottom() - 38.0)),
    );
    kicker(&mut text, kicker_text);
    // The kicker, the name, the line below and the buttons stand with the
    // same clear space between their letters (29 points wide).
    text.add_space(7.0);
    // A large letter starts its ink further from the edge than small ones:
    // the name moves left by the difference, in a child of its own, so its
    // first letter lines up with the kicker's and the line below's.
    // In whole points: each size draws its letters anew.
    let name_size = flow::by_width(ui.ctx(), ui.id().with("name"), width, |width| {
        if width < 500.0 { 32.0 } else { 42.0 }
    });
    let name_font = FontId::new(name_size.round(), theme::semibold());
    let shift = (ink_left(&text, view.name, name_font.clone())
        - ink_left(
            &text,
            kicker_text,
            egui::TextStyle::Small.resolve(text.style()),
        ))
    .clamp(0.0, 6.0);
    let mut name_rect = text.available_rect_before_wrap();
    name_rect.min.x -= shift;
    let mut name = text.new_child(
        egui::UiBuilder::new()
            .id_salt("artist-name")
            .max_rect(name_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    name.add(
        egui::Label::new(
            RichText::new(view.name)
                .size(name_font.size)
                .family(name_font.family),
        )
        .truncate()
        .selectable(false),
    );
    text.allocate_exact_size(egui::vec2(0.0, name.min_rect().height()), Sense::hover());
    text.add_space(8.0);
    text.add(
        egui::Label::new(RichText::new(line).color(theme::muted()))
            .truncate()
            .selectable(false),
    );
    let mut buttons = child(
        ui,
        "artist-controls",
        egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 38.0), inner.max),
    );
    controls(
        &mut buttons,
        (width, &|width| {
            let text_left = if view.image_url.is_some() {
                44.0 + art_size_at(width)
            } else {
                22.0
            };
            width - 22.0 - text_left
        }),
        view.language,
        view.name,
        view.track_count,
        view.loading,
        view.playing,
        view.follow,
        Some((kind, view.mix)),
        false,
        false,
        view.more,
    )
}

#[cfg(test)]
pub fn album_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
) -> Option<Action> {
    album_header_of(ui, covers, view, crate::vk::artist_releases::Kind::Album)
}

/// An album page's header, its kicker naming what VK marks the release:
/// single, EP, or album (also for a release VK does not mark).
pub fn album_header_of(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
    kind: crate::vk::artist_releases::Kind,
) -> Option<Action> {
    let kind = match kind {
        crate::vk::artist_releases::Kind::Unknown => crate::vk::artist_releases::Kind::Album,
        kind => kind,
    };
    let label = kind.label(view.language).to_uppercase();
    collection_header(ui, covers, view, &label, false, false, false)
}

/// An artist's release in their discography: the album page's header, its
/// kicker naming the release's kind (album, single, EP).
pub fn release_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
    kind: &str,
) -> Option<Action> {
    collection_header(ui, covers, view, kind, false, true, false)
}

/// Whether an album's or a playlist's header has its text beside the cover:
/// 1 when it does, 0 when the text is under it, in between while a page that
/// got wider or narrower moves from the one to the other. `compact` is a
/// release in an artist's discography, with a smaller cover and title.
fn collection_header_wide(ctx: &egui::Context, width: f32, compact: bool) -> f32 {
    // The whole page of them turns together.
    let id = egui::Id::new(("collection-header", compact));
    flow::by_width(ctx, id, width, |width| f32::from(u8::from(width >= 520.0)))
}

/// How tall that header is with its cover above the text.
const HEADER_ABOVE: f32 = 320.0;

/// And with the cover beside it.
fn header_beside(compact: bool) -> f32 {
    if compact { 200.0 } else { 226.0 }
}

/// How tall it is at this width.
pub fn collection_header_height(ctx: &egui::Context, width: f32, compact: bool) -> f32 {
    let wide = collection_header_wide(ctx, width, compact);
    egui::lerp(HEADER_ABOVE..=header_beside(compact), wide)
}

/// How large that header's cover is.
pub fn collection_cover_size(width: f32, compact: bool) -> f32 {
    match (width >= 520.0, compact) {
        (true, true) => 160.0,
        (true, false) => 180.0,
        (false, _) => 108.0_f32.min((width - 40.0).max(0.0)),
    }
}

pub fn playlist_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
) -> Option<Action> {
    let label = view.language.text("ПЛЕЙЛИСТ", "PLAYLIST");
    collection_header(ui, covers, view, label, true, false, false)
}

/// The local files' header: a playlist's, with a folder for its cover and
/// the folder item in place of the mix and the link.
pub fn local_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
) -> Option<Action> {
    let label = view.language.text("ПЛЕЙЛИСТ", "PLAYLIST");
    collection_header(ui, covers, view, label, true, false, true)
}

/// VK descriptions stay plain text, with their paragraph breaks intact. The
/// caller places this below the playlist header and before its track list.
pub fn playlist_description(ui: &mut egui::Ui, description: &str) {
    if description.trim().is_empty() {
        return;
    }
    ui.add_space(12.0);
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x = (rect.left() + 8.0).min(rect.right());
    rect.max.x = (rect.right() - 8.0).max(rect.left());
    // A page that got narrower may need another line for it: what stands
    // below makes room for it gradually.
    let id = ui.id().with("description");
    rect.set_height(flow::by_width(ui.ctx(), id, rect.width(), |width| {
        ui.fonts_mut(|fonts| {
            let font = FontId::proportional(14.0);
            fonts
                .layout(description.to_owned(), font, theme::muted(), width)
                .size()
                .y
        })
    }));
    let mut text = child(ui, "playlist-description", rect);
    text.add(
        egui::Label::new(RichText::new(description).size(14.0).color(theme::muted()))
            .wrap()
            .selectable(false),
    );
    ui.allocate_rect(rect, Sense::hover());
}

fn playlist_creator(
    ui: &mut egui::Ui,
    language: Language,
    creator: &crate::vk::api::PlaylistCreator,
) -> Option<Action> {
    if creator.owner_id == 0 || creator.name.trim().is_empty() {
        return None;
    }
    let width = ui.available_width().max(0.0);
    let chevron =
        ui.painter()
            .layout_no_wrap("›".into(), FontId::proportional(18.0), theme::muted());
    let gap = 5.0;
    let name_width = (width - chevron.size().x - gap).max(0.0);
    let mut job = egui::text::LayoutJob::simple_singleline(
        creator.name.clone(),
        FontId::proportional(14.0),
        theme::muted(),
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width(name_width);
    let name = ui.painter().layout_job(job);
    let size = egui::vec2((name.size().x + gap + chevron.size().x).min(width), 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let color = if response.hovered() || response.has_focus() {
        ui.visuals().text_color()
    } else {
        theme::muted()
    };
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    painter.galley_with_override_text_color(
        egui::pos2(rect.left(), rect.center().y - name.size().y * 0.5),
        name,
        color,
    );
    painter.galley_with_override_text_color(
        egui::pos2(
            rect.right() - chevron.size().x,
            rect.center().y - chevron.size().y * 0.5,
        ),
        chevron,
        color,
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &creator.name)
    });
    let clicked = response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(language.text("Открыть страницу владельца", "Open owner page"))
        .clicked();
    clicked.then_some(Action::OpenCreator(creator.clone()))
}

fn collection_header(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: AlbumView<'_>,
    kind: &str,
    playlist: bool,
    compact: bool,
    local: bool,
) -> Option<Action> {
    let width = ui.available_width();
    let wide = collection_header_wide(ui.ctx(), width, compact);
    // Something between its values under and beside the cover.
    let of = |narrow: f32, beside: f32| egui::lerp(narrow..=beside, wide);
    let height = collection_header_height(ui.ctx(), width, compact);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    let inner = rect.shrink(20.0);
    // Under the kicker and the title, the cover stands at the top. Beside them,
    // it sits in the middle of the card's height, and the text and buttons
    // span exactly its top to its bottom.
    let art_at = |top: f32, size: f32| {
        egui::Rect::from_min_size(egui::pos2(inner.left(), top), egui::Vec2::splat(size))
    };
    let art_above = art_at(
        inner.top(),
        collection_cover_size(width.min(519.0), compact),
    );
    let art_beside = {
        let size = collection_cover_size(520.0, compact);
        art_at(rect.top() + (header_beside(compact) - size) * 0.5, size)
    };
    let art = art_above.lerp_towards(&art_beside, wide);
    let art_size = art.width();
    let color = if ui.is_rect_visible(rect) {
        covers.header_color(ui.ctx(), view.image_url, art_size)
    } else {
        None
    };
    background(ui.painter(), rect, color);
    let bottom = rect.top() + of(HEADER_ABOVE - 20.0, art_beside.bottom() - rect.top());
    // Opened from a card, its cover is still flying here. Releases in an
    // artist's discography are not a page of their own.
    let arriving = !compact
        && view.cover_key.is_some_and(|key| {
            crate::ui::page_flight::arrive(
                ui.ctx(),
                crate::ui::page_flight::Place::Header,
                ui.id(),
                key,
                view.image_url,
                art,
            )
        });
    if local && view.image_url.is_none() {
        // Tracks from this computer: a playlist without a cover's colours,
        // with a folder where it shows headphones.
        ui.painter().add(
            egui::Shadow {
                offset: [0, 7],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(130),
            }
            .as_shape(art, 6),
        );
        ui.painter().rect_filled(art, 6.0, theme::selected());
        icons::paint(
            ui.painter(),
            art.shrink(art.width() * 0.27),
            Icon::Folder,
            theme::muted(),
        );
    } else if !arriving {
        // The cover rests on the card with a soft shadow beneath it.
        ui.painter().add(
            egui::Shadow {
                offset: [0, 7],
                blur: 24,
                spread: 0,
                color: Color32::from_black_alpha(130),
            }
            .as_shape(art, 6),
        );
        artwork(ui, covers, art, view.image_url, "album-cover");
    }
    // The local files' own cover opens, copies and saves like any other:
    // read from its file, never sent anywhere.
    if let Some(url) = view.image_url.filter(|url| !url.is_empty()) {
        cover_viewer(ui, covers, art, url, view.title, view.language);
    }
    let text_origin = egui::pos2(
        of(inner.left(), art_beside.right() + 24.0),
        of(art_above.bottom() + 14.0, art_beside.top() + 2.0),
    );
    let mut text = child(
        ui,
        "album-heading",
        egui::Rect::from_min_max(
            text_origin,
            egui::pos2(
                inner.right()
                    - if playlist && view.can_edit_playlist {
                        of(0.0, 38.0)
                    } else {
                        0.0
                    },
                bottom - 45.0,
            ),
        ),
    );
    kicker(&mut text, kind);
    // Wide, the title's letters sit midway between the kicker and the
    // artist line (29 px above and 23 below before).
    text.add_space(of(2.0, if compact { 4.0 } else { 9.0 }));
    // A large letter starts its ink further from the edge than small ones:
    // the title moves left by the difference, so its first letter lines up
    // with the kicker's and the artist's.
    let title_font = FontId::new(
        // In whole points: each size draws its letters anew.
        of(24.0, if compact { 26.0 } else { 30.0 }).round(),
        theme::semibold(),
    );
    let shift = (ink_left(&text, view.title, title_font.clone())
        - ink_left(&text, kind, egui::TextStyle::Small.resolve(text.style())))
    .clamp(0.0, 6.0);
    // A child of its own, so the shift never widens the column for the
    // artist and subtitle below; the column only reserves its height.
    let mut title_rect = text.available_rect_before_wrap();
    title_rect.min.x -= shift;
    let mut title = text.new_child(
        egui::UiBuilder::new()
            .id_salt("album-title")
            .max_rect(title_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    title.add(
        egui::Label::new(
            RichText::new(view.title)
                .size(title_font.size)
                .family(title_font.family),
        )
        .truncate()
        .selectable(false),
    );
    text.allocate_exact_size(egui::vec2(0.0, title.min_rect().height()), Sense::hover());
    text.add_space(of(3.0, if compact { 4.0 } else { 6.0 }));
    let mut action = if playlist {
        view.creator
            .and_then(|creator| playlist_creator(&mut text, view.language, creator))
    } else {
        artist_links(&mut text, view.artists, "").map(Action::OpenArtist)
    };
    if !view.subtitle.is_empty() {
        text.add(
            egui::Label::new(RichText::new(view.subtitle).small().color(theme::muted()))
                .truncate()
                .selectable(false),
        );
    }
    let mut buttons = child(
        ui,
        "album-controls",
        egui::Rect::from_min_max(
            egui::pos2(text_origin.x, bottom - 38.0),
            egui::pos2(inner.right(), bottom),
        ),
    );
    action = controls(
        &mut buttons,
        (width, &|width| {
            let beside = if width >= 520.0 {
                collection_cover_size(width, compact) + 24.0
            } else {
                0.0
            };
            width - 40.0 - beside
        }),
        view.language,
        view.title,
        view.track_count,
        view.loading,
        view.playing,
        if !playlist || !view.can_edit_playlist {
            view.follow
        } else {
            None
        },
        (!local).then_some((
            if playlist {
                MixKind::Playlist
            } else {
                MixKind::Album
            },
            view.mix,
        )),
        playlist && view.can_edit_playlist && !local,
        local,
        view.more,
    )
    .or(action);
    if playlist && view.can_edit_playlist {
        let edit_rect = egui::Rect::from_min_size(
            egui::pos2(inner.right() - 30.0, inner.top()),
            egui::vec2(30.0, 30.0),
        );
        let response = ui
            .add_enabled_ui(!view.loading, |ui| {
                let response = ui.interact(
                    edit_rect,
                    ui.id().with("playlist-hero-edit"),
                    Sense::click(),
                );
                if response.hovered() || response.has_focus() {
                    ui.painter().rect_filled(edit_rect, 8.0, theme::selected());
                }
                icons::paint(
                    ui.painter(),
                    edit_rect.shrink(5.0),
                    Icon::Edit,
                    if response.hovered() || response.has_focus() {
                        ui.visuals().text_color()
                    } else {
                        theme::muted()
                    },
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        ui.is_enabled(),
                        view.language
                            .text("Редактировать плейлист", "Edit playlist"),
                    )
                });
                response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(
                        view.language
                            .text("Редактировать плейлист", "Edit playlist"),
                    )
            })
            .inner;
        if response.clicked() {
            action = Some(Action::EditPlaylist);
        }
    }
    action
}

pub struct ReleasesView<'a> {
    pub language: Language,
    pub artist_id: &'a str,
    pub latest: &'a [Release],
    pub discography: &'a [Release],
    pub incomplete: bool,
    pub loading: bool,
    /// The full discography is still loading behind the latest releases.
    pub pending: bool,
    pub playback: Playback,
    pub related: &'a [crate::vk::api::RelatedArtist],
    /// Others' releases the artist appears on; their tab shows only when
    /// VK gave some.
    pub featuring: &'a [Release],
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ReleaseTab {
    #[default]
    Albums,
    Singles,
    Featuring,
}

pub fn artist_releases(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: ReleasesView<'_>,
) -> Option<Action> {
    let mut action = releases(ui, covers, view.language, view.latest, view.playback);
    ui.add_space(22.0);
    let id = ui.make_persistent_id(("artist-release-tab", view.artist_id));
    let mut tab = ui
        .ctx()
        .data(|data| data.get_temp::<ReleaseTab>(id))
        .unwrap_or_default();
    if tab == ReleaseTab::Featuring && view.featuring.is_empty() {
        tab = ReleaseTab::default();
    }
    let t = |ru, en| view.language.text(ru, en);
    let tabs = [
        (ReleaseTab::Albums, t("Альбомы", "Albums")),
        (ReleaseTab::Singles, t("Синглы и EP", "Singles & EPs")),
        (ReleaseTab::Featuring, t("Участие в релизах", "Appears on")),
    ];
    let tabs = if view.featuring.is_empty() {
        &tabs[..2]
    } else {
        &tabs[..]
    };
    crate::ui::tabs::row(ui, "artist-releases", &mut tab, tabs, view.pending);
    ui.ctx().data_mut(|data| data.insert_temp(id, tab));
    ui.add_space(10.0);
    if view.incomplete {
        theme::inset_heading(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(view.language.text(
                        "Не удалось загрузить всю дискографию.",
                        "Could not load the full discography.",
                    ))
                    .small()
                    .color(theme::muted()),
                );
                if ui
                    .add_enabled(
                        !view.loading,
                        egui::Button::new(view.language.text("Повторить", "Retry")).frame(false),
                    )
                    .clicked()
                {
                    action = Some(Action::ReloadReleases);
                }
            })
        });
        ui.add_space(6.0);
    }
    let filtered: Vec<_> = match tab {
        ReleaseTab::Featuring => view.featuring.iter().collect(),
        _ => view
            .discography
            .iter()
            .filter(|release| match tab {
                ReleaseTab::Albums => {
                    matches!(release.kind, ReleaseKind::Album | ReleaseKind::Unknown)
                }
                _ => matches!(release.kind, ReleaseKind::Single | ReleaseKind::Ep),
            })
            .collect(),
    };
    // The space under the last element before "You may also like".
    let mut tail_gap = SECTION_GAP;
    if filtered.is_empty() && !view.incomplete {
        // Same space under the note as between the tabs and the note: the
        // note's scope already adds one item spacing below it.
        tail_gap = 10.0 - ui.spacing().item_spacing.y;
        theme::inset_heading(ui, |ui| {
            ui.label(
                RichText::new(match tab {
                    ReleaseTab::Albums => view.language.text("Альбомов пока нет", "No albums yet"),
                    ReleaseTab::Singles => view
                        .language
                        .text("Синглов и EP пока нет", "No singles or EPs yet"),
                    ReleaseTab::Featuring => view
                        .language
                        .text("Участия в релизах нет", "Appears on nothing yet"),
                })
                .color(theme::muted()),
            )
        });
    }
    // Two rows first; the rest behind "Show all", which then offers "Hide".
    let limit = release_columns(ui.available_width()) * 2;
    let expanded_id = ui.make_persistent_id(("artist-discography-all", view.artist_id, tab as u8));
    let expanded = ui
        .ctx()
        .data(|data| data.get_temp::<bool>(expanded_id))
        .unwrap_or(false);
    let ready = !view.pending || !view.discography.is_empty();
    let shown = crate::ui::appear::share(ui, ("artist-discography", view.artist_id), ready);
    ui.push_id(("artist-discography", view.artist_id, tab as u8), |ui| {
        ui.multiply_opacity(shown);
        let caption = if tab == ReleaseTab::Featuring {
            Caption::Artists
        } else {
            Caption::Kind
        };
        if let Some(intent) = release_grid(
            ui,
            covers,
            view.language,
            &filtered,
            Rows::First(
                2,
                Opening {
                    id: expanded_id,
                    open: expanded,
                },
            ),
            view.playback,
            caption,
            "discography-tab",
        ) {
            action = Some(intent);
        }
    });
    if filtered.len() > limit {
        tail_gap = LINK_GAP;
        if expand_button(ui, view.language, expanded) {
            ui.ctx()
                .data_mut(|data| data.insert_temp(expanded_id, !expanded));
            ui.ctx().request_repaint();
        }
    }
    if let Some(intent) = related_artists(
        ui,
        covers,
        view.language,
        view.artist_id,
        view.related,
        tail_gap,
    ) {
        action = Some(intent);
    }
    // The page ends with the same space that separates its blocks.
    ui.add_space(SECTION_GAP);
    action
}

const SECTION_GAP: f32 = 22.0;
/// Extra space on each side of "Show all", added to the item spacing.
const LINK_GAP: f32 = 8.0;

/// "Show all" / "Hide" under a shortened grid: a compact link with equal
/// space above and below. Returns true when clicked.
pub fn expand_button(ui: &mut egui::Ui, language: Language, expanded: bool) -> bool {
    ui.add_space(LINK_GAP);
    theme::inset_heading(ui, |ui| {
        let label = if expanded {
            language.text("Скрыть", "Hide")
        } else {
            language.text("Показать все", "Show all")
        };
        let response = ui.add(
            egui::Label::new(RichText::new(label).color(theme::accent()))
                .sense(Sense::click())
                .selectable(false),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    })
}

/// Heading row for an artist's "Popular" track list: "Popular" on the left and
/// a "Show all" link on the right (opening the full track list) when `show_all`
/// is true. Returns where the heading stands and whether "Show all" is clicked.
pub fn popular_tracks_heading(
    ui: &mut egui::Ui,
    language: Language,
    show_all: bool,
) -> (egui::Rect, bool) {
    heading_row(
        ui,
        "popular-tracks-heading",
        language.text("Популярное", "Popular"),
        show_all.then(|| language.text("Показать все", "Show all")),
    )
}

/// The sign of a list on its way, after its `heading`.
pub fn list_loads(ui: &egui::Ui, heading: egui::Rect, busy: bool) {
    let after = heading.right_center() + egui::vec2(8.0, 0.0);
    let font = egui::FontId::new(20.0, theme::semibold());
    spinner::beside_title(ui, after, font, spinner::late(ui, "list", busy));
}

/// The "Tracks" heading above a track list, inset like the other headings,
/// with the list's track count, and how long it plays when known, after it as
/// smaller muted text on the same baseline. Returns where the text stands.
pub fn tracks_heading(
    ui: &mut egui::Ui,
    language: Language,
    count: Option<usize>,
    length: Option<String>,
) -> egui::Rect {
    theme::inset_heading(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let text = language.text("Треки", "Tracks");
            let font = egui::FontId::new(20.0, theme::semibold());
            let heading = ui.fonts_mut(|fonts| {
                fonts.layout_no_wrap(text.to_owned(), font.clone(), ui.visuals().text_color())
            });
            let response =
                ui.add(egui::Label::new(RichText::new(text).font(font)).selectable(false));
            let Some(count) = count.filter(|count| *count > 0) else {
                return response.rect;
            };
            let details = match length {
                Some(length) => format!("{count} · {length}"),
                None => count.to_string(),
            };
            let number = ui.fonts_mut(|fonts| {
                fonts.layout_job(theme::dotted_line(
                    &details,
                    &egui::FontId::proportional(TRACKS_COUNT_SIZE),
                    theme::muted(),
                ))
            });
            // On the heading's baseline, like text set in one line: centred,
            // the smaller digits floated above the letters' bottom.
            let baseline = |galley: &egui::Galley| {
                galley
                    .rows
                    .first()
                    .and_then(|row| Some(row.pos.y + row.row.glyphs.first()?.pos.y))
                    .unwrap_or(galley.size().y)
            };
            let line = response.rect.center().y - heading.size().y * 0.5 + baseline(&heading);
            let (rect, label) = ui.allocate_exact_size(
                egui::vec2(number.size().x, response.rect.height()),
                Sense::hover(),
            );
            label.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, ui.is_enabled(), number.text())
            });
            let pos = egui::pos2(rect.left(), line - baseline(&number));
            theme::paint_dotted(ui.painter(), pos, number, TRACKS_COUNT_SIZE, theme::muted());
            response.rect.union(rect)
        })
        .inner
    })
}

/// The same size as the count beside "My music".
const TRACKS_COUNT_SIZE: f32 = 16.0;

/// A section heading of an artist page with an optional accent link on the
/// right, both inset 8 points from the page's edges like the other headings.
/// Returns true when the link is clicked.
pub fn heading_with_link(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    title: &str,
    link: Option<&str>,
) -> bool {
    heading_row(ui, id_salt, title, link).1
}

/// The same, and where the heading's words stand.
pub fn heading_row(
    ui: &mut egui::Ui,
    id_salt: &'static str,
    title: &str,
    link: Option<&str>,
) -> (egui::Rect, bool) {
    let mut rect = ui.available_rect_before_wrap();
    rect.min.x = (rect.min.x + 8.0).min(rect.max.x);
    rect.max.x = (rect.max.x - 8.0).max(rect.min.x);
    ui.scope_builder(
        egui::UiBuilder::new()
            .id_salt(id_salt)
            .max_rect(rect)
            .layout(*ui.layout()),
        |ui| {
            ui.horizontal(|ui| {
                let heading = ui.add(
                    egui::Label::new(RichText::new(title).size(20.0).family(theme::semibold()))
                        .selectable(false),
                );
                let Some(label) = link else {
                    return (heading.rect, false);
                };
                // The words stand on one line: with the lines' middles level,
                // the smaller letters hang above the heading's. A whole number
                // of pixels, so the two scroll as one.
                let line = |text: &str, font: egui::FontId| {
                    let color = theme::accent();
                    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
                    let row = galley.rows.first();
                    let base = row.map_or(0.0, |row| {
                        row.pos.y + row.glyphs.first().map_or(0.0, |glyph| glyph.pos.y)
                    });
                    (galley.size(), base)
                };
                let (_, under) = line(title, egui::FontId::new(20.0, theme::semibold()));
                let (size, own) = line(label, egui::TextStyle::Body.resolve(ui.style()));
                let pixel = ui.pixels_per_point();
                let top = heading.rect.top() + ((under - own) * pixel).round() / pixel;
                let place = egui::Rect::from_min_size(
                    egui::pos2(ui.max_rect().right() - size.x, top),
                    size,
                );
                let place = egui::UiBuilder::new()
                    .max_rect(place)
                    .layout(Layout::right_to_left(Align::Center));
                let text = egui::Label::new(RichText::new(label).color(theme::accent()))
                    .sense(Sense::click())
                    .extend()
                    .selectable(false);
                let response = ui.scope_builder(place, |ui| ui.add(text)).inner;
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
                });
                let clicked = response
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked();
                (heading.rect, clicked)
            })
            .inner
        },
    )
    .inner
}

/// "Expand" / "Collapse" under an artist's shortened "Popular" track list:
/// keeps the inline 6/30 toggle on the left, matching `expand_button`.
pub fn popular_expand_button(ui: &mut egui::Ui, language: Language, expanded: bool) -> bool {
    ui.add_space(LINK_GAP);
    theme::inset_heading(ui, |ui| {
        let label = if expanded {
            language.text("Свернуть", "Collapse")
        } else {
            language.text("Развернуть", "Expand")
        };
        let response = ui.add(
            egui::Label::new(RichText::new(label).color(theme::accent()))
                .sense(Sense::click())
                .selectable(false),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    })
}

/// VK's "You may also like" artists at the bottom of an artist page.
fn related_artists(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    artist_id: &str,
    related: &[crate::vk::api::RelatedArtist],
    top_gap: f32,
) -> Option<Action> {
    if related.is_empty() {
        return None;
    }
    ui.add_space(top_gap);
    theme::inset_heading(ui, |ui| {
        ui.add(
            egui::Label::new(
                RichText::new(language.text("Вам могут понравиться", "You may also like"))
                    .size(20.0)
                    .family(theme::semibold()),
            )
            .selectable(false),
        )
    });
    ui.add_space(10.0);
    // One sliding row with edge arrows on hover, like Home's sections.
    let width = flow::columns(ui, "related-artists", |room| {
        ((room + 12.0) / 212.0).floor().clamp(1.0, 6.0) as usize
    })
    .value(|columns, room| ((room - 12.0 * (columns - 1) as f32) / columns as f32).max(1.0));
    let spans: Vec<(f32, f32)> = (0..related.len())
        .map(|index| (index as f32 * (width + 12.0), width))
        .collect();
    let mut action = None;
    crate::ui::carousel::carousel(
        ui,
        &format!("artist-related:{artist_id}"),
        &spans,
        64.0,
        language,
        |ui, index| {
            let item = &related[index];
            ui.push_id(("related-artist", &item.artist.id), |ui| {
                if related_card(ui, covers, item, width) {
                    action = Some(Action::OpenArtist(item.artist.clone()));
                }
            });
        },
    );
    action
}

fn related_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    item: &crate::vk::api::RelatedArtist,
    width: f32,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 64.0), Sense::click());
    let hovered = response.hovered() || response.has_focus();
    ui.painter().rect_filled(
        rect,
        12.0,
        if hovered {
            theme::tone(Color32::from_rgb(31, 38, 49))
        } else {
            theme::surface()
        },
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            12.0,
            Stroke::new(1.0, theme::accent()),
            egui::StrokeKind::Inside,
        );
    }
    let avatar =
        egui::Rect::from_min_size(rect.min + egui::vec2(10.0, 10.0), egui::Vec2::splat(44.0));
    let mut image = child(ui, "related-avatar", avatar);
    covers.show_rounded(&mut image, item.image_url.as_deref(), 44.0, 22);
    let mut text = child(
        ui,
        "related-name",
        egui::Rect::from_min_max(
            egui::pos2(avatar.right() + 12.0, rect.top()),
            rect.max - egui::vec2(10.0, 0.0),
        ),
    );
    text.with_layout(Layout::left_to_right(Align::Center), |ui| {
        ui.add(
            egui::Label::new(RichText::new(&item.artist.name).family(theme::semibold()))
                .truncate()
                .selectable(false),
        );
    });
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &item.artist.name)
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// The catalog supplies latest releases in display order. Fit one row to the window.
pub fn releases(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    releases: &[Release],
    playback: Playback,
) -> Option<Action> {
    if releases.is_empty() {
        return None;
    }
    ui.add_space(22.0);
    // "Open list" opens the whole discography, each release laid open.
    let open_list = heading_with_link(
        ui,
        "latest-releases-heading",
        language.text("Последние релизы", "Latest releases"),
        Some(language.text("Открыть список", "Open list")),
    );
    ui.add_space(8.0);
    let releases: Vec<_> = releases.iter().collect();
    let action = ui
        .push_id("latest-releases", |ui| {
            release_grid(
                ui,
                covers,
                language,
                &releases,
                Rows::Only(1),
                playback,
                Caption::Kind,
                "latest-releases",
            )
        })
        .inner;
    if open_list {
        Some(Action::OpenDiscography)
    } else {
        action
    }
}

fn release_columns(width: f32) -> usize {
    ((width + 14.0) / 174.0).floor().clamp(1.0, 16.0) as usize
}

/// What a release card says under its title.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caption {
    /// Year and kind, for the artist's own releases.
    Kind,
    /// Year and whose release it is, for "Appears on".
    Artists,
}

/// How many rows a grid of releases has.
#[derive(Clone, Copy)]
enum Rows {
    Only(usize),
    /// So many at first, and all of them once opened.
    First(usize, Opening),
}

#[allow(clippy::too_many_arguments)]
fn release_grid(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    releases: &[&Release],
    rows: Rows,
    playback: Playback,
    caption: Caption,
    // Which of the page's grids: a release may have a card in more than one,
    // and its cover flies back into the one it was opened from.
    section: &'static str,
) -> Option<Action> {
    if releases.is_empty() {
        return None;
    }
    let columns = flow::columns(ui, section, release_columns);
    let cell = |columns: usize, room: f32| {
        let width = ((room - 14.0 * (columns - 1) as f32) / columns as f32).max(1.0);
        egui::vec2(width, (width - 24.0).clamp(1.0, 200.0) + 65.0)
    };
    let tall = |rows| {
        let stride = |columns, room| cell(columns, room).y + 10.0;
        columns.height(releases.len(), rows, stride, 10.0)
    };
    let (max_rows, edge) = match rows {
        Rows::Only(rows) => (Some(rows), None),
        Rows::First(first, opening) => {
            let edge = opening.edge(ui, tall(Some(first)), tall(None));
            let closed = edge.is_none() && !opening.open;
            (closed.then_some(first), edge)
        }
    };
    let height = edge.map_or_else(|| tall(max_rows), |edge| edge.height);
    let (area, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let mut action = None;
    // Cards paint into a child bounded by the grid, so their inner widgets
    // can never stretch the page below the allocated rows.
    let mut cards = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("release-cards")
            .max_rect(area),
    );
    cards.set_clip_rect(edge.map_or(ui.clip_rect(), |edge| edge.clip(ui.clip_rect())));
    let ui = &mut cards;
    let opacity = ui.opacity();
    for (index, release) in releases.iter().enumerate() {
        let rect = columns.rect(|columns, room| {
            let size = cell(columns, room);
            let (row, column) = flow::Columns::spot(index, columns, max_rows);
            let step = size + egui::vec2(14.0, 10.0);
            egui::Rect::from_min_size(area.min + egui::vec2(column, row) * step, size)
        });
        let shown = columns.shown(index, max_rows) * edge.map_or(1.0, |edge| edge.shown(rect));
        if shown <= 0.0 || !ui.clip_rect().intersects(rect) {
            continue;
        }
        ui.set_opacity(opacity * shown);
        if let Some(intent) = release_card(
            ui, covers, language, release, rect, playback, caption, section,
        ) {
            action = Some(intent);
        }
    }
    action
}

#[allow(clippy::too_many_arguments)]
fn release_card(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    language: Language,
    release: &Release,
    rect: egui::Rect,
    playback: Playback,
    caption: Caption,
    section: &'static str,
) -> Option<Action> {
    let album = &release.album;
    let slot = egui::Id::new(("release-card", section));
    ui.push_id(("release", album.owner_id, album.id), |ui| {
        let response = ui.interact(rect, ui.id().with("card"), Sense::click());
        let fill = if response.hovered() || response.has_focus() {
            theme::tone(Color32::from_rgb(31, 38, 49))
        } else {
            theme::surface()
        };
        ui.painter().rect_filled(rect, 12.0, fill);
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect,
                12.0,
                Stroke::new(1.0, theme::accent()),
                egui::StrokeKind::Inside,
            );
        }
        let art_size = (rect.width() - 24.0).clamp(1.0, 200.0);
        let art = egui::Rect::from_min_size(
            rect.min + egui::vec2((rect.width() - art_size) * 0.5, 12.0),
            egui::Vec2::splat(art_size),
        );
        // Back from its page, the cover is still flying here (if the card is
        // in view: not into one scrolled away).
        let arriving = ui.is_rect_visible(art)
            && crate::ui::page_flight::arrive(
                ui.ctx(),
                crate::ui::page_flight::Place::Card,
                slot,
                (album.owner_id, album.id),
                album.cover_url.as_deref(),
                art,
            );
        if !arriving {
            artwork(ui, covers, art, album.cover_url.as_deref(), "release-art");
        }
        // Like VK: the blue play button appears inside the cover only while
        // the pointer is over the card, even for the release that is playing.
        let state = playback.state((album.owner_id, album.id));
        let play = ui
            .rect_contains_pointer(rect)
            .then(|| {
                cover_play::button(
                    ui,
                    cover_play::corner(art),
                    cover_play::radius(art),
                    ui.id().with("play"),
                    state,
                    language.text("Слушать", "Play"),
                )
            })
            .is_some_and(|play| play.clicked());
        let mut text = child(
            ui,
            "release-title",
            egui::Rect::from_min_max(
                egui::pos2(rect.left() + 12.0, art.bottom() + 11.0),
                rect.max - egui::vec2(12.0, 6.0),
            ),
        );
        text.spacing_mut().item_spacing.y = 2.0;
        text.add(
            egui::Label::new(RichText::new(&album.title).family(theme::semibold()))
                .truncate()
                .selectable(false),
        );
        text.add(
            egui::Label::new(
                RichText::new(match caption {
                    Caption::Kind => release.caption(language),
                    Caption::Artists => release.featuring_caption(language),
                })
                .small()
                .color(theme::muted()),
            )
            .truncate()
            .selectable(false),
        );
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &album.title)
        });
        let clicked = response.clicked();
        if clicked {
            response.surrender_focus();
            if !play {
                // Its cover flies into the album page's header.
                crate::ui::page_flight::launch(
                    ui.ctx(),
                    (album.owner_id, album.id),
                    slot,
                    album.cover_url.as_deref(),
                    art,
                );
            }
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if play {
            Some(Action::PlayAlbum(album.clone()))
        } else {
            clicked.then(|| Action::OpenAlbum(album.clone()))
        }
    })
    .inner
}

fn child(ui: &mut egui::Ui, id: &'static str, rect: egui::Rect) -> egui::Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child
}

fn artwork(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    rect: egui::Rect,
    url: Option<&str>,
    id: &'static str,
) {
    let mut image = child(ui, id, rect);
    covers.show(&mut image, url, rect.width());
}

/// A release or playlist cover, or an artist photo, opens full size over a
/// dimmed window. Any click, or Escape, closes it.
/// Opens the cover at `url` large when `art` is clicked; its context menu
/// copies or saves it, named after `title`.
pub(crate) fn cover_viewer(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    art: egui::Rect,
    url: &str,
    title: &str,
    language: Language,
) {
    let label = language.text("Открыть изображение", "Open image");
    let id = egui::Id::new(("release-cover-viewer", url));
    let open = ui.interact(art, id.with("open"), Sense::click());
    open.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let frame = ui.ctx().cumulative_frame_nr();
    if open
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        ui.data_mut(|data| data.insert_temp(id, frame));
    }
    // The viewer belongs to the page that opened it: leaving the page for a
    // frame closes it instead of reopening it on a later visit.
    let shown = ui.data(|data| data.get_temp::<u64>(id));
    if !shown.is_some_and(|last| last + 1 >= frame) {
        ui.data_mut(|data| data.remove::<u64>(id));
        return;
    }
    ui.data_mut(|data| data.insert_temp(id, frame));
    let screen = ui.ctx().content_rect();
    let size = (screen.width().min(screen.height()) * 0.82).clamp(120.0, 512.0);
    // A deep drop shadow lifts the cover off the page; the page is dimmed a
    // little less than black so the shadow shows on it.
    let modal = egui::Modal::new(id.with("modal"))
        .frame(egui::Frame::NONE.corner_radius(10).shadow(egui::Shadow {
            offset: [0, 18],
            blur: 72,
            spread: 10,
            color: Color32::BLACK,
        }))
        .backdrop_color(Color32::from_black_alpha(165))
        .show_fading(ui.ctx(), |ui| {
            let image = covers.show_high_resolution(ui, Some(url), Some(url), size, 10);
            let image = ui.interact(image.rect, id.with("image"), Sense::click());
            crate::covers::image_menu::show(ui, &image, covers.disk(), url, title, language);
            image.clicked()
        });
    if modal.inner || modal.should_close() {
        ui.data_mut(|data| data.remove::<u64>(id));
    }
}

/// How far from the line's start the first letter's ink begins in `font`.
pub(crate) fn ink_left(ui: &egui::Ui, text: &str, font: FontId) -> f32 {
    let galley = ui
        .painter()
        .layout_no_wrap(text.trim_start().to_owned(), font, Color32::WHITE);
    galley
        .rows
        .first()
        .and_then(|row| row.row.glyphs.first())
        .map_or(0.0, |glyph| glyph.pos.x + glyph.uv_rect.offset.x)
}

fn kicker(ui: &mut egui::Ui, text: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .small()
                .color(theme::accent_light(Color32::from_rgb(151, 181, 220))),
        )
        .selectable(false),
    );
}

fn backdrop(color: Option<Color32>) -> (Color32, Color32) {
    let Some(color) = color.or_else(|| theme::is_light().then(theme::accent)) else {
        return (
            theme::accent_tone(Color32::from_rgb(26, 49, 79)),
            theme::accent_tone(Color32::from_rgb(20, 29, 43)),
        );
    };
    let tint = |weight: f32| {
        let channel = |base, accent| {
            (f32::from(base) * (1.0 - weight) + f32::from(accent) * weight).round() as u8
        };
        Color32::from_rgb(
            channel(theme::background().r(), color.r()),
            channel(theme::background().g(), color.g()),
            channel(theme::background().b(), color.b()),
        )
    };
    (tint(0.23), tint(0.07))
}

pub(crate) fn background(painter: &egui::Painter, rect: egui::Rect, color: Option<Color32>) {
    let (left, right) = backdrop(color);
    theme::horizontal_gradient(painter, rect, 16.0, left, right);
}

/// The shade's color at the left edge; it thins out to nothing at the right.
pub(crate) fn fade_color(color: Option<Color32>) -> Color32 {
    let tint = color.map_or(theme::accent_tone(Color32::from_rgb(22, 36, 57)), |color| {
        backdrop(Some(color)).0
    });
    Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), 245)
}

/// Play, shuffle, the heart, and three dots with a menu of the rest: `mix`
/// is whose mix there is and whether it can start, `add_tracks` is an own
/// playlist, `local` is the local files.
#[allow(clippy::too_many_arguments)]
fn controls(
    ui: &mut egui::Ui,
    // How wide the header is, and the buttons' row in one of some width.
    room: (f32, &dyn Fn(f32) -> f32),
    language: Language,
    // Whose header it is, as it shows it.
    name: &str,
    track_count: usize,
    loading: bool,
    playing: bool,
    follow: Option<FollowView>,
    mix: Option<(MixKind, bool)>,
    add_tracks: bool,
    local: bool,
    more: MoreView,
) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let names = [
            language.text("Загружаем…", "Loading…"),
            language.text("Пауза", "Pause"),
            language.text("Слушать", "Listen"),
        ];
        let label = if loading && track_count == 0 {
            names[0]
        } else if playing {
            names[1]
        } else {
            names[2]
        };
        // The heart and the three dots each take 36px plus spacing.
        let follow_room = if follow.is_some() { 92.0 } else { 46.0 };
        let shuffle_label = language.text("Перемешать", "Shuffle");
        let font = FontId::new(14.0, theme::semibold());
        let galley =
            ui.painter()
                .layout_no_wrap(shuffle_label.into(), font, ui.visuals().text_color());
        let shuffle_own = galley.size().x + 50.0;
        // Play and Shuffle are alike, as wide as the longest of what either
        // says: nothing after them moves as the music starts or stops.
        let full_width = icons::widest_button(ui, &names).max(shuffle_own.ceil());
        // A narrow header would lose Shuffle for that.
        let spare = ui.available_width() - 46.0 - follow_room;
        let width = full_width.min(spare);
        let icon = if playing { Icon::Pause } else { Icon::Play };
        let play = ui
            .scope(|ui| {
                ui.style_mut().visuals.widgets.inactive.bg_fill = theme::primary();
                ui.style_mut().visuals.widgets.inactive.bg_stroke = Stroke::NONE;
                ui.style_mut().visuals.widgets.hovered.bg_fill = theme::accent();
                ui.style_mut().visuals.widgets.hovered.bg_stroke = Stroke::NONE;
                theme::on_primary_widgets(ui.style_mut());
                icons::wide_button(ui, Some(icon), label, track_count > 0, width)
            })
            .inner;
        if play.clicked() {
            action = Some(Action::Play);
        }
        let used = ui.cursor().left() - ui.max_rect().left();
        let (page, row) = room;
        let width = flow::by_width(ui.ctx(), ui.id().with("shuffle"), page, |page| {
            if row(page) - used >= full_width + follow_room {
                full_width
            } else {
                36.0
            }
        });
        // How much of the word there is beside the icon.
        let labelled = ((width - 36.0) / (full_width - 36.0).max(1.0)).clamp(0.0, 1.0);
        // The icon and the word together stand in the middle.
        let shift = ((full_width - shuffle_own) * 0.5).round();
        if ui.available_width() >= 36.0 + follow_room {
            let shuffle = ui
                .add_enabled_ui(track_count > 1, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(width, 36.0), Sense::click());
                    let visual = ui.style().interact(&response);
                    ui.painter().rect(
                        rect,
                        8.0,
                        visual.bg_fill,
                        visual.bg_stroke,
                        egui::StrokeKind::Inside,
                    );
                    crate::ui::modes::paint_list_shuffle(
                        ui.painter(),
                        response.id,
                        egui::Rect::from_min_size(
                            rect.min + egui::vec2(egui::lerp(9.0..=12.0 + shift, labelled), 9.0),
                            egui::vec2(18.0, 18.0),
                        ),
                        response.clicked(),
                        visual.fg_stroke.color,
                    );
                    if labelled > 0.0 {
                        let clip = ui.clip_rect().intersect(rect);
                        ui.painter()
                            .with_clip_rect(clip)
                            .galley_with_override_text_color(
                                rect.min + egui::vec2(36.0 + shift, (36.0 - galley.size().y) * 0.5),
                                galley,
                                visual.fg_stroke.color.gamma_multiply(labelled),
                            );
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            shuffle_label,
                        )
                    });
                    response
                })
                .inner
                .on_hover_text(shuffle_label);
            if shuffle.clicked() {
                shuffle.request_focus();
                action = Some(Action::Shuffle);
            }
        }
        if let Some(follow) = follow {
            let label = if follow.saved {
                language.text("Убрать из библиотеки", "Remove from Your Library")
            } else {
                language.text("Добавить в библиотеку", "Add to Your Library")
            };
            let heart = ui
                .add_enabled_ui(!follow.busy || follow.pending, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(36.0, 36.0), Sense::click());
                    let visual = ui.style().interact(&response);
                    ui.painter().rect(
                        rect,
                        8.0,
                        visual.bg_fill,
                        visual.bg_stroke,
                        egui::StrokeKind::Inside,
                    );
                    icons::paint_heart(
                        ui,
                        response.id,
                        rect.shrink(8.0),
                        follow.saved,
                        if follow.saved {
                            theme::accent()
                        } else {
                            visual.fg_stroke.color
                        },
                        follow.motion,
                    );
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::WidgetType::Button,
                            ui.is_enabled(),
                            follow.saved,
                            label,
                        )
                    });
                    response
                })
                .inner
                .on_hover_text(label);
            if heart.clicked() {
                action = Some(Action::ToggleLibraryLike);
            }
        }
        // Everything else is in the menu under the three dots.
        let dots = square_button(ui, Icon::More, language.text("Ещё", "More"), true);
        let chosen = egui::Popup::menu(&dots)
            .show(|ui| more_menu(ui, language, name, mix, add_tracks, local, more))
            .and_then(|shown| shown.inner);
        action = action.take().or(chosen);
    });
    action
}

/// The header's menu: what to do with the whole list, its mix, name and link.
/// It repeats no button of the header.
#[allow(clippy::too_many_arguments)]
fn more_menu(
    ui: &mut egui::Ui,
    language: Language,
    name: &str,
    mix: Option<(MixKind, bool)>,
    add_tracks: bool,
    local: bool,
    more: MoreView,
) -> Option<Action> {
    ui.set_width(252.0);
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.style_mut().interaction.selectable_labels = false;
    let mut action = None;
    let mut item = |ui: &mut egui::Ui, icon, label: &str, enabled, chosen| {
        if track_menu::row(ui, icon, label, enabled, false, false).clicked() {
            action = Some(chosen);
        }
    };
    if add_tracks {
        let label = language.text("Добавить треки", "Add tracks");
        item(ui, Icon::Plus, label, true, Action::AddTracks);
    }
    let label = language.text("Воспроизвести следующим", "Play next");
    item(ui, Icon::PlayNext, label, more.play_next, Action::PlayNext);
    // Local tracks are files already, and VK has no mix or link for them. An
    // artist's page lists only popular tracks, so it offers no download.
    let person = matches!(mix, Some((MixKind::Artist | MixKind::Curator, _)));
    let download = !local && !person;
    if download && more.downloading {
        let label = language.text("Остановить скачивание", "Stop downloading");
        item(ui, Icon::Close, label, true, Action::StopDownload);
    } else if download {
        let label = language.text("Скачать", "Download");
        item(ui, Icon::Save, label, more.download, Action::Download);
    }
    if let Some((kind, enabled)) = mix {
        let mix = match kind {
            MixKind::Curator => None,
            MixKind::Artist => Some((
                language.text("Микс по исполнителю", "Go to artist mix"),
                Action::ArtistMix,
            )),
            MixKind::Album => Some((
                language.text("Микс по альбому", "Go to album mix"),
                Action::CollectionMix,
            )),
            MixKind::Playlist => Some((
                language.text("Микс по плейлисту", "Go to playlist mix"),
                Action::CollectionMix,
            )),
        };
        if let Some((label, mix)) = mix {
            item(ui, Icon::Radio, label, enabled, mix);
        }
    }
    if let Some(blocked) = more.blocked {
        let label = track_menu::block_label(language, blocked);
        item(ui, Icon::Block, label, true, Action::ToggleBlock);
    }
    if local {
        let label = language.text("Открыть папку", "Open folder");
        item(ui, Icon::Folder, label, true, Action::OpenLocalFolder);
    } else {
        let label = if person {
            language.text("Копировать имя", "Copy name")
        } else {
            language.text("Копировать название", "Copy title")
        };
        let copy = Action::CopyName(name.to_owned());
        item(ui, Icon::Copy, label, !name.trim().is_empty(), copy);
        let label = language.text("Копировать ссылку", "Copy link");
        item(ui, Icon::CopyLink, label, true, Action::CopyLink);
    }
    action
}

/// A 36-point square button with only an icon; `label` is its tooltip.
fn square_button(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), Sense::click());
        let visual = ui.style().interact(&response);
        ui.painter().rect(
            rect,
            8.0,
            visual.bg_fill,
            visual.bg_stroke,
            egui::StrokeKind::Inside,
        );
        icons::paint(ui.painter(), rect.shrink(8.0), icon, visual.fg_stroke.color);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        response
    })
    .inner
    .on_hover_text(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Opens the header's menu and clicks `item`; returns the menu's texts,
    /// the square buttons before it and the action.
    fn pick_from_menu(
        follow: Option<FollowView>,
        mix: Option<(MixKind, bool)>,
        (add_tracks, local): (bool, bool),
        more: MoreView,
        item: &str,
    ) -> (Vec<String>, usize, Option<Action>) {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut tick = 0;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1;
            let mut action = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700.0, 500.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    focused: true,
                    events,
                    ..Default::default()
                },
                |ui| {
                    let room = ui.available_width();
                    action = controls(
                        ui,
                        (room, &|width| width),
                        Language::English,
                        "Somebody",
                        3,
                        false,
                        false,
                        follow,
                        mix,
                        add_tracks,
                        local,
                        more,
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };
        let press = |pos, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        let squares: Vec<egui::Rect> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect.size() == egui::vec2(36.0, 36.0) => {
                    Some(rect.rect)
                }
                _ => None,
            })
            .collect();
        let dots = squares
            .iter()
            .max_by(|a, b| a.left().total_cmp(&b.left()))
            .unwrap()
            .center();
        frame(press(dots, true));
        frame(press(dots, false));
        frame(Vec::new());
        let (output, _) = frame(Vec::new());
        let mut texts = Vec::new();
        let mut target = None;
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape
                && text.pos.y > 40.0
            {
                if text.galley.text() == item {
                    target = Some(text.pos + text.galley.size() * 0.5);
                }
                texts.push(text.galley.text().to_owned());
            }
        }
        let target = target.unwrap_or_else(|| panic!("no {item} in {texts:?}"));
        frame(press(target, true));
        let (_, action) = frame(press(target, false));
        (texts, squares.len(), action)
    }

    #[test]
    fn the_header_keeps_play_shuffle_and_the_heart_and_a_menu_holds_the_rest() {
        let follow = |saved| {
            Some(FollowView {
                saved,
                busy: false,
                pending: false,
                motion: Default::default(),
            })
        };
        let ready = MoreView {
            play_next: true,
            download: true,
            downloading: false,
            blocked: None,
        };
        // An artist: the heart is not repeated, and nothing to download.
        let artist = Some((MixKind::Artist, true));
        let person = |blocked| MoreView {
            blocked: Some(blocked),
            ..ready
        };
        for (item, wanted) in [
            ("Play next", Action::PlayNext),
            ("Go to artist mix", Action::ArtistMix),
            ("Block artist", Action::ToggleBlock),
            ("Copy name", Action::CopyName("Somebody".into())),
            ("Copy link", Action::CopyLink),
        ] {
            let (texts, squares, action) =
                pick_from_menu(follow(false), artist, (false, false), person(false), item);
            assert_eq!(action, Some(wanted));
            assert_eq!(squares, 2, "the heart and the dots");
            assert_eq!(
                texts,
                [
                    "Play next",
                    "Go to artist mix",
                    "Block artist",
                    "Copy name",
                    "Copy link"
                ]
            );
        }
        let (_, _, action) = pick_from_menu(
            follow(false),
            artist,
            (false, false),
            person(true),
            "Unblock artist",
        );
        assert_eq!(action, Some(Action::ToggleBlock));
        let album = Some((MixKind::Album, true));
        let (texts, _, action) =
            pick_from_menu(follow(true), album, (false, false), ready, "Download");
        assert_eq!(action, Some(Action::Download));
        assert_eq!(
            texts,
            [
                "Play next",
                "Download",
                "Go to album mix",
                "Copy title",
                "Copy link"
            ]
        );
        // An own playlist has no heart, but takes tracks.
        let playlist = Some((MixKind::Playlist, true));
        for (item, wanted) in [
            ("Add tracks", Action::AddTracks),
            ("Go to playlist mix", Action::CollectionMix),
            ("Copy title", Action::CopyName("Somebody".into())),
        ] {
            let (texts, squares, action) =
                pick_from_menu(None, playlist, (true, false), ready, item);
            assert_eq!((squares, action), (1, Some(wanted)));
            assert_eq!(texts.len(), 6, "{texts:?}");
        }
        // The local files: nothing that needs VK.
        let (texts, _, action) = pick_from_menu(None, None, (false, true), ready, "Open folder");
        assert_eq!(action, Some(Action::OpenLocalFolder));
        assert_eq!(texts, ["Play next", "Open folder"]);
        // A list being downloaded offers to stop.
        let busy = MoreView {
            downloading: true,
            ..ready
        };
        let item = "Stop downloading";
        let (texts, _, action) = pick_from_menu(follow(false), album, (false, false), busy, item);
        assert_eq!(action, Some(Action::StopDownload));
        assert!(!texts.iter().any(|text| text == "Download"));
        // What cannot be done now is not clickable.
        let off = MoreView::default();
        for (item, mix) in [
            ("Play next", artist),
            ("Download", album),
            ("Go to artist mix", Some((MixKind::Artist, false))),
        ] {
            let (_, _, action) = pick_from_menu(follow(false), mix, (false, false), off, item);
            assert_eq!(action, None, "{item}");
        }
    }

    #[test]
    fn playlist_heart_is_right_of_shuffle_and_aligned_with_play_even_in_a_narrow_row() {
        for language in [Language::Russian, Language::English] {
            for width in [280.0, 340.0, 700.0] {
                let ctx = egui::Context::default();
                theme::install(&ctx);
                let mut tick = 0;
                let mut action = None;
                let mut draw = |events| {
                    tick += 1;
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 100.0),
                            )),
                            time: Some(f64::from(tick) * 0.1),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            let room = ui.available_width();
                            action = controls(
                                ui,
                                (room, &|width| width),
                                language,
                                "Somebody",
                                3,
                                false,
                                false,
                                Some(FollowView {
                                    saved: false,
                                    busy: false,
                                    pending: false,
                                    motion: Default::default(),
                                }),
                                None,
                                false,
                                false,
                                MoreView::default(),
                            );
                        },
                    );
                    output.textures_delta.clear();
                    output
                };
                draw(Vec::new());
                let output = draw(Vec::new());
                let mut buttons: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| match &shape.shape {
                        egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.5 => {
                            Some(rect.rect)
                        }
                        _ => None,
                    })
                    .collect();
                buttons.sort_by(|a, b| a.left().total_cmp(&b.left()));
                assert_eq!(buttons.len(), 4, "Four controls must fit at {width}px");
                assert_eq!(buttons[2].size(), egui::vec2(36.0, 36.0));
                assert!((buttons[2].center().y - buttons[0].center().y).abs() < 0.5);
                assert!((buttons[2].left() - buttons[1].right() - 10.0).abs() < 0.5);
                // The three dots follow the heart.
                assert_eq!(buttons[3].size(), egui::vec2(36.0, 36.0));
                assert!((buttons[3].left() - buttons[2].right() - 10.0).abs() < 0.5);
                assert!(buttons[3].right() <= width);
                let point = buttons[2].center();
                for pressed in [true, false] {
                    draw(vec![
                        egui::Event::PointerMoved(point),
                        egui::Event::PointerButton {
                            pos: point,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ]);
                }
                assert_eq!(action, Some(Action::ToggleLibraryLike));
            }
        }
    }

    #[test]
    fn the_headers_buttons_stay_put_as_it_loads_plays_and_stops() {
        for language in [Language::Russian, Language::English] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut tick = 0;
            let mut places = Vec::new();
            for (tracks, loading, playing) in
                [(0, true, false), (3, false, false), (3, false, true)]
            {
                let mut buttons: Vec<egui::Rect> = Vec::new();
                for _ in 0..3 {
                    tick += 1;
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            time: Some(f64::from(tick) * 0.1),
                            ..Default::default()
                        },
                        |ui| {
                            controls(
                                ui,
                                (700.0, &|width| width),
                                language,
                                "Somebody",
                                tracks,
                                loading,
                                playing,
                                None,
                                None,
                                false,
                                false,
                                MoreView::default(),
                            );
                        },
                    );
                    output.textures_delta.clear();
                    buttons = output
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.5 => {
                                Some(rect.rect)
                            }
                            _ => None,
                        })
                        .collect();
                }
                assert_eq!(buttons.len(), 3, "play, shuffle and the dots");
                assert_eq!(buttons[0].size(), buttons[1].size(), "alike");
                places.push(buttons);
            }
            assert!(places.windows(2).all(|pair| pair[0] == pair[1]));
        }
    }

    #[test]
    fn playlist_description_keeps_paragraphs_literal_text_and_wraps_inside_both_gutters() {
        let description = "Первая строка описания.\n\nSecond paragraph with <b>literal markup</b> and a very long reference: https://example.test/abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz\nLast line.";
        for width in [180.0, 320.0, 760.0] {
            let ctx = egui::Context::default();
            theme::install(&ctx);
            let mut result = None;
            for tick in 1..=3 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 1100.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        ..Default::default()
                    },
                    |ui| {
                        playlist_description(ui, description);
                    },
                );
                output.textures_delta.clear();
                result = Some(output);
            }
            let output = result.unwrap();
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == description => Some(text),
                    _ => None,
                })
                .expect("Description is rendered as unchanged plain text");
            assert!(
                text.galley.rows.len() >= 5,
                "Paragraph and explicit line breaks must remain"
            );
            let bounds = text.visual_bounding_rect();
            assert!(bounds.left() >= 7.0, "Left gutter lost: {bounds:?}");
            assert!(
                bounds.right() <= width - 7.0,
                "Description escaped the right gutter at {width}: {bounds:?}"
            );
            assert_eq!(text.galley.job.sections[0].format.font_id.size, 14.0);
            assert_eq!(text.galley.job.sections[0].format.color, theme::muted());
            assert!(output.viewport_output.values().all(|viewport| {
                viewport
                    .commands
                    .iter()
                    .all(|command| matches!(command, egui::ViewportCommand::SetTheme(_)))
            }));
        }
    }

    #[test]
    fn missing_playlist_description_has_no_text_or_spacing() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            for text in ["", " ", "\n\t\r\n"] {
                let before = ui.cursor();
                playlist_description(ui, text);
                assert_eq!(ui.cursor(), before);
            }
        });
        output.textures_delta.clear();
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Text(_)))
        );
    }

    #[test]
    fn playlist_creator_is_below_the_title_and_name_and_chevron_open_the_exact_owner() {
        for language in [Language::Russian, Language::English] {
            for owner in [42, -77] {
                let context = egui::Context::default();
                theme::install(&context);
                let mut covers = CoverCache::new();
                let creator = crate::vk::api::PlaylistCreator {
                    owner_id: owner,
                    name: "Cynthoni".into(),
                };
                let mut render = |tick, events| {
                    let mut action = None;
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(700.0, 360.0),
                            )),
                            time: Some(f64::from(tick) * 0.1),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            action = playlist_header(
                                ui,
                                &mut covers,
                                AlbumView {
                                    cover_key: None,
                                    language,
                                    title: "Creator playlist",
                                    artists: &[],
                                    creator: Some(&creator),
                                    image_url: None,
                                    subtitle: "",
                                    track_count: 2,
                                    loading: false,
                                    playing: false,
                                    can_edit_playlist: false,
                                    follow: None,
                                    mix: false,
                                    more: MoreView::default(),
                                },
                            );
                        },
                    );
                    output.textures_delta.clear();
                    (output, action)
                };
                let mut output = render(1, Vec::new()).0;
                for tick in 2..4 {
                    output = render(tick, Vec::new()).0;
                }
                let find = |label: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .unwrap()
                };
                let title = find("Creator playlist");
                let name = find("Cynthoni");
                let arrow = find("›");
                assert!(name.top() > title.bottom());
                assert!(arrow.left() > name.right());
                assert!((arrow.center().y - name.center().y).abs() < 4.0);
                let creator_color = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == "Cynthoni" => {
                            Some(text.galley.job.sections[0].format.color)
                        }
                        _ => None,
                    })
                    .unwrap();
                assert_eq!(creator_color, theme::muted());
                for (tick, target) in [(4, name.center()), (8, arrow.center())] {
                    render(tick, pointer(target, true));
                    let (_, action) = render(tick + 1, pointer(target, false));
                    assert_eq!(
                        action,
                        Some(Action::OpenCreator(crate::vk::api::PlaylistCreator {
                            owner_id: owner,
                            name: "Cynthoni".into()
                        }))
                    );
                }
            }
        }
    }

    #[test]
    fn the_opened_cover_has_a_menu_to_copy_or_save_it() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let url = "https://sun9-1.userapi.com/synthetic-cover.jpg";
        let art = egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(120.0, 120.0));
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut tick = 0;
        let mut frame = |events: Vec<egui::Event>| {
            tick += 1;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| cover_viewer(ui, &mut covers, art, url, "Synthetic", Language::English),
            );
            output.textures_delta.clear();
            output
        };
        let click = |pos, button, pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        frame(Vec::new());
        for pressed in [true, false] {
            frame(click(art.center(), egui::PointerButton::Primary, pressed));
        }
        frame(Vec::new());
        for pressed in [true, false] {
            frame(click(
                screen.center(),
                egui::PointerButton::Secondary,
                pressed,
            ));
        }
        let output = frame(Vec::new());
        let text = |label: &str| {
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Text(text) if text.galley.text() == label)
            })
        };
        assert!(
            text("Copy image") && text("Save as…"),
            "the cover's menu is open"
        );
    }

    #[test]
    fn a_playlist_without_verified_creator_does_not_display_artists_or_a_fake_creator_link() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let artist = ArtistRef {
            id: "unrelated-artist".into(),
            name: "Music artist is not the playlist creator".into(),
        };
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            playlist_header(
                ui,
                &mut covers,
                AlbumView {
                    cover_key: None,
                    language: Language::English,
                    title: "Playlist",
                    artists: std::slice::from_ref(&artist),
                    creator: None,
                    image_url: None,
                    subtitle: "",
                    track_count: 1,
                    loading: false,
                    playing: false,
                    can_edit_playlist: false,
                    follow: None,
                    mix: false,
                    more: MoreView::default(),
                },
            );
        });
        output.textures_delta.clear();
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape,egui::Shape::Text(text)
            if text.galley.text()=="›" || text.galley.text()==artist.name))
        );
    }

    #[test]
    fn release_and_playlist_covers_open_full_size_but_artist_photos_do_not() {
        for (kind, point) in [
            ("album", egui::pos2(110.0, 110.0)),
            ("playlist", egui::pos2(110.0, 110.0)),
            ("artist", egui::pos2(840.0, 120.0)),
        ] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut covers = CoverCache::new();
            let mut tick = 0;
            let mut frame = |events: Vec<egui::Event>| {
                tick += 1;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 700.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let view = AlbumView {
                            cover_key: None,
                            language: Language::Russian,
                            title: "Release",
                            artists: &[],
                            creator: None,
                            image_url: Some("https://images.example.test/cover.jpg"),
                            subtitle: "",
                            track_count: 1,
                            loading: false,
                            playing: false,
                            can_edit_playlist: false,
                            follow: None,
                            mix: false,
                            more: MoreView::default(),
                        };
                        match kind {
                            "playlist" => {
                                playlist_header(ui, &mut covers, view);
                            }
                            "artist" => {
                                artist_header(
                                    ui,
                                    &mut covers,
                                    ArtistView {
                                        language: Language::Russian,
                                        name: "Artist",
                                        image_url: view.image_url,
                                        track_count: 1,
                                        loading: false,
                                        playing: false,
                                        follow: None,
                                        mix: false,
                                        more: MoreView::default(),
                                    },
                                );
                            }
                            _ => {
                                album_header(ui, &mut covers, view);
                            }
                        }
                    },
                );
                output.textures_delta.clear();
                output
            };
            let dimmed = |output: &egui::FullOutput| {
                output.shapes.iter().any(|shape| {
                    // The backdrop fades in, so its alpha is still rising.
                    matches!(&shape.shape, egui::Shape::Rect(rect)
                        if rect.rect.width() >= 900.0
                            && rect.fill.a() > 0
                            && rect.fill.r() == 0
                            && rect.fill.g() == 0
                            && rect.fill.b() == 0)
                })
            };
            frame(Vec::new());
            frame(vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            frame(vec![egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let opened = frame(Vec::new());
            if kind == "artist" {
                // The photo is the header's backing, not a preview button.
                assert!(!dimmed(&opened));
                continue;
            }
            assert!(dimmed(&opened), "{kind}");
            frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            assert!(!dimmed(&frame(Vec::new())));
        }
    }

    #[test]
    fn album_title_letters_start_where_the_kicker_and_artist_do() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let artists = [ArtistRef {
            id: "1".into(),
            name: "Synthetic artist".into(),
        }];
        for _ in 0..2 {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 360.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    album_header(
                        ui,
                        &mut covers,
                        AlbumView {
                            cover_key: None,
                            language: Language::English,
                            title: "Moon Mansion",
                            artists: &artists,
                            creator: None,
                            image_url: None,
                            subtitle: "2026",
                            track_count: 3,
                            loading: false,
                            playing: false,
                            can_edit_playlist: false,
                            follow: None,
                            mix: false,
                            more: MoreView::default(),
                        },
                    );
                },
            );
            output.textures_delta.clear();
            let ink = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => {
                            let glyph = &text.galley.rows[0].row.glyphs[0];
                            Some(text.pos.x + glyph.pos.x + glyph.uv_rect.offset.x)
                        }
                        _ => None,
                    })
                    .unwrap()
            };
            assert!((ink("Moon Mansion") - ink("ALBUM")).abs() < 0.75);
            let start = |label: &str| {
                output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos.x),
                        _ => None,
                    })
                    .unwrap()
            };
            // Only the title moves; the lines below keep the column's edge.
            assert_eq!(start("2026"), start("ALBUM"));
        }
    }

    #[test]
    fn playlist_header_has_its_own_kind_and_keeps_the_blue_play_action() {
        for language in [Language::Russian, Language::English] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut covers = CoverCache::new();
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(700.0, 360.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    playlist_header(
                        ui,
                        &mut covers,
                        AlbumView {
                            cover_key: None,
                            language,
                            title: "Synthetic playlist",
                            artists: &[],
                            creator: None,
                            image_url: None,
                            subtitle: "3 tracks",
                            track_count: 3,
                            loading: false,
                            playing: false,
                            can_edit_playlist: false,
                            follow: None,
                            mix: false,
                            more: MoreView::default(),
                        },
                    );
                },
            );
            output.textures_delta.clear();
            let contains = |label: &str| {
                output.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.text()==label))
            };
            assert!(contains(language.text("ПЛЕЙЛИСТ", "PLAYLIST")));
            assert!(!contains(language.text("АЛЬБОМ", "ALBUM")));
            assert!(output.shapes.iter().any(|shape|matches!(&shape.shape,egui::Shape::Rect(rect) if rect.fill==theme::primary() && rect.rect.height()>30.0 && rect.rect.height()<45.0 && rect.rect.width()>70.0)));
        }
    }

    #[test]
    fn playlist_edit_pencil_is_inside_the_hero_and_never_appears_on_album_or_readonly_pages() {
        for width in [330.0, 700.0] {
            for (playlist, can_edit) in [(true, true), (true, false), (false, true)] {
                let ctx = egui::Context::default();
                theme::install(&ctx);
                let mut covers = CoverCache::new();
                let mut tick = 0;
                let mut action = None;
                let mut render = |events| {
                    tick += 1;
                    let mut output = ctx.run_ui(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 380.0))),
                        time: Some(f64::from(tick) * 0.1), events, ..Default::default()
                    }, |ui| {
                        let view = AlbumView { cover_key: None, language: Language::English, title: "A long playlist title that still must not cover its edit control", artists: &[], creator: None, image_url: None, subtitle: "", track_count: 2, loading: false, playing: false, can_edit_playlist: can_edit, follow: None, mix: false, more: MoreView::default() };
                        action = if playlist { playlist_header(ui, &mut covers, view) } else { album_header(ui, &mut covers, view) };
                    });
                    output.textures_delta.clear();
                    output
                };
                render(Vec::new());
                render(Vec::new());
                render(Vec::new());
                let point = egui::pos2(width - 35.0, 35.0);
                let hovered = render(vec![egui::Event::PointerMoved(point)]);
                let edit_rect = hovered.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == theme::selected()
                            && rect.rect.size() == egui::vec2(30.0, 30.0)
                            && rect.rect.contains(point) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                });
                assert_eq!(edit_rect.is_some(), playlist && can_edit);
                if let Some(rect) = edit_rect {
                    assert!(
                        (rect.top() - 20.0).abs() < 0.5
                            && (width - rect.right() - 20.0).abs() < 0.5
                    );
                }
                render(pointer(point, true));
                render(pointer(point, false));
                assert_eq!(
                    action,
                    (playlist && can_edit).then_some(Action::EditPlaylist)
                );
            }
        }
    }

    #[test]
    fn artwork_tints_both_headers_but_play_buttons_stay_blue() {
        for color in [
            Color32::from_rgb(220, 30, 30),
            Color32::from_rgb(30, 220, 30),
            Color32::from_gray(150),
        ] {
            for artist in [false, true] {
                let context = egui::Context::default();
                theme::install(&context);
                let mut covers = CoverCache::new();
                let url = "https://images.example.test/synthetic-header.jpg";
                covers.seed_image_for_test(
                    &context,
                    url,
                    180.0,
                    egui::ColorImage::new([32, 32], vec![color; 32 * 32]),
                );
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(720.0, 420.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        if artist {
                            artist_header(
                                ui,
                                &mut covers,
                                ArtistView {
                                    follow: None,
                                    mix: false,
                                    more: MoreView::default(),
                                    language: Language::English,
                                    name: "Artist",
                                    image_url: Some(url),
                                    track_count: 3,
                                    loading: false,
                                    playing: false,
                                },
                            );
                        } else {
                            album_header(
                                ui,
                                &mut covers,
                                AlbumView {
                                    cover_key: None,
                                    language: Language::English,
                                    title: "Album",
                                    artists: &[],
                                    creator: None,
                                    image_url: Some(url),
                                    subtitle: "2026",
                                    track_count: 3,
                                    loading: false,
                                    playing: false,
                                    can_edit_playlist: false,
                                    follow: None,
                                    mix: false,
                                    more: MoreView::default(),
                                },
                            );
                        }
                    },
                );
                output.textures_delta.clear();
                let backdrop = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Mesh(mesh)
                            if mesh.calc_bounds().width() > 600.0
                                && mesh.calc_bounds().height() > 220.0
                                && mesh.vertices.len() < 100 =>
                        {
                            Some(
                                mesh.vertices
                                    .iter()
                                    .filter(|v| v.color.a() == 255)
                                    .max_by_key(|v| v.color.r().max(v.color.g()).max(v.color.b()))
                                    .unwrap()
                                    .color,
                            )
                        }
                        _ => None,
                    })
                    .unwrap();
                if color.r() > color.g() {
                    assert!(backdrop.r() > backdrop.g() + 20);
                } else if color.g() > color.r() {
                    assert!(backdrop.g() > backdrop.r() + 20);
                } else {
                    assert!(backdrop.b().abs_diff(backdrop.r()) <= 5);
                }
                assert!(
                    backdrop.r().max(backdrop.g()).max(backdrop.b()) <= 75,
                    "Header must stay dark enough for its text"
                );
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Rect(rect) if rect.fill==theme::primary() && rect.rect.height()>30.0 && rect.rect.height()<45.0 && rect.rect.width()>70.0)));
            }
        }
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

    fn links_frame(
        context: &egui::Context,
        artists: &[ArtistRef],
        fallback: &str,
        width: f32,
        tick: u32,
        events: Vec<egui::Event>,
    ) -> (egui::FullOutput, Option<ArtistRef>, f32) {
        let mut action = None;
        let mut height = 0.0;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 100.0),
                )),
                time: Some(f64::from(tick) * 0.1),
                events,
                ..Default::default()
            },
            |ui| {
                let top = ui.cursor().top();
                action = artist_links(ui, artists, fallback);
                height = ui.cursor().top() - top;
            },
        );
        output.textures_delta.clear();
        (output, action, height)
    }

    #[test]
    fn each_canonical_artist_is_an_independent_target_and_names_are_not_split() {
        let artists = [
            ArtistRef {
                id: "artist-1".into(),
                name: "Name, With Comma".into(),
            },
            ArtistRef {
                id: "artist-2".into(),
                name: "Second & Artist".into(),
            },
        ];
        let context = egui::Context::default();
        theme::install(&context);
        let mut output = links_frame(&context, &artists, "Raw display", 600.0, 1, vec![]).0;
        for tick in 2..4 {
            output = links_frame(&context, &artists, "Raw display", 600.0, tick, vec![]).0;
        }
        for (index, artist) in artists.iter().enumerate() {
            let target = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == artist.name => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .expect("Artist name must be a separate label");
            let tick = 4 + index as u32 * 2;
            links_frame(
                &context,
                &artists,
                "Raw display",
                600.0,
                tick,
                pointer(target, true),
            );
            let (_, action, _) = links_frame(
                &context,
                &artists,
                "Raw display",
                600.0,
                tick + 1,
                pointer(target, false),
            );
            assert_eq!(action, Some(artist.clone()));
        }
    }

    #[test]
    fn larger_artist_caption_preserves_each_link_and_fits_its_measured_height() {
        let artists = [
            ArtistRef {
                id: "first".into(),
                name: "First artist".into(),
            },
            ArtistRef {
                id: "second".into(),
                name: "Second & Artist".into(),
            },
        ];
        let context = egui::Context::default();
        theme::install(&context);
        let font = FontId::new(14.0, egui::FontFamily::Proportional);
        let mut tick = 0;
        let mut render = |events| {
            tick += 1;
            let mut action = None;
            let mut measured = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 100.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let top = ui.cursor().top();
                    action = artist_links_with_font(ui, &artists, "Raw display", font.clone());
                    measured = Some((
                        top,
                        ui.cursor().top() - top,
                        ui.fonts_mut(|fonts| fonts.row_height(&font)).max(16.0),
                    ));
                },
            );
            output.textures_delta.clear();
            (output, action, measured.unwrap())
        };
        let mut output = render(Vec::new()).0;
        for _ in 0..3 {
            output = render(Vec::new()).0;
        }
        for artist in &artists {
            let label = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == artist.name => Some(text),
                    _ => None,
                })
                .expect("Each canonical artist keeps a separate larger label");
            assert!(
                label
                    .galley
                    .job
                    .sections
                    .iter()
                    .all(|section| section.format.font_id.size == 14.0)
            );
            let target = label.visual_bounding_rect().center();
            render(pointer(target, true));
            let (next, action, (top, height, line_height)) = render(pointer(target, false));
            assert_eq!(action, Some(artist.clone()));
            assert_eq!(height, line_height + 8.0);
            for shape in &next.shapes {
                if let egui::Shape::Text(text) = &shape.shape
                    && artists
                        .iter()
                        .any(|artist| artist.name == text.galley.text())
                {
                    let bounds = text.visual_bounding_rect();
                    assert!(
                        bounds.top() >= top - 0.5 && bounds.bottom() <= top + line_height + 0.5
                    );
                }
            }
            output = next;
        }
    }

    #[test]
    fn narrow_artist_caption_stays_one_line_without_changing_row_height() {
        let artists = [ArtistRef {
            id: "long-name".into(),
            name: "Очень длинное имя исполнителя / A very long artist name ".repeat(6),
        }];
        let context = egui::Context::default();
        theme::install(&context);
        for width in [28.0, 90.0, 270.0] {
            let (_, _, height) = links_frame(&context, &artists, "", width, 1, vec![]);
            assert_eq!(height, 24.0, "16px caption plus ordinary 8px item spacing");
        }
    }

    #[test]
    fn legacy_artist_fallback_keeps_the_entire_display_name() {
        let context = egui::Context::default();
        theme::install(&context);
        let fallback = "Artist, With Comma & Ampersand";
        let mut output = links_frame(&context, &[], fallback, 600.0, 1, vec![]).0;
        for tick in 2..4 {
            output = links_frame(&context, &[], fallback, 600.0, tick, vec![]).0;
        }
        let target = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == fallback => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        links_frame(&context, &[], fallback, 600.0, 4, pointer(target, true));
        let (_, action, _) = links_frame(&context, &[], fallback, 600.0, 5, pointer(target, false));
        assert_eq!(
            action,
            Some(ArtistRef {
                id: String::new(),
                name: fallback.into()
            })
        );
    }

    #[test]
    fn the_artist_name_stands_evenly_between_kicker_and_buttons_and_lines_up_with_them() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(940.0, 600.0),
                )),
                ..Default::default()
            },
            |ui| {
                artist_header(
                    ui,
                    &mut covers,
                    ArtistView {
                        follow: None,
                        mix: false,
                        more: MoreView::default(),
                        language: Language::Russian,
                        // No ascenders or descenders: its ink spans cap
                        // height to baseline.
                        name: "NOVA",
                        image_url: None,
                        track_count: 10,
                        loading: false,
                        playing: false,
                    },
                );
            },
        );
        output.textures_delta.clear();
        // Each text's left and top of ink, and its baseline.
        let ink = |wanted: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == wanted => {
                        let (mut left, mut top, mut base) = (f32::MAX, f32::MAX, f32::MIN);
                        for row in &text.galley.rows {
                            for glyph in row.row.glyphs.iter().filter(|g| g.uv_rect.size.y > 0.0) {
                                let y = text.pos.y + row.pos.y + glyph.pos.y;
                                let x = text.pos.x + row.pos.x + glyph.pos.x;
                                left = left.min(x + glyph.uv_rect.offset.x);
                                top = top.min(y + glyph.uv_rect.offset.y);
                                base = base.max(y);
                            }
                        }
                        Some((left, top, base))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let kicker = ink("ИСПОЛНИТЕЛЬ");
        let name = ink("NOVA");
        let line = ink("Популярные треки и релизы");
        let buttons = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.fill == theme::primary() => Some(rect.rect.top()),
                _ => None,
            })
            .unwrap();
        let gaps = [name.1 - kicker.2, line.1 - name.2, buttons - line.2];
        for gap in gaps {
            assert!((gap - gaps[0]).abs() <= 1.5, "{gaps:?}");
        }
        // The large name's first letter lines up with the small texts'.
        let lefts = [kicker.0, name.0, line.0];
        for left in lefts {
            assert!((left - lefts[0]).abs() <= 1.0, "{lefts:?}");
        }
    }

    #[test]
    fn detail_headers_keep_long_titles_and_controls_within_their_surfaces() {
        let artists = [ArtistRef {
            id: "id".into(),
            name: "Artist".into(),
        }];
        for language in [Language::Russian, Language::English] {
            for width in [320.0, 520.0, 940.0] {
                // Each width at rest, not on the way from the one before.
                let context = egui::Context::default();
                theme::install(&context);
                let mut covers = CoverCache::new();
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 1200.0),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        artist_header(
                            ui,
                            &mut covers,
                            ArtistView {
                                follow: None,
                                mix: false,
                                more: MoreView::default(),
                                language,
                                name: "An artist with a very long displayed name "
                                    .repeat(4)
                                    .as_str(),
                                image_url: None,
                                track_count: 10,
                                loading: false,
                                playing: false,
                            },
                        );
                        album_header(
                            ui,
                            &mut covers,
                            AlbumView {
                                cover_key: None,
                                language,
                                title: "An album with a very long title ".repeat(4).as_str(),
                                artists: &artists,
                                creator: None,
                                image_url: None,
                                subtitle: "2026 · 10 tracks",
                                track_count: 10,
                                loading: false,
                                playing: false,
                                can_edit_playlist: false,
                                follow: None,
                                mix: false,
                                more: MoreView::default(),
                            },
                        );
                    },
                );
                for shape in &output.shapes {
                    if let egui::Shape::Text(text) = &shape.shape {
                        let bounds = text.visual_bounding_rect();
                        assert!(
                            bounds.left() >= -1.0 && bounds.right() <= width + 1.0,
                            "Text exceeds width {width}: {:?}: {bounds:?}",
                            text.galley.text()
                        );
                        assert!(
                            shape.clip_rect.contains_rect(bounds),
                            "Text clipped at width {width}: {:?}: {bounds:?} in {:?}",
                            text.galley.text(),
                            shape.clip_rect
                        );
                    }
                }
                output.textures_delta.clear();
            }
        }
    }

    #[test]
    fn artist_latest_stays_one_row_and_discography_tabs_filter_their_cards() {
        let release = |id, title: String, kind| Release {
            album: AlbumRef {
                id,
                owner_id: -42,
                title,
                access_key: None,
                cover_url: None,
            },
            kind,
            year: Some(2026),
            artists: None,
        };
        let latest: Vec<_> = (1..=12)
            .map(|id| release(id, format!("Latest {id}"), ReleaseKind::Single))
            .collect();
        let discography = vec![
            release(20, "Album only".into(), ReleaseKind::Album),
            release(21, "Single only".into(), ReleaseKind::Single),
            release(22, "EP only".into(), ReleaseKind::Ep),
        ];
        let featuring = vec![Release {
            artists: Some("Other feat. Synthetic".into()),
            ..release(30, "Guest spot".into(), ReleaseKind::Single)
        }];
        for width in [600.0, 1040.0] {
            let context = egui::Context::default();
            theme::install(&context);
            let mut covers = CoverCache::new();
            let mut frame = |tick, events| {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 1000.0),
                        )),
                        time: Some(f64::from(tick) * 0.1),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        artist_releases(
                            ui,
                            &mut covers,
                            ReleasesView {
                                language: Language::English,
                                artist_id: "synthetic",
                                latest: &latest,
                                discography: &discography,
                                incomplete: false,
                                loading: false,
                                pending: false,
                                playback: Playback::default(),
                                related: &[],
                                featuring: &featuring,
                            },
                        );
                    },
                );
                output.textures_delta.clear();
                output
            };
            let find = |output: &egui::FullOutput, title: &str| {
                output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == title => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
            };
            frame(1, vec![]);
            let output = frame(2, vec![]);
            assert!(find(&output, "Latest releases").is_some());
            let top = find(&output, "Latest 1").unwrap().top();
            for id in 1..=release_columns(width) {
                assert!((find(&output, &format!("Latest {id}")).unwrap().top() - top).abs() < 1.0);
            }
            assert!(find(&output, &format!("Latest {}", release_columns(width) + 1)).is_none());
            assert!(find(&output, "Album only").is_some());
            assert!(find(&output, "Single only").is_none());
            let tab = find(&output, "Singles & EPs").unwrap().center();
            frame(3, pointer(tab, true));
            frame(4, pointer(tab, false));
            let output = frame(5, vec![]);
            assert!(find(&output, "Album only").is_none());
            assert!(find(&output, "Single only").is_some());
            assert!(find(&output, "EP only").is_some());
            assert!(find(&output, "Guest spot").is_none());
            // "Appears on" sits right of Singles & EPs, with whose release
            // it is under the title.
            let singles = find(&output, "Singles & EPs").unwrap();
            let tab = find(&output, "Appears on").unwrap();
            assert!(
                tab.left() > singles.right() && (tab.center().y - singles.center().y).abs() < 1.0
            );
            frame(6, pointer(tab.center(), true));
            frame(7, pointer(tab.center(), false));
            let output = frame(8, vec![]);
            assert!(find(&output, "Single only").is_none());
            assert!(find(&output, "Guest spot").is_some());
            assert!(find(&output, "2026 · Other feat. Synthetic").is_some());
        }
    }

    #[test]
    fn discography_shows_two_rows_then_expands_with_hover_play_and_related_artists() {
        let release = |id: i64| Release {
            album: AlbumRef {
                id,
                owner_id: -42,
                title: format!("Album {id}"),
                access_key: None,
                cover_url: None,
            },
            kind: ReleaseKind::Album,
            year: Some(2026),
            artists: None,
        };
        let discography: Vec<_> = (1..=12).map(release).collect();
        let related = [crate::vk::api::RelatedArtist {
            artist: ArtistRef {
                id: "related_one".into(),
                name: "Related One".into(),
            },
            image_url: None,
        }];
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        // 600 px fits three columns: two rows are six albums.
        let mut frame = |tick: u32, events: Vec<egui::Event>| {
            let mut action = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 3000.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = artist_releases(
                        ui,
                        &mut covers,
                        ReleasesView {
                            language: Language::Russian,
                            artist_id: "synthetic",
                            latest: &[],
                            discography: &discography,
                            incomplete: false,
                            loading: false,
                            pending: false,
                            playback: Playback::default(),
                            related: &related,
                            featuring: &[],
                        },
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };
        let text = |output: &egui::FullOutput, label: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == label => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
        };
        let blue = |output: &egui::FullOutput| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if circle.fill == theme::accent() => {
                    Some(circle.center)
                }
                _ => None,
            })
        };
        let (output, _) = frame(1, Vec::new());
        assert!(text(&output, "Album 6").is_some());
        assert!(text(&output, "Album 7").is_none(), "only two rows at first");
        assert!(blue(&output).is_none(), "play buttons wait for hover");

        let card = text(&output, "Album 2").unwrap();
        let (output, _) = frame(2, vec![egui::Event::PointerMoved(card)]);
        let play = blue(&output).expect("hover shows the blue play button");
        frame(3, pointer(play, true));
        let (_, action) = frame(4, pointer(play, false));
        assert_eq!(action, Some(Action::PlayAlbum(release(2).album)));

        let (output, _) = frame(5, Vec::new());
        let rect_of = |label: &str| {
            output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .next_back()
                .unwrap()
        };
        let link = rect_of("Показать все");
        let cards_bottom = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect)
                    if rect.fill == theme::surface() && rect.rect.bottom() <= link.top() =>
                {
                    Some(rect.rect.bottom())
                }
                _ => None,
            })
            .fold(0.0, f32::max);
        let heading = rect_of("Вам могут понравиться");
        let above = link.top() - cards_bottom;
        let below = heading.top() - link.bottom();
        assert!(
            (above - below).abs() <= 1.0 && (14.0..=20.0).contains(&above),
            "Show all spacing: {above} above, {below} below"
        );
        let show_all = text(&output, "Показать все").unwrap();
        frame(6, pointer(show_all, true));
        frame(7, pointer(show_all, false));
        for tick in 8..14 {
            frame(tick, Vec::new());
        }
        let (output, _) = frame(14, Vec::new());
        assert!(text(&output, "Album 12").is_some(), "show all expands");
        assert!(text(&output, "Скрыть").is_some());

        let artist = text(&output, "Related One").unwrap();
        frame(15, pointer(artist, true));
        let (_, action) = frame(16, pointer(artist, false));
        assert_eq!(action, Some(Action::OpenArtist(related[0].artist.clone())));
    }

    #[test]
    fn an_empty_tab_note_has_equal_space_above_and_below() {
        let single = Release {
            album: AlbumRef {
                id: 1,
                owner_id: -42,
                title: "Only single".into(),
                access_key: None,
                cover_url: None,
            },
            kind: ReleaseKind::Single,
            year: Some(2026),
            artists: None,
        };
        let related = [crate::vk::api::RelatedArtist {
            artist: ArtistRef {
                id: "related_one".into(),
                name: "Related One".into(),
            },
            image_url: None,
        }];
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600.0, 1200.0),
                )),
                ..Default::default()
            },
            |ui| {
                artist_releases(
                    ui,
                    &mut covers,
                    ReleasesView {
                        language: Language::English,
                        artist_id: "synthetic-empty",
                        latest: &[],
                        discography: std::slice::from_ref(&single),
                        incomplete: false,
                        loading: false,
                        pending: false,
                        playback: Playback::default(),
                        related: &related,
                        featuring: &[],
                    },
                );
            },
        );
        output.textures_delta.clear();
        let text_rect = |label: &str| {
            output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == label => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap()
        };
        let tab_text = text_rect("Albums");
        let tab = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Rect(rect) if rect.rect.contains(tab_text.center()) => Some(rect.rect),
                _ => None,
            })
            .next()
            .expect("selected tab background");
        let note = text_rect("No albums yet");
        let heading = text_rect("You may also like");
        let above = note.top() - tab.bottom();
        let below = heading.top() - note.bottom();
        assert!(
            (above - below).abs() <= 1.0,
            "empty note spacing: {above} above, {below} below"
        );
    }

    #[test]
    fn release_card_opens_the_supplied_album_identity() {
        let context = egui::Context::default();
        theme::install(&context);
        let mut covers = CoverCache::new();
        let album = AlbumRef {
            id: -41,
            owner_id: 17,
            title: "A supplied release".into(),
            access_key: Some("opaque-access".into()),
            cover_url: None,
        };
        let mut frame = |tick: u32, events: Vec<egui::Event>| {
            let mut action = None;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(600.0, 600.0),
                    )),
                    time: Some(f64::from(tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    action = releases(
                        ui,
                        &mut covers,
                        Language::Russian,
                        &[Release {
                            album: album.clone(),
                            kind: ReleaseKind::Album,
                            year: None,
                            artists: None,
                        }],
                        Playback::default(),
                    );
                },
            );
            output.textures_delta.clear();
            (output, action)
        };
        let mut output = frame(1, vec![]).0;
        for tick in 2..4 {
            output = frame(tick, vec![]).0;
        }
        let target = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == album.title => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        frame(4, pointer(target, true));
        let (_, action) = frame(5, pointer(target, false));
        assert_eq!(action, Some(Action::OpenAlbum(album)));
    }
}
