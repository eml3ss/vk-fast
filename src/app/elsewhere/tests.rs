use super::*;
use crate::app::{
    remote_app::tests::{linked, pair, until},
    tests::{account_ui_click, account_ui_frame, account_ui_shapes, account_ui_text_rect},
    track_sort::Column,
};
use vk_fast_core::remote::{Asked, Remote};

const SIZE: egui::Vec2 = egui::vec2(1200.0, 900.0);

fn song(id: i64) -> Track {
    let mut track = demo_tracks().remove(0);
    (track.owner_id, track.id, track.duration) = (-71, id, 200);
    track.title = format!("Song {id}");
    (track.artists, track.album) = (Vec::new(), None);
    track.cover_url = None;
    track.unavailable = None;
    track
}

fn songs(ids: std::ops::RangeInclusive<i64>) -> Vec<Track> {
    ids.map(song).collect()
}

/// The application and a phone paired with it, which does what it is asked
/// the way another application does.
struct Pair {
    ctx: egui::Context,
    app: MusicApp,
    phone: Remote,
    /// What the phone plays and has after it.
    queue: Vec<Track>,
    at: usize,
    playing: bool,
    position: f64,
    repeat: RepeatMode,
    asked: Vec<Command>,
    _folder: tempfile::TempDir,
}

impl Pair {
    fn new() -> Self {
        let ctx = egui::Context::default();
        let folder = tempfile::tempdir().unwrap();
        let (mut app, phone) = linked(&ctx, folder.path());
        pair(&mut app, &phone);
        app.double_click_to_play = false;
        app.play_order = PlaybackOrder::default();
        app.mix_after_queue = false;
        app.library.exhausted = true;
        let mut pair = Self {
            ctx,
            app,
            phone,
            queue: Vec::new(),
            at: 0,
            playing: false,
            position: 0.0,
            repeat: RepeatMode::Off,
            asked: Vec::new(),
            _folder: folder,
        };
        pair.publish();
        pair.settle();
        pair
    }

    fn computer(&self) -> String {
        self.app.remote.service.as_ref().unwrap().id().to_owned()
    }

    fn publish(&self) {
        let track = self.queue.get(self.at);
        self.phone.publish(Now {
            track: track.map(|track| RemoteTrack {
                id: format!("{}_{}", track.owner_id, track.id),
                key: Some(track.key()),
                title: track.title.clone(),
                artist: track.artist.clone(),
                cover_url: None,
                duration: track.duration,
            }),
            playing: self.playing,
            position: self.position,
            volume: Some(0.5),
            shuffle: false,
            repeat: self.repeat,
        });
    }

    fn obey(&mut self) {
        for Asked { from, command } in self.phone.take_commands() {
            assert_eq!(from, self.computer());
            match command.clone() {
                Command::Start(list) => {
                    (self.queue, self.at) = (list.tracks, 0);
                    (self.position, self.playing) = (list.position, list.playing);
                }
                Command::Upcoming(tracks) => {
                    self.queue.truncate(self.at + 1);
                    self.queue.extend(tracks);
                }
                Command::Play => self.playing = true,
                Command::Pause => self.playing = false,
                Command::Seek { position, .. } => self.position = position,
                Command::Repeat(repeat) => self.repeat = repeat,
                Command::Next => self.at += 1,
                Command::Tell => self.phone.send(
                    &from,
                    Command::Told(List {
                        tracks: self.queue[self.at..].to_vec(),
                        position: self.position,
                        playing: self.playing,
                    }),
                ),
                _ => {}
            }
            self.asked.push(command);
            self.publish();
        }
    }

    /// What the application does between frames.
    fn step(&mut self) {
        self.app.poll_remote(&self.ctx);
        self.app.tell_elsewhere();
        self.app.publish_remote();
        self.obey();
    }

    /// Until both sides have said everything.
    fn settle(&mut self) {
        for _ in 0..40 {
            self.step();
            thread::sleep(Duration::from_millis(3));
        }
    }

    fn go(&mut self) {
        let phone = self.phone.id().to_owned();
        self.app.choose_device(&self.ctx, Some(phone));
        self.settle();
    }

    fn play_here(&mut self, tracks: Vec<Track>) {
        self.app
            .start_queue_from(&self.ctx, tracks, "recent".into());
        assert!(self.app.shows_pause());
    }

    /// The phone goes on by itself.
    fn goes_on(&mut self, by: isize) {
        self.at = self.at.checked_add_signed(by).unwrap();
        self.position = 0.0;
        self.publish();
        self.settle();
    }

    /// Both play the same, and the phone has all that follows here.
    #[track_caller]
    fn agree(&self, playing: i64) {
        assert_eq!(self.app.playing.as_ref().unwrap().id, playing);
        assert_eq!(self.queue[self.at].id, playing);
        let there: Vec<_> = self.queue[self.at + 1..].iter().map(Track::key).collect();
        assert_eq!(there, self.app.following_keys());
    }

    fn count(&self, of: impl Fn(&Command) -> bool) -> usize {
        self.asked.iter().filter(|command| of(command)).count()
    }
}

fn starts(command: &Command) -> bool {
    matches!(command, Command::Start(_))
}

#[test]
fn the_music_goes_to_the_chosen_device_and_back() {
    let mut pair = Pair::new();
    pair.play_here(songs(1..=5));
    pair.app.resume_position = Some(42.0);
    pair.go();
    pair.agree(1);
    assert!(pair.playing && (pair.position - 42.0).abs() < 1.0);
    assert_eq!(pair.count(starts), 1);
    // Nothing sounds here, and nothing is looked up for it.
    assert!(pair.app.playback_pending.is_none() && pair.app.resume_position.is_none());
    assert_eq!(pair.app.player.snapshot().state, PlaybackState::Stopped);
    assert!(pair.app.shows_pause());
    // To others this computer is silent now.
    let computer = pair.phone.peers().remove(0);
    assert!(computer.now.unwrap().track.is_none());

    pair.position = 77.0;
    pair.publish();
    pair.settle();
    pair.app.choose_device(&pair.ctx, None);
    pair.settle();
    assert!(!pair.app.plays_elsewhere() && !pair.playing);
    assert!(pair.app.shows_pause());
    assert_eq!(pair.app.playing.as_ref().unwrap().id, 1);
    let position = pair.app.playback_snapshot().position;
    assert!((77.0..80.0).contains(&position), "{position}");
}

#[test]
fn what_is_pressed_here_plays_there() {
    let mut pair = Pair::new();
    pair.go();
    assert!(pair.app.plays_elsewhere() && pair.app.playing.is_none());
    pair.play_here(songs(1..=5));
    // Shown at once, before the device has answered.
    assert_eq!(pair.app.playback_snapshot().state, PlaybackState::Loading);
    pair.settle();
    pair.agree(1);

    pair.app.next_track(&pair.ctx);
    pair.settle();
    pair.agree(2);
    pair.app.toggle_playback(&pair.ctx);
    assert_eq!(pair.app.playback_snapshot().state, PlaybackState::Paused);
    pair.settle();
    assert!(!pair.playing);
    pair.app.toggle_playback(&pair.ctx);
    pair.settle();
    assert!(pair.playing);
    pair.app.commit_playback_seek(120.0);
    assert!((pair.app.playback_snapshot().position - 120.0).abs() < 1.0);
    pair.settle();
    assert_eq!(pair.position, 120.0);
    pair.app.previous_track(&pair.ctx);
    pair.settle();
    // Over three seconds in, it begins anew, as here.
    pair.agree(2);
    assert_eq!(pair.position, 0.0);
    pair.app.previous_track(&pair.ctx);
    pair.settle();
    pair.agree(1);

    let own = pair.app.player.snapshot().volume;
    pair.app.set_volume(0.25);
    assert_eq!(pair.app.playback_snapshot().volume, 0.25);
    pair.settle();
    assert_eq!(
        pair.count(|ask| matches!(ask, Command::Volume(volume) if *volume == 0.25)),
        1
    );
    assert_eq!(pair.app.player.snapshot().volume, own);
    assert!(pair.app.volume_save_at.is_none());
}

#[test]
fn the_queue_here_follows_the_device() {
    let mut pair = Pair::new();
    pair.go();
    pair.play_here(songs(1..=8));
    pair.settle();
    let told = pair.asked.len();
    for id in 2..=4 {
        pair.goes_on(1);
        pair.agree(id);
    }
    // Somebody went back on the phone.
    pair.goes_on(-1);
    pair.agree(3);
    pair.goes_on(1);
    pair.agree(4);
    // And past two tracks at once.
    pair.goes_on(2);
    pair.agree(6);
    assert_eq!(pair.asked.len(), told, "{:?}", &pair.asked[told..]);

    // A change of the queue here reaches it without a break in the track.
    pair.app.toggle_shuffle();
    pair.app.toggle_shuffle();
    let key = (-71, 90);
    pair.app.queued_tracks.insert(key, song(90));
    pair.app.play_order.enqueue(key);
    pair.settle();
    assert_eq!(pair.queue[pair.at + 1].id, 90);
    pair.agree(6);
    assert_eq!(pair.count(starts), 1);
    pair.goes_on(1);
    pair.agree(90);
    assert!(pair.app.play_order.queued().is_empty());
}

#[test]
fn a_long_queue_is_told_in_parts() {
    let mut pair = Pair::new();
    pair.go();
    pair.play_here(songs(1..=600));
    pair.settle();
    assert_eq!(pair.queue.len(), LIST);
    pair.goes_on(100);
    assert_eq!(pair.app.playing.as_ref().unwrap().id, 101);
    assert_eq!(pair.queue.len(), LIST, "there is enough there");
    pair.goes_on(60);
    pair.agree(161);
    assert_eq!(pair.queue.last().unwrap().id, 161 + LIST as i64 - 1);
    assert_eq!(pair.count(starts), 1);
}

#[test]
fn shuffle_and_repeat_are_kept_for_the_device() {
    let mut pair = Pair::new();
    pair.go();
    pair.app.toggle_shuffle();
    pair.play_here(songs(1..=30));
    pair.settle();
    let mut ids: Vec<_> = pair.queue.iter().map(|track| track.id).collect();
    assert_ne!(ids, (1..=30).collect::<Vec<_>>());
    ids.sort_unstable();
    assert_eq!(ids, (1..=30).collect::<Vec<_>>());
    pair.app.play_order.set_repeat(RepeatMode::One);
    pair.settle();
    assert_eq!(pair.repeat, RepeatMode::One);
    assert_eq!(pair.queue.len(), 30, "the queue is still there");
    // Changed on the phone, a little later.
    pair.app.remote.elsewhere.as_mut().unwrap().repeat.1 = None;
    pair.repeat = RepeatMode::Off;
    pair.publish();
    pair.settle();
    assert_eq!(pair.app.play_order.repeat(), RepeatMode::Off);
    assert_eq!(pair.repeat, RepeatMode::Off);
}

#[test]
fn a_device_that_plays_keeps_its_music_when_chosen() {
    let mut pair = Pair::new();
    pair.queue = songs(11..=15);
    pair.playing = true;
    pair.publish();
    pair.settle();
    pair.app.play_order.set_shuffle(true, &[], None);
    pair.go();
    assert_eq!(pair.count(starts), 0);
    pair.agree(11);
    assert!(pair.app.shows_pause());
    pair.app.next_track(&pair.ctx);
    pair.settle();
    pair.agree(12);

    // The phone's user opens something else there.
    (pair.queue, pair.at) = (songs(21..=23), 0);
    pair.publish();
    pair.settle();
    pair.agree(21);
    // A file of its own is only shown, and its buttons still work.
    pair.queue = songs(31..=33);
    pair.queue[0].owner_id = 0;
    pair.queue[0].id = -31;
    pair.publish();
    pair.settle();
    let shown = pair.app.playing.clone().unwrap();
    assert_eq!(shown.title, "Song 31");
    assert!(crate::audio::local_music::is_local(&shown));
    pair.app.next_track(&pair.ctx);
    pair.settle();
    pair.agree(32);
}

#[test]
fn another_device_gives_this_computer_music() {
    let mut pair = Pair::new();
    let computer = pair.computer();
    pair.app.play_order.set_shuffle(true, &[], None);
    let give = |pair: &Pair, playing| {
        pair.phone.send(
            &computer,
            Command::Start(List {
                tracks: songs(1..=6),
                position: 33.0,
                playing,
            }),
        );
    };
    give(&pair, true);
    pair.settle();
    assert_eq!(pair.app.playing.as_ref().unwrap().id, 1);
    assert!(pair.app.shows_pause() && !pair.app.play_order.shuffle());
    assert_eq!(pair.app.resume_position, Some(33.0));
    let order =
        |app: &MusicApp| -> Vec<_> { app.following_keys().into_iter().map(|key| key.1).collect() };
    assert_eq!(order(&pair.app), [2, 3, 4, 5, 6]);

    pair.phone.send(&computer, Command::Upcoming(songs(7..=8)));
    pair.settle();
    assert_eq!(pair.app.playing.as_ref().unwrap().id, 1);
    assert!(pair.app.shows_pause());
    assert_eq!(order(&pair.app), [7, 8]);
    // Later in the list, what was before stays there for Previous.
    pair.app.play_track(&pair.ctx, (-71, 7));
    pair.phone.send(&computer, Command::Upcoming(songs(9..=9)));
    pair.settle();
    assert_eq!(order(&pair.app), [9]);
    assert_eq!(pair.app.step_back((-71, 7)), Some((-71, 1)));
    pair.app.play_track(&pair.ctx, (-71, 1));

    pair.phone.send(&computer, Command::Tell);
    let mut told = None;
    until("it is told", || {
        pair.app.poll_remote(&pair.ctx);
        told = pair.phone.take_commands().pop();
        told.is_some()
    });
    let Command::Told(list) = told.unwrap().command else {
        panic!("no list");
    };
    let ids: Vec<_> = list.tracks.iter().map(|track| track.id).collect();
    assert_eq!(ids, [1, 7, 9]);

    give(&pair, false);
    pair.settle();
    assert!(!pair.app.shows_pause());
    assert_eq!(pair.app.playback_snapshot().position, 33.0);
}

/// Each chose the other: the one given music plays it, and nothing goes round.
#[test]
fn music_given_to_a_computer_that_plays_elsewhere_plays_on_it() {
    let mut pair = Pair::new();
    let computer = pair.computer();
    pair.go();
    pair.play_here(songs(1..=3));
    pair.settle();
    let asked = pair.asked.len();
    pair.phone.send(&computer, Command::Next);
    pair.phone.send(&computer, Command::Volume(0.1));
    pair.settle();
    assert_eq!(pair.asked.len(), asked);
    pair.phone.send(
        &computer,
        Command::Start(List {
            tracks: songs(4..=5),
            position: 0.0,
            playing: true,
        }),
    );
    pair.settle();
    assert!(!pair.app.plays_elsewhere());
    assert_eq!(pair.app.playing.as_ref().unwrap().id, 4);
}

#[test]
fn a_lost_or_unpaired_device_leaves_the_music_on_pause_here() {
    for lost in [true, false] {
        let mut pair = Pair::new();
        pair.play_here(songs(1..=3));
        pair.app.resume_position = Some(50.0);
        pair.go();
        let id = pair.phone.id().to_owned();
        if lost {
            drop(std::mem::replace(
                &mut pair.phone,
                Remote::start(
                    "Another",
                    vk_fast_core::remote::Kind::Phone,
                    &pair._folder.path().join("another.json"),
                    || {},
                )
                .unwrap(),
            ));
            until("it is gone", || {
                pair.app.poll_remote(&pair.ctx);
                pair.app.remote.elsewhere.as_ref().unwrap().offline()
            });
            // Given some time to come back; pressing Play meanwhile is no use.
            assert_eq!(pair.app.playback_snapshot().state, PlaybackState::Paused);
            pair.app.remote.elsewhere.as_mut().unwrap().offline = Instant::now().checked_sub(LOST);
        } else {
            pair.app.remote.service.as_ref().unwrap().forget(&id);
        }
        pair.app.poll_remote(&pair.ctx);
        assert!(!pair.app.plays_elsewhere() && !pair.app.shows_pause());
        let position = pair.app.playback_snapshot().position;
        assert!((49.0..53.0).contains(&position), "{position}");
        assert_eq!(pair.app.playing.as_ref().unwrap().id, 1);
    }
}

#[test]
fn files_of_this_computer_are_passed_over_there() {
    let mut pair = Pair::new();
    pair.go();
    let mut tracks = songs(1..=4);
    (tracks[0].owner_id, tracks[0].id) = (0, -1);
    (tracks[2].owner_id, tracks[2].id) = (0, -3);
    pair.play_here(tracks);
    pair.settle();
    pair.agree(2);
    pair.app.next_track(&pair.ctx);
    pair.settle();
    pair.agree(4);
    assert!(pair.app.plays_elsewhere());
}

#[test]
fn the_list_chooses_and_the_pill_names_the_device() {
    let mut pair = Pair::new();
    pair.app.compact_seek_bar = true;
    pair.phone.send(
        &pair.computer(),
        Command::Start(List {
            tracks: songs(1..=3),
            position: 20.0,
            playing: false,
        }),
    );
    pair.settle();
    let mut tick = 0;
    see(&mut pair, &mut tick, "Song 1");
    remote_app::open_list(&pair.ctx);
    see(&mut pair, &mut tick, "This computer");
    let phone = see(&mut pair, &mut tick, "Test phone");
    account_ui_click(&pair.ctx, &mut pair.app, SIZE, &mut tick, phone);
    let pill = see(&mut pair, &mut tick, "Playing on Test phone");
    // Inside the player, which stays as high as it was.
    assert!(pill.y > SIZE.y - 96.0 && pill.x > SIZE.x * 0.7, "{pill:?}");
    pair.settle();
    pair.agree(1);
    // The list is still open: the player has the controls, not the list.
    let own = see(&mut pair, &mut tick, "This computer");
    account_ui_click(&pair.ctx, &mut pair.app, SIZE, &mut tick, own);
    pair.settle();
    assert!(!pair.app.plays_elsewhere());
    assert_eq!(pair.app.resume_position, Some(20.0));
    // The pill opens the list, too.
    remote_app::open_list(&pair.ctx);
    pair.go();
    let pill = see(&mut pair, &mut tick, "Playing on Test phone");
    let output = account_ui_frame(&pair.ctx, &mut pair.app, SIZE, &mut tick, Vec::new());
    assert!(account_ui_text_rect(&output, "This computer").is_none());
    account_ui_click(&pair.ctx, &mut pair.app, SIZE, &mut tick, pill);
    see(&mut pair, &mut tick, "This computer");
}

#[test]
fn the_button_is_lit_only_while_another_device_is_chosen() {
    let mut pair = Pair::new();
    let mut tick = 0;
    // The dots under the buttons that are on.
    let mut lit = |pair: &mut Pair| {
        account_ui_frame(&pair.ctx, &mut pair.app, SIZE, &mut tick, Vec::new());
        let output = account_ui_frame(&pair.ctx, &mut pair.app, SIZE, &mut tick, Vec::new());
        let dot = |shape: &&egui::Shape| {
            matches!(shape, egui::Shape::Circle(dot)
                if dot.radius == 1.5 && dot.center.y > SIZE.y - 96.0 && dot.center.x > 800.0)
        };
        account_ui_shapes(&output).into_iter().filter(dot).count()
    };
    let silent = lit(&mut pair);
    (pair.queue, pair.playing) = (songs(1..=2), true);
    pair.publish();
    pair.settle();
    assert!(pair.app.peers()[0].now.as_ref().unwrap().playing);
    assert_eq!(lit(&mut pair), silent);
    pair.go();
    assert_eq!(lit(&mut pair), silent + 1);
}

/// In every window the pill lies in the bar, over none of its parts.
#[test]
fn the_pill_covers_nothing_in_the_player() {
    let mut pair = Pair::new();
    pair.go();
    pair.play_here(songs(1..=1));
    pair.app.workers.clear();
    pair.settle();
    let mut tick = 0;
    for compact in [true, false] {
        pair.app.compact_seek_bar = compact;
        for width in [800.0, 1100.0, 1500.0] {
            let size = egui::vec2(width, 700.0);
            let mut frame = |pair: &mut Pair| {
                account_ui_frame(&pair.ctx, &mut pair.app, size, &mut tick, Vec::new());
                account_ui_frame(&pair.ctx, &mut pair.app, size, &mut tick, Vec::new())
            };
            let output = frame(&mut pair);
            let pill = account_ui_shapes(&output)
                .into_iter()
                .find_map(|shape| match shape {
                    egui::Shape::Rect(rect)
                        if rect.rect.height() == PILL_HEIGHT
                            && rect.fill == theme::accent().gamma_multiply(0.14) =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                });
            let Some(pill) = pill else {
                assert!(!compact && width < 1100.0, "{compact} {width}");
                continue;
            };
            assert!(pill.top() > size.y - 96.0 && pill.bottom() <= size.y - 8.0);
            assert!(pill.right() <= width - 16.0, "{pill:?}");
            // What else is drawn there without it is drawn nowhere near.
            let there = pair.app.remote.elsewhere.take();
            let bare = frame(&mut pair);
            pair.app.remote.elsewhere = there;
            for shape in account_ui_shapes(&bare) {
                let other = shape.visual_bounding_rect();
                let small = other.height() < 60.0 && other.top() > size.y - 96.0;
                assert!(
                    !small || !other.intersects(pill),
                    "{compact} {width}: {pill:?} over {other:?}"
                );
            }
        }
    }
}

/// Draws until `words` are on the screen and stand still.
#[track_caller]
fn see(pair: &mut Pair, tick: &mut u32, words: &str) -> egui::Pos2 {
    let mut before = None;
    for _ in 0..400 {
        pair.step();
        let output = account_ui_frame(&pair.ctx, &mut pair.app, SIZE, tick, Vec::new());
        let at = account_ui_text_rect(&output, words).map(|rect| rect.center());
        if let Some(at) = at.filter(|_| at == before) {
            return at;
        }
        before = at;
        thread::sleep(Duration::from_millis(2));
    }
    panic!("no {words:?}");
}

#[test]
fn a_sort_of_the_open_list_does_not_disturb_the_device() {
    let mut pair = Pair::new();
    pair.go();
    pair.play_here(songs(1..=5));
    pair.settle();
    let asked = pair.asked.len();
    pair.app.set_sort(Column::Title);
    pair.settle();
    assert_eq!(pair.asked.len(), asked);
}
