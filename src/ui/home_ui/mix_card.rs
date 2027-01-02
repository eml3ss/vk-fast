//! VK Mix on Home in the styles that stand on a plate of the mix's colours:
//! a strip, a card among the shortcuts and a fan of covers.
use super::*;
use crate::covers::cover_lookup;

/// The plates' corners, as on the cards under them.
const RADIUS: f32 = 12.0;
const STRIP_HEIGHT: f32 = 76.0;
/// As tall as the shortcuts under it.
const FAN_HEIGHT: f32 = SHORTCUT_COVERS + 2.0 * SHORTCUT_PADDING;
const PLAY: f32 = 22.0;

/// A strip across the page: Play, the name and the settings.
pub(super) fn strip(ui: &mut egui::Ui, view: &HomeView<'_>) -> Option<Action> {
    let rect = whole_width(ui, STRIP_HEIGHT);
    let mut action = plate(ui, rect, view);
    let play = egui::pos2(rect.left() + 16.0 + PLAY, rect.center().y);
    action = play_button(ui, view, play).or(action);
    let (left, chosen) = settings_button(ui, view, rect.right() - 16.0, rect.center().y);
    let area = egui::Rect::from_min_max(
        egui::pos2(play.x + PLAY + 16.0, rect.top()),
        egui::pos2(left - 14.0, rect.bottom()),
    );
    words(ui, view, area);
    chosen.or(action)
}

/// A card among the shortcuts, `rect`.
pub(super) fn card(ui: &mut egui::Ui, rect: egui::Rect, view: &HomeView<'_>) -> Option<Action> {
    let mut action = plate(ui, rect, view);
    let play = egui::pos2(rect.left() + 20.0 + PLAY, rect.center().y);
    action = play_button(ui, view, play).or(action);
    let mut right = rect.right() - 20.0;
    if view.connected {
        right -= ROUND_SETTINGS;
        let center = egui::pos2(right + ROUND_SETTINGS * 0.5, rect.center().y);
        action = round_settings(ui, view, center).or(action);
    }
    let area = egui::Rect::from_min_max(
        egui::pos2(play.x + PLAY + 20.0, rect.top()),
        egui::pos2(right - 12.0, rect.bottom()),
    );
    words(ui, view, area);
    action
}

const ROUND_SETTINGS: f32 = 38.0;

/// The mix's settings where there is no room for a name.
fn round_settings(ui: &mut egui::Ui, view: &HomeView<'_>, center: egui::Pos2) -> Option<Action> {
    let mut button = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("mix-card-settings")
            .max_rect(egui::Rect::from_center_size(
                center,
                egui::Vec2::splat(ROUND_SETTINGS),
            ))
            .layout(Layout::left_to_right(Align::Center)),
    );
    veil(&mut button);
    let label = view.language.text("Настроить", "Configure");
    icons::compact_button(&mut button, Icon::Sliders, label, true, false)
        .clicked()
        .then_some(Action::ConfigureMix)
}

/// A strip with the covers of what plays now and next fanned out at its end.
/// Until the mix plays, they are the covers of the library.
pub(super) fn fan(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    view: &HomeView<'_>,
) -> Option<Action> {
    const PADDING: f32 = 20.0;
    /// The narrowest strip that still has room for the covers.
    const ROOM: f32 = 640.0;
    let rect = whole_width(ui, FAN_HEIGHT);
    let mut action = plate(ui, rect, view);
    let urls = fan_covers(view);
    let fits = f32::from(u8::from(rect.width() >= ROOM && !urls.is_empty()));
    let id = egui::Id::new("home-mix-fan");
    let shown = flow::settle_at(ui.ctx(), id, rect.width(), fits);
    // They take only as much room as there are of them.
    let taken = COVER + STEP * urls.len().saturating_sub(1) as f32 + 2.0 * TURNED + PADDING;
    if shown > 0.0 {
        paint_fan(ui, covers, rect.shrink(PADDING), &urls, shown);
    }
    let play = egui::pos2(rect.left() + PADDING + PLAY, rect.center().y);
    action = play_button(ui, view, play).or(action);
    let right = rect.right() - PADDING - taken * shown;
    let (left, chosen) = settings_button(ui, view, right, rect.center().y);
    let area = egui::Rect::from_min_max(
        egui::pos2(play.x + PLAY + 20.0, rect.top()),
        egui::pos2(left - 14.0, rect.bottom()),
    );
    words(ui, view, area);
    chosen.or(action)
}

/// One cover of the fan, and how far it stands from the next.
const COVER: f32 = 66.0;
const STEP: f32 = 39.0;
/// How far a turned cover's corners reach past it.
const TURNED: f32 = 4.0;

/// Up to three different covers, the current track's first.
fn fan_covers(view: &HomeView<'_>) -> Vec<String> {
    let tracks = if view.mix_tracks.is_empty() {
        view.library
    } else {
        view.mix_tracks
    };
    let mut urls = Vec::with_capacity(3);
    for track in tracks.iter().take(COLLAGE_TRACKS) {
        if let Some(url) = cover_lookup::cover(track)
            && !urls.iter().any(|seen| *seen == *url)
        {
            urls.push(url.into_owned());
            if urls.len() == 3 {
                break;
            }
        }
    }
    urls
}

/// The covers at the right end of `area`, each further one behind the last,
/// fainter and turned more.
fn paint_fan(
    ui: &mut egui::Ui,
    covers: &mut CoverCache,
    area: egui::Rect,
    urls: &[String],
    shown: f32,
) {
    const ANGLES: [f32; 3] = [-3.0, 3.0, 8.0];
    const STRENGTH: [f32; 3] = [1.0, 0.75, 0.5];
    let ground = theme::background();
    for (index, url) in urls.iter().enumerate().rev() {
        // The last one is at the end.
        let from_end = (urls.len() - 1 - index) as f32;
        let center = egui::pos2(
            area.right() - TURNED - COVER * 0.5 - STEP * from_end,
            area.center().y,
        );
        let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(COVER));
        let mut cover = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("mix-fan", index))
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        cover.multiply_opacity(STRENGTH[index] * shown);
        let first = cover.painter().add(egui::Shape::Noop);
        cover
            .painter()
            .rect_filled(rect.expand(2.0), RADIUS, ground);
        covers.show_rounded(&mut cover, Some(url), COVER, 10);
        let last = cover.painter().add(egui::Shape::Noop);
        // The cover is drawn upright, then turned about its middle.
        let layer = cover.layer_id();
        let angle = ANGLES[index].to_radians();
        cover.ctx().graphics_mut(|graphics| {
            let list = graphics.entry(layer);
            for index in first.0..last.0 {
                list.mutate_shape(egui::layers::ShapeIdx(index), |shape| {
                    if let egui::Shape::Rect(rect) = &mut shape.shape {
                        *rect = rect.clone().with_angle_and_pivot(angle, center);
                    }
                });
            }
        });
    }
}

/// The lines under the name: the theme's text, a little softer.
fn quiet(ui: &egui::Ui) -> Color32 {
    ui.visuals().text_color().gamma_multiply(0.78)
}

fn whole_width(ui: &mut egui::Ui, height: f32) -> egui::Rect {
    let size = egui::vec2(ui.available_width(), height);
    ui.allocate_exact_size(size, Sense::hover()).0
}

/// The mix's colours under a card, slowly moving while it plays. A click on
/// it past its buttons plays the mix too.
fn plate(ui: &mut egui::Ui, rect: egui::Rect, view: &HomeView<'_>) -> Option<Action> {
    let response = ui.interact(rect, ui.id().with("mix-plate"), Sense::click());
    let moving =
        view.mix_playing && crate::ui::animations::on(crate::ui::animations::Kind::MixCard);
    let flow = MixFlow::advance(ui, moving);
    if !ui.is_rect_visible(rect) {
        return None;
    }
    if moving {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f32(1.0 / 30.0));
    }
    let lit = ui.ctx().animate_bool_responsive(
        response.id,
        response.contains_pointer() || response.has_focus(),
    );
    let strength = 0.58 + 0.08 * lit;
    let ground = theme::background().to_array();
    let patches = mix_patches(flow);
    theme::rounded_field(ui.painter(), rect, RADIUS, |point| {
        let color = mix_color(&patches, (point - rect.min) / rect.size());
        let [r, g, b] = std::array::from_fn(|i| {
            egui::lerp(f32::from(ground[i])..=color[i], strength).round() as u8
        });
        Color32::from_rgb(r, g, b)
    });
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            RADIUS,
            Stroke::new(1.0, theme::primary()),
            egui::StrokeKind::Inside,
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name(view))
    });
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        .then(|| play_action(view))
        .flatten()
}

/// What Play does now: nothing while the mix is on its way.
fn play_action(view: &HomeView<'_>) -> Option<Action> {
    if !view.connected {
        Some(Action::SignIn)
    } else if view.mix_loading {
        None
    } else {
        Some(Action::PlayMix)
    }
}

fn play_button(ui: &mut egui::Ui, view: &HomeView<'_>, center: egui::Pos2) -> Option<Action> {
    let language = view.language;
    let busy = view.connected && view.mix_loading;
    let label = if !view.connected {
        language.text("Войти в VK", "Sign in with VK")
    } else if view.mix_playing {
        language.text("Пауза", "Pause")
    } else {
        language.text("Слушать", "Listen")
    };
    icons::play_circle(ui, center, 2.0 * PLAY, view.mix_playing, busy, label)
        .clicked()
        .then(|| play_action(view))
        .flatten()
}

fn name(view: &HomeView<'_>) -> &'static str {
    view.language.text("VK Микс", "VK Mix")
}

/// The line under the name.
fn about(view: &HomeView<'_>) -> &'static str {
    view.language.text(
        "Музыкальные рекомендации для вас",
        "Personal music recommendations for you",
    )
}

/// The name and the line under it in the middle of `area`, of the size they
/// have on the shortcuts.
fn words(ui: &egui::Ui, view: &HomeView<'_>, area: egui::Rect) {
    let quiet = (SMALL, quiet(ui));
    Lines::new(ui, area.width(), name(view), 16.0, &[about(view)], quiet).centred(ui, area);
}

fn settings_label<'a>(view: &HomeView<'a>) -> &'a str {
    if view.connected {
        view.mix_choice
            .unwrap_or_else(|| view.language.text("Настроить", "Configure"))
    } else {
        view.language.text("Войти в VK", "Sign in with VK")
    }
}

/// A choice shorter than the button's own name does not make it narrower.
fn settings_width(ui: &egui::Ui, view: &HomeView<'_>) -> f32 {
    let configure = view.language.text("Настроить", "Configure");
    icons::widest_button(ui, &[configure, settings_label(view)])
}

/// The mix's settings (or signing in) as the big card has them, ending at
/// `right` with its middle at `middle`. Returns where it starts.
fn settings_button(
    ui: &mut egui::Ui,
    view: &HomeView<'_>,
    right: f32,
    middle: f32,
) -> (f32, Option<Action>) {
    let width = settings_width(ui, view);
    let rect = egui::Rect::from_min_max(
        egui::pos2(right - width, middle - 18.0),
        egui::pos2(right + 1.0, middle + 18.0),
    );
    let mut button = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("mix-settings-button")
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let action = if view.connected {
        configure_button(&mut button, view, width)
    } else {
        veil(&mut button);
        let label = settings_label(view);
        icons::wide_button(&mut button, Some(Icon::ArrowRight), label, true, width)
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
            .then_some(Action::SignIn)
    };
    (rect.left(), action)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TITLE: &str = "VK Mix";

    #[test]
    fn the_settings_keep_their_width_with_a_shorter_choice() {
        for style in [MixStyle::Strip, MixStyle::Fan] {
            let mut scene = Scene::new();
            let mut button = |choice: Option<&'static str>| {
                let mut output = None;
                for _ in 0..3 {
                    let frame = scene.frame(style, 900.0, |view| view.mix_choice = choice, vec![]);
                    output = Some(frame.0);
                }
                let output = output.unwrap();
                let found = output.shapes.iter().find_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if (rect.rect.height() - 36.0).abs() < 0.5 => {
                        Some(rect.rect)
                    }
                    _ => None,
                });
                found.expect("the settings button")
            };
            assert_eq!(button(Some("Sad")), button(None));
        }
    }

    struct Scene {
        context: egui::Context,
        covers: CoverCache,
        tick: u32,
        library: Vec<Track>,
        recent: AlbumRef,
    }

    impl Scene {
        fn new() -> Self {
            let context = egui::Context::default();
            theme::install(&context);
            let list = |id: i64, title: &str| AlbumRef {
                owner_id: 42,
                id,
                title: title.into(),
                access_key: None,
                cover_url: None,
            };
            let library = (0..4)
                .map(|index| Track {
                    id: index + 1,
                    title: format!("Song {index}"),
                    artist: "Someone".into(),
                    cover_url: Some(format!("https://example.invalid/{index}.jpg")),
                    album: None,
                    ..crate::model::demo_tracks().remove(0)
                })
                .collect();
            Self {
                covers: CoverCache::new(),
                context,
                tick: 0,
                library,
                recent: list(7, "Lately"),
            }
        }

        fn frame(
            &mut self,
            style: MixStyle,
            width: f32,
            tune: impl Fn(&mut HomeView<'_>),
            events: Vec<egui::Event>,
        ) -> (egui::FullOutput, Option<Action>) {
            self.tick += 1;
            let catalog = HomeCatalog {
                recent: Some(self.recent.clone()),
                ..Default::default()
            };
            let mut action = None;
            let mut output = self.context.clone().run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 700.0),
                    )),
                    time: Some(f64::from(self.tick) * 0.1),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut view = HomeView {
                        language: Language::English,
                        library: &self.library,
                        library_total: Some(4),
                        recent: &[],
                        playing: None,
                        queue_origin: None,
                        connected: true,
                        loading: true,
                        mix_loading: false,
                        mix_playing: false,
                        mix_choice: None,
                        mix_style: style,
                        mix_tracks: &[],
                        collections: &[],
                        catalog: &catalog,
                        active_mix: None,
                        active_mix_playing: false,
                        pending_mix: None,
                        playback: Playback::default(),
                        error: None,
                    };
                    tune(&mut view);
                    action = show(ui, &mut self.covers, view, None, &mut TrackRows::default());
                },
            );
            output.textures_delta.clear();
            (output, action)
        }

        fn click(
            &mut self,
            style: MixStyle,
            width: f32,
            tune: impl Fn(&mut HomeView<'_>),
            at: egui::Pos2,
        ) -> Option<Action> {
            let button = |pressed| {
                vec![
                    egui::Event::PointerMoved(at),
                    egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]
            };
            self.frame(style, width, &tune, button(true));
            self.frame(style, width, &tune, button(false)).1
        }
    }

    const PLATES: [MixStyle; 3] = [MixStyle::Strip, MixStyle::Card, MixStyle::Fan];

    fn text(output: &egui::FullOutput, label: &str) -> Option<egui::Rect> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
    }

    /// The plate: the largest mesh of colours.
    fn plate_of(output: &egui::FullOutput) -> egui::Rect {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Mesh(mesh) if mesh.texture_id == egui::TextureId::default() => {
                    Some(mesh.calc_bounds())
                }
                _ => None,
            })
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .expect("the plate")
    }

    #[test]
    fn every_plate_plays_the_mix_and_opens_its_settings_in_any_window() {
        for style in PLATES {
            for width in [380.0, 560.0, 810.0, 1300.0] {
                let mut scene = Scene::new();
                let plain = |_: &mut HomeView<'_>| {};
                for _ in 0..3 {
                    scene.frame(style, width, plain, Vec::new());
                }
                let (output, _) = scene.frame(style, width, plain, Vec::new());
                let name = text(&output, TITLE).unwrap_or_else(|| panic!("{style:?} {width}"));
                let plate = plate_of(&output);
                assert!(plate.contains_rect(name), "{style:?} {width}: {plate:?}");
                assert!(plate.right() <= width + 1.0 && plate.left() >= -1.0);
                // The round button, by its own size.
                let play = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Circle(circle) if circle.radius == PLAY => Some(circle.center),
                        _ => None,
                    })
                    .expect("Play");
                assert!(plate.contains(play));
                // As far from the plate's edge as from the words, and in the
                // middle of the plate.
                let before = play.x - PLAY - plate.left();
                let after = name.left() - play.x - PLAY;
                assert!((before - after).abs() < 1.5, "{style:?}: {before}, {after}");
                assert!((play.y - plate.center().y).abs() < 0.01, "{style:?}");
                assert_eq!(
                    scene.click(style, width, plain, play),
                    Some(Action::PlayMix)
                );
                assert_eq!(
                    scene.click(style, width, plain, name.center()),
                    Some(Action::PlayMix),
                    "{style:?}: the plate itself"
                );
                // Its settings, by name or by the round button at the end.
                let settings = text(&output, "Configure").map_or_else(
                    || egui::pos2(plate.right() - 20.0 - 19.0, plate.center().y),
                    |label| label.center(),
                );
                assert_eq!(
                    scene.click(style, width, plain, settings),
                    Some(Action::ConfigureMix),
                    "{style:?} {width}"
                );
                // While it connects a second press does nothing; signed out,
                // all of it signs in.
                let loading = |view: &mut HomeView<'_>| view.mix_loading = true;
                assert_eq!(scene.click(style, width, loading, play), None);
                let out = |view: &mut HomeView<'_>| view.connected = false;
                assert_eq!(scene.click(style, width, out, play), Some(Action::SignIn));
            }
        }
    }

    #[test]
    fn the_plates_say_the_same_whatever_the_mix_plays() {
        const ABOUT: &str = "Personal music recommendations for you";
        let tracks = Scene::new().library;
        for style in PLATES {
            for playing in [false, true] {
                let mut scene = Scene::new();
                let tune = |view: &mut HomeView<'_>| {
                    view.mix_playing = playing;
                    if playing {
                        view.mix_tracks = Box::leak(tracks[..3].to_vec().into_boxed_slice());
                    }
                };
                for _ in 0..3 {
                    scene.frame(style, 1300.0, tune, Vec::new());
                }
                let (output, _) = scene.frame(style, 1300.0, tune, Vec::new());
                assert!(text(&output, ABOUT).is_some(), "{style:?}");
                assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Text(text) if text.galley.text().contains("Song"))));
            }
        }
    }

    #[test]
    fn the_fan_turns_its_covers_and_gives_way_in_a_narrow_page() {
        let mut scene = Scene::new();
        let turned = |scene: &mut Scene, width: f32| {
            let mut output = None;
            for _ in 0..12 {
                output = Some(scene.frame(MixStyle::Fan, width, |_| {}, Vec::new()).0);
            }
            let output = output.unwrap();
            let angles: Vec<f32> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(rect) if rect.angle != 0.0 && rect.rect.width() > COVER => {
                        Some(rect.angle.to_degrees().round())
                    }
                    _ => None,
                })
                .collect();
            angles
        };
        assert_eq!(turned(&mut scene, 1000.0), [8.0, 3.0, -3.0]);
        assert!(turned(&mut scene, 500.0).is_empty());
    }

    #[test]
    fn the_shortcuts_keep_beside_vk_mix_without_overlapping() {
        let size = egui::vec2(96.0, 12.0);
        for style in [MixStyle::Gradient, MixStyle::Card] {
            for count in 3..=5 {
                for room in (380..1800).step_by(37).map(|room| room as f32) {
                    let columns = shortcut_columns(style, room, count);
                    let places: Vec<egui::Rect> = (0..count)
                        .map(|index| shortcut_place(style, columns, room, count, index, size))
                        .collect();
                    for (index, place) in places.iter().enumerate() {
                        assert!(place.left() >= 0.0 && place.right() <= room + 0.01);
                        // Wide enough to read, unless the page is not.
                        let least = SHORTCUT_WIDTH.min(room);
                        assert!(place.width() >= least - 0.01, "{style:?} {room}: {place:?}");
                        for other in &places[index + 1..] {
                            assert!(!place.shrink(0.1).intersects(*other), "{style:?} {room}");
                        }
                    }
                    // The last row reaches the end.
                    let bottom = places
                        .iter()
                        .map(|place| place.bottom())
                        .fold(0.0, f32::max);
                    let right = places
                        .iter()
                        .filter(|place| place.bottom() >= bottom - 0.01)
                        .map(|place| place.right())
                        .fold(0.0, f32::max);
                    assert!((right - room).abs() < 0.01, "{style:?} {room} {count}");
                }
            }
        }
        assert_eq!(shortcut_columns(MixStyle::Card, 810.0, 4), 2);
    }
}
