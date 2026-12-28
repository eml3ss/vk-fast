use super::*;

const FRAME: f64 = 1.0 / 120.0;
/// Longer than the tags take to their places.
const WAY: usize = 50;
/// The rows of the narrowest sidebar.
const WIDTH: f32 = 202.0;

struct Row {
    ctx: egui::Context,
    tags: Tags,
    filter: Option<LibraryFilter>,
    own: bool,
    time: f64,
}

impl Row {
    fn new() -> Self {
        let ctx = egui::Context::default();
        theme::install(&ctx);
        let mut row = Self {
            ctx,
            tags: Tags::default(),
            filter: None,
            own: false,
            time: 1.0,
        };
        row.frame(Vec::new());
        row.frame(Vec::new());
        row
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        self.time += FRAME;
        let mut output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(WIDTH, 100.0),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                self.tags.show(
                    ui,
                    Language::Russian,
                    Present {
                        playlists: true,
                        albums: true,
                        artists: true,
                        own: true,
                    },
                    &mut self.filter,
                    &mut self.own,
                );
            },
        );
        output.textures_delta.clear();
        output
    }

    fn click(&mut self, x: f32) {
        let pos = egui::pos2(x, HEIGHT * 0.5);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame(vec![egui::Event::PointerMoved(pos), button(true)]);
        self.frame(vec![button(false)]);
    }

    /// The tags in every frame until they stand, checked to go straight to
    /// their places.
    fn settle(&mut self) -> [Pill; 5] {
        let mut seen = vec![self.tags.now];
        for _ in 0..WAY {
            self.frame(Vec::new());
            seen.push(self.tags.now);
        }
        let last = seen[WAY];
        assert_eq!(seen[WAY - 1], last, "they stand");
        for index in 0..TAGS.len() {
            for of in [
                |pill: &Pill| pill.x,
                |pill: &Pill| pill.x + pill.width,
                |pill: &Pill| pill.shown * 100.0,
                |pill: &Pill| pill.picked * 100.0,
            ] {
                let path: Vec<f32> = seen.iter().map(|pills| of(&pills[index])).collect();
                let way = path[WAY] - path[0];
                for pair in path.windows(2) {
                    let step = pair[1] - pair[0];
                    assert!(
                        step * way.signum() > -0.01 && step.abs() <= way.abs() * 0.08 + 0.01,
                        "{:?}: {step} on its way of {way}",
                        TAGS[index]
                    );
                }
            }
        }
        last
    }
}

const ARTISTS: usize = 3;

#[test]
fn by_you_comes_out_from_under_playlists_and_joins_them_when_picked() {
    let mut row = Row::new();
    let all = row.tags.now;
    assert_eq!(all.map(|pill| pill.shown), [0.0, 1.0, 1.0, 1.0, 0.0]);
    row.click(20.0);
    assert_eq!(row.filter, Some(LibraryFilter::Playlists));
    assert_eq!(row.tags.now, all, "the frame of the click stands");
    let playlists = row.settle();
    assert_eq!(playlists.map(|pill| pill.shown), [1.0, 1.0, 0.0, 0.0, 1.0]);
    assert_eq!(playlists[PLAYLISTS].x, HEIGHT + GAP);
    let end = |pill: Pill| pill.x + pill.width;
    assert_eq!(playlists[OWN].x, end(playlists[PLAYLISTS]) + GAP);

    row.click(playlists[OWN].x + 20.0);
    assert!(row.own);
    let joined = row.settle();
    assert_eq!(joined[PLAYLISTS], playlists[PLAYLISTS]);
    assert_eq!(joined[OWN].picked, 1.0);
    assert_eq!(joined[OWN].x, end(joined[PLAYLISTS]) - UNDER, "no gap");
    assert_eq!(
        joined[OWN].x + joined[OWN].text,
        end(joined[PLAYLISTS]) + JOINED_PADDING,
        "its text is not covered"
    );
    // It is drawn under the tag it joins, in a colour of its own.
    let output = row.frame(Vec::new());
    let pills: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|clipped| match &clipped.shape {
            egui::Shape::Rect(rect) if rect.rect.height() == HEIGHT => {
                Some((rect.rect.left(), rect.fill))
            }
            _ => None,
        })
        .collect();
    let at = |x: f32| pills.iter().position(|pill| (pill.0 - x).abs() < 0.1);
    let (own, over) = (at(joined[OWN].x).unwrap(), at(joined[PLAYLISTS].x).unwrap());
    assert!(own < over);
    assert!(pills[own].1 != pills[over].1 && pills[over].1 == theme::accent());

    // Picked again it lets go, and the reset button takes all of it back.
    row.click(joined[OWN].x + joined[OWN].text + 10.0);
    assert!(!row.own);
    assert_eq!(row.settle(), playlists);
    row.click(HEIGHT * 0.5);
    assert_eq!(row.filter, None);
    let back = row.settle();
    for index in [PLAYLISTS, 2, ARTISTS] {
        assert_eq!(back[index], all[index]);
    }
    assert_eq!((back[RESET].shown, back[OWN].shown), (0.0, 0.0));
}

#[test]
fn a_tag_picked_in_a_row_slid_aside_goes_straight_to_its_place() {
    let mut row = Row::new();
    let wide = row.tags.now[ARTISTS];
    assert!(wide.x + wide.width > WIDTH, "the row does not fit");
    // The arrow at its end.
    row.frame(vec![egui::Event::PointerMoved(egui::pos2(100.0, 14.0))]);
    row.click(WIDTH - 20.0);
    for _ in 0..WAY {
        row.frame(Vec::new());
    }
    let aside = row.tags.now[ARTISTS];
    assert!((aside.x + aside.width - WIDTH).abs() < 0.6, "{aside:?}");
    row.click(aside.x + 30.0);
    assert_eq!(row.filter, Some(LibraryFilter::Artists));
    // `settle` checks that it never turns back on its way.
    let artists = row.settle();
    assert_eq!(artists[ARTISTS].x, HEIGHT + GAP);
}

#[test]
fn a_pick_midway_turns_the_tags_from_where_they_are() {
    let mut row = Row::new();
    row.click(20.0);
    for _ in 0..12 {
        row.frame(Vec::new());
    }
    let midway = row.tags.now;
    assert!(midway[PLAYLISTS].x > 0.0 && midway[PLAYLISTS].x < HEIGHT + GAP);
    row.filter = None;
    row.frame(Vec::new());
    assert_eq!(row.tags.now, midway);
    let back = row.settle();
    assert_eq!(back[PLAYLISTS].x, 0.0);
    assert_eq!(back[OWN].shown, 0.0);
    // Shown again after another sidebar, they stand at once.
    row.filter = Some(LibraryFilter::Albums);
    row.time += FRAME;
    let input = egui::RawInput {
        time: Some(row.time),
        ..Default::default()
    };
    let mut output = row.ctx.run_ui(input, |_| {});
    output.textures_delta.clear();
    row.frame(Vec::new());
    assert_eq!(row.tags.now[2].x, HEIGHT + GAP);
}
