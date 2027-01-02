use super::*;
use crate::audio::play_order::RepeatMode;
use std::{io::Write, sync::atomic::AtomicUsize};

struct Side {
    remote: Remote,
    woken: Arc<AtomicUsize>,
    _folder: Option<tempfile::TempDir>,
}

fn start(name: &str, kind: Kind, file: &Path) -> Side {
    let woken = Arc::new(AtomicUsize::new(0));
    let counted = woken.clone();
    Side {
        remote: Remote::start(name, kind, file, move || {
            counted.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap(),
        woken,
        _folder: None,
    }
}

fn side(name: &str, kind: Kind) -> Side {
    let folder = tempfile::tempdir().unwrap();
    let mut side = start(name, kind, &folder.path().join("devices.json"));
    side._folder = Some(folder);
    side
}

fn at(side: &Side) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, side.remote.port())
}

#[track_caller]
fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(15), "never: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// The only other device `side` knows.
fn other(side: &Side) -> Option<Peer> {
    let mut peers = side.remote.peers();
    assert!(peers.len() < 2, "{peers:?}");
    peers.pop()
}

fn shown_code(side: &Side) -> Option<String> {
    match other(side)?.pairing? {
        Pairing::Code { code, .. } => Some(code),
        Pairing::Waiting => None,
    }
}

fn meet(a: &Side, b: &Side) {
    a.remote.found(Some(b.remote.id()), at(b));
    until("they meet", || {
        [a, b]
            .iter()
            .all(|side| other(side).is_some_and(|peer| peer.online))
    });
}

fn pair(a: &Side, b: &Side) {
    until("both show a code", || {
        // Called by each other at once, they may have just changed the link:
        // what was asked over the old one is asked again. Else does nothing.
        a.remote.pair(b.remote.id());
        shown_code(a).is_some() && shown_code(a) == shown_code(b)
    });
    a.remote.confirm(b.remote.id());
    b.remote.confirm(a.remote.id());
    until("they are paired", || {
        [a, b]
            .iter()
            .all(|side| side.remote.linked() && other(side).unwrap().paired)
    });
}

fn playing(title: &str) -> Now {
    Now {
        track: Some(Track {
            id: title.to_lowercase(),
            key: Some((-71, 5)),
            title: title.into(),
            artist: "Band".into(),
            cover_url: Some("https://images.example.test/cover.jpg".into()),
            duration: 200,
        }),
        playing: true,
        position: 30.0,
        volume: Some(0.5),
        shuffle: false,
        repeat: RepeatMode::Off,
    }
}

fn title(side: &Side) -> Option<String> {
    Some(other(side)?.now?.track?.title)
}

#[test]
fn paired_devices_see_what_plays_and_do_what_they_are_asked() {
    let computer = side("Computer", Kind::Computer);
    let phone = side("Phone", Kind::Phone);
    computer.remote.publish(playing("First"));
    meet(&phone, &computer);
    let seen = other(&phone).unwrap();
    assert_eq!(
        (seen.name.as_str(), seen.kind),
        ("Computer", Kind::Computer)
    );
    // Not paired yet: nothing is told and nothing is done.
    assert!(!seen.paired && seen.now.is_none() && !phone.remote.linked());
    phone.remote.send(computer.remote.id(), Command::Pause);

    pair(&phone, &computer);
    until("the track is seen", || {
        title(&phone).as_deref() == Some("First")
    });
    let now = other(&phone).unwrap().now.unwrap();
    assert!((30.0..40.0).contains(&now.position) && now.playing);
    thread::sleep(Duration::from_millis(60));
    assert!(other(&phone).unwrap().now.unwrap().position > now.position);

    let woken = computer.woken.load(Ordering::Relaxed);
    let asked = [
        Command::Next,
        Command::Seek {
            track: "first".into(),
            position: 12.5,
        },
        Command::Volume(0.25),
        Command::Repeat(RepeatMode::One),
    ];
    for command in asked.clone() {
        phone.remote.send(computer.remote.id(), command);
    }
    let mut done = Vec::new();
    while done.len() < asked.len() {
        done.extend(taken(&computer, &phone));
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(format!("{done:?}"), format!("{asked:?}"));
    assert!(computer.woken.load(Ordering::Relaxed) > woken);

    // And the other way round.
    phone.remote.publish(playing("Second"));
    until("the phone is seen", || {
        title(&computer).as_deref() == Some("Second")
    });
    computer.remote.send(phone.remote.id(), Command::Pause);
    until("the phone is asked", || {
        matches!(taken(&phone, &computer)[..], [Command::Pause])
    });
}

/// What `from` asked `side` to do.
fn taken(side: &Side, from: &Side) -> Vec<Command> {
    let asked = side.remote.take_commands();
    assert!(asked.iter().all(|asked| asked.from == from.remote.id()));
    asked.into_iter().map(|asked| asked.command).collect()
}

fn song(id: i64) -> crate::model::Track {
    serde_json::from_value(serde_json::json!({
        "id": id, "owner_id": -71, "artist": "Band", "title": format!("Song {id}"),
        "duration": 120, "url": "https://cs.example.test/private.mp3",
        "album": {"id": 3, "owner_id": -71, "title": "Album", "access_key": "synthetic-key"},
    }))
    .unwrap()
}

/// Far longer than a frame of the link, and than what is taken.
#[test]
fn a_long_list_goes_whole_and_without_anything_secret() {
    let (computer, phone) = (side("Computer", Kind::Computer), side("Phone", Kind::Phone));
    meet(&phone, &computer);
    pair(&phone, &computer);
    let mut tracks: Vec<_> = (1..=LIST as i64).map(song).collect();
    for track in &mut tracks {
        track.title = "Long title ".repeat(20);
    }
    // A file of the computer's own stays there.
    tracks.push(crate::model::Track {
        owner_id: 0,
        id: -5,
        ..song(1)
    });
    let list = List {
        tracks,
        position: 30.5,
        playing: true,
    };
    computer
        .remote
        .send(phone.remote.id(), Command::Start(list));
    computer.remote.send(phone.remote.id(), Command::Tell);
    let mut got = Vec::new();
    while got.len() < 2 {
        got.extend(taken(&phone, &computer));
        thread::sleep(Duration::from_millis(5));
    }
    let [Command::Start(list), Command::Tell] = &got[..] else {
        panic!("{got:?}")
    };
    assert!(list.playing && list.position == 30.5);
    let ids: Vec<_> = list.tracks.iter().map(|track| track.id).collect();
    assert_eq!(ids, (1..=LIST as i64).collect::<Vec<_>>());
    for track in &list.tracks {
        assert_eq!(track.url, None);
        assert_eq!(track.album.as_ref().unwrap().access_key, None);
    }
    // Nothing to play is no list.
    computer.remote.send(
        phone.remote.id(),
        Command::Start(List {
            tracks: Vec::new(),
            position: 0.0,
            playing: true,
        }),
    );
    computer.remote.send(phone.remote.id(), Command::Next);
    until("the next one comes", || {
        matches!(taken(&phone, &computer)[..], [Command::Next])
    });
}

#[test]
fn only_changes_and_seeks_are_told() {
    let (a, b) = (side("A", Kind::Computer), side("B", Kind::Phone));
    meet(&a, &b);
    pair(&a, &b);
    a.remote.publish(playing("One"));
    until("it is seen", || title(&b).is_some());
    let told = || a.remote.inner.state().now.as_ref().unwrap().1;
    let first = told();
    // The seconds that pass are no news.
    a.remote.publish(playing("One"));
    assert_eq!(told(), first);
    a.remote.publish(Now {
        position: 90.0,
        ..playing("One")
    });
    assert!(told() > first);
    until("the seek is seen", || {
        other(&b).unwrap().now.unwrap().position >= 90.0
    });
    a.remote.publish(Now {
        playing: false,
        position: 90.5,
        ..playing("One")
    });
    until("the pause is seen", || {
        let now = other(&b).unwrap().now.unwrap();
        !now.playing && now.position == 90.5
    });
}

#[test]
fn a_refused_device_stays_a_stranger_and_cannot_ask_again_at_once() {
    let (a, b) = (side("A", Kind::Computer), side("B", Kind::Phone));
    meet(&a, &b);
    a.remote.pair(b.remote.id());
    until("the code is shown", || {
        shown_code(&a).is_some() && shown_code(&b).is_some()
    });
    // One side alone decides nothing.
    a.remote.confirm(b.remote.id());
    assert!(!other(&a).unwrap().paired);
    b.remote.refuse(a.remote.id());
    until("it is over", || other(&a).unwrap().pairing.is_none());
    assert!(other(&b).unwrap().pairing.is_none());
    a.remote.pair(b.remote.id());
    until("it is refused", || other(&a).unwrap().pairing.is_none());
    assert!(other(&b).unwrap().pairing.is_none());
    assert!(!a.remote.linked() && !b.remote.linked());
}

#[test]
fn both_asking_at_once_see_one_code() {
    let (a, b) = (side("A", Kind::Computer), side("B", Kind::Phone));
    meet(&a, &b);
    a.remote.pair(b.remote.id());
    b.remote.pair(a.remote.id());
    until("one code", || {
        shown_code(&a).is_some() && shown_code(&a) == shown_code(&b)
    });
    b.remote.confirm(a.remote.id());
    a.remote.confirm(b.remote.id());
    until("paired", || a.remote.linked() && b.remote.linked());
}

#[test]
fn paired_devices_find_each_other_again_until_one_forgets() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("devices.json");
    let b = side("B", Kind::Phone);
    let a = start("A", Kind::Computer, &file);
    meet(&a, &b);
    pair(&a, &b);
    until("it is saved", || {
        devices::load(&file).is_ok_and(|book| {
            book.devices
                .iter()
                .any(|device| device.address == Some(at(&b)))
        })
    });
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let id = a.remote.id().to_owned();
    drop(a);
    until("it is gone", || !b.remote.linked());
    let gone = other(&b).unwrap();
    assert!(gone.paired && !gone.online && gone.now.is_none());

    // Started again, it calls by itself and is known.
    let a = start("A, renamed", Kind::Computer, &file);
    assert_eq!(a.remote.id(), id);
    until("linked again", || a.remote.linked() && b.remote.linked());
    assert_eq!(other(&b).unwrap().name, "A, renamed");

    b.remote.forget(a.remote.id());
    until("both forget", || {
        !a.remote.linked() && !other(&a).unwrap().paired && !other(&b).unwrap().paired
    });
    until("the file forgets", || {
        devices::load(&file).is_ok_and(|book| book.devices.is_empty())
    });
}

/// It waited ever longer, up to five minutes: an opened phone saw it only once
/// the list of devices was opened here too.
#[test]
fn a_computer_calls_a_paired_device_every_second_however_long_it_is_away() {
    let (computer, phone) = (side("Desk", Kind::Computer), side("Phone", Kind::Phone));
    meet(&computer, &phone);
    pair(&computer, &phone);
    for (caller, other, steady) in [(&computer, &phone, true), (&phone, &computer, false)] {
        let (inner, address) = (&caller.remote.inner, at(other));
        let wait_after = |call, times| {
            for _ in 0..times {
                inner.dialed(address, call);
            }
            let next = inner.state().places[&address].next;
            next.saturating_duration_since(Instant::now())
        };
        if steady {
            assert!(wait_after(Call::Nobody, 30) <= CALL);
            assert!(wait_after(Call::Linked, 1) <= CALL);
            // It is there, and does not talk.
            assert!(wait_after(Call::Refused, 30) > AGAIN);
        } else {
            assert!(wait_after(Call::Nobody, 30) > AGAIN * 10);
        }
    }
}

#[test]
fn calling_each_other_at_once_leaves_one_link() {
    let (a, b) = (side("A", Kind::Computer), side("B", Kind::Phone));
    a.remote.found(Some(b.remote.id()), at(&b));
    b.remote.found(Some(a.remote.id()), at(&a));
    let linked = |side: &Side| other(side).is_some_and(|peer| peer.online);
    until("they meet", || linked(&a) && linked(&b));
    // And it holds: the same one on both sides.
    pair(&a, &b);
    a.remote.publish(playing("One"));
    until("it is seen", || title(&b).is_some());
}

#[test]
fn a_device_never_links_with_itself_and_noise_opens_nothing() {
    let a = side("A", Kind::Computer);
    a.remote.found(None, at(&a));
    let mut stream = TcpStream::connect(at(&a)).unwrap();
    stream.write_all(&[0, 32]).unwrap();
    stream.write_all(&[7; 32]).unwrap();
    until("the calls are over", || {
        a.remote.inner.state().places.is_empty()
            && a.remote.inner.opening.load(Ordering::Acquire) <= 1
    });
    assert!(a.remote.peers().is_empty());
    // An address of another network is not called at all.
    a.remote
        .found(None, SocketAddrV4::new(Ipv4Addr::new(8, 8, 8, 8), 80));
    assert!(a.remote.inner.state().places.is_empty());
}

#[test]
fn ending_does_not_wait_for_anybody() {
    let (a, b) = (side("A", Kind::Computer), side("B", Kind::Phone));
    meet(&a, &b);
    let start = Instant::now();
    drop(a);
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[test]
fn what_comes_from_a_device_is_kept_within_bounds() {
    let mut now = playing("One");
    now.position = -4.0;
    now.volume = Some(7.0);
    let track = now.track.as_mut().unwrap();
    track.title = "a\n".repeat(900);
    track.cover_url = Some("file:///etc/passwd".into());
    let checked = now.clone().checked().unwrap();
    assert_eq!((checked.position, checked.volume), (0.0, Some(1.0)));
    let track = checked.track.unwrap();
    assert_eq!(track.title, "a".repeat(300));
    assert_eq!(track.cover_url, None);
    now.position = f64::NAN;
    assert!(now.checked().is_none());
    assert!(Command::Volume(f32::NAN).checked().is_none());
    // A message of a later version is passed over, a new kind is no mistake.
    assert!(serde_json::from_str::<Message>(r#"{"type":"dance"}"#).is_err());
    assert_eq!(
        serde_json::from_str::<Kind>(r#""watch""#).unwrap(),
        Kind::Other
    );
}

/// Somebody in between cannot make both codes the same by what he sends: each
/// depends on its own link and on a number promised before.
#[test]
fn a_code_belongs_to_one_link_and_both_numbers() {
    let (asked, answered) = ([1; 32], [2; 32]);
    let own = code(b"link", &asked, &answered);
    assert_eq!(own.len(), 6);
    assert_eq!(own, code(b"link", &asked, &answered));
    assert_ne!(own, code(b"other link", &asked, &answered));
    assert_ne!(own, code(b"link", &answered, &asked));
    assert_ne!(promise(b"link", &asked), promise(b"link", &answered));
    assert_ne!(promise(b"link", &asked), promise(b"other link", &asked));
    assert_eq!(number(&text(&asked)), Some(asked));
    assert_eq!(number("zz"), None);
}
