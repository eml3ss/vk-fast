//! The user's devices control each other over the local network, without a
//! server: each tells the others what it plays and does what they ask.
//!
//! The applications of one network find each other (`search`) and keep an
//! encrypted link (`link`). Until the user pairs two of them, all they learn
//! is each other's name. To pair, both show the same code; from then on they
//! know each other by their keys (`devices`).
//!
//! An application starts `Remote`, tells it what plays (`publish`), does what
//! `take_commands` gives and shows `peers`.
mod devices;
mod link;
mod search;
#[cfg(test)]
mod tests;
mod wire;

pub use wire::{Command, Kind, LIST, List, Now, Track};

use devices::{Book, Device};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use wire::Message;

/// Where devices take links, so that one can be found by knocking. Taken by
/// another program, any other port does for those found by Bonjour.
pub const PORT: u16 = 47_820;

const DIAL: Duration = Duration::from_secs(3);
/// A device that does not answer is tried again after this long, then ever
/// more seldom.
const AGAIN: Duration = Duration::from_secs(5);
const AGAIN_MOST: Duration = Duration::from_secs(300);
/// A computer calls its paired devices that often, however long they are
/// away: a phone that is opened is to be there at once, and its own calls may
/// not get through the computer's firewall. A phone spares its battery.
const CALL: Duration = Duration::from_secs(1);
/// A device not paired is given up after so many tries.
const STRANGER_TRIES: u32 = 3;
const MAX_LINKS: usize = 16;
const MAX_PLACES: usize = 64;
/// Links still shaking hands that others began.
const MAX_OPENING: usize = 8;
const MAX_COMMANDS: usize = 64;
/// How long a code waits for the user.
const PAIRING: Duration = Duration::from_secs(120);
/// After a refusal nobody can ask for that long.
const QUIET: Duration = Duration::from_secs(60);
/// Two devices may call each other at the same moment: of links made within
/// this time both keep the same one, later the new one wins.
const SAME_MOMENT: Duration = Duration::from_secs(3);
/// A position this far from where it should be by now is a seek.
const SEEK: f64 = 1.5;
/// How often the network may be knocked at.
const SWEEP: Duration = Duration::from_secs(10);

/// Another device of this network, or a paired one wherever it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    /// Names it in the calls of `Remote`.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// It may be controlled, and may control this one.
    pub paired: bool,
    pub online: bool,
    pub pairing: Option<Pairing>,
    /// What it plays, with the position it has by now. Only of a paired one.
    pub now: Option<Now>,
}

/// What a paired device asks this one to do.
#[derive(Clone, Debug)]
pub struct Asked {
    /// The device, as `Peer::id`.
    pub from: String,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pairing {
    /// The two agree on a code; takes a moment.
    Waiting,
    /// Shown on both devices: the user says whether it is the same.
    Code {
        /// Six digits.
        code: String,
        /// The other device began it.
        theirs: bool,
        /// Said to be the same here; the other device is waited for.
        confirmed: bool,
    },
}

/// A pairing under way.
enum Stage {
    Asked {
        number: [u8; 32],
    },
    Answered {
        promise: String,
        number: [u8; 32],
    },
    Code {
        code: String,
        theirs: bool,
        here: bool,
        there: bool,
    },
}

enum Out {
    Say(Message),
    /// What plays here, as it is when its turn comes.
    State,
}

struct Live {
    serial: u64,
    key: Vec<u8>,
    hash: Vec<u8>,
    /// `None` until it has said hello: not shown before.
    hello: Option<(String, Kind)>,
    /// The other side counts this one as paired.
    paired_there: bool,
    dialed: bool,
    since: Instant,
    out: SyncSender<Out>,
    /// A state waits to be sent already.
    state_due: Arc<AtomicBool>,
    stream: TcpStream,
    now: Option<(Now, Instant)>,
    stage: Option<(Stage, Instant)>,
}

impl Live {
    fn say(&self, message: Message) {
        self.put(Out::Say(message));
    }

    fn put(&self, out: Out) {
        // A device that takes nothing any more is gone.
        if self.out.try_send(out).is_err() {
            let _ = self.stream.shutdown(Shutdown::Both);
        }
    }

    fn tell_state(&self) {
        if !self.state_due.swap(true, Ordering::AcqRel) {
            self.put(Out::State);
        }
    }
}

/// How a call ended.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Nobody,
    /// Somebody is there, but there was no link.
    Refused,
    /// There was one; it has ended by now.
    Linked,
}

/// An address where a device is, or may be.
struct Place {
    id: Option<String>,
    next: Instant,
    wait: Duration,
    failed: u32,
    busy: bool,
}

struct State {
    name: String,
    book: Book,
    /// The book differs from its file.
    unsaved: bool,
    links: HashMap<String, Live>,
    places: HashMap<SocketAddrV4, Place>,
    serial: u64,
    now: Option<(Now, Instant)>,
    commands: Vec<Asked>,
    quiet_until: Option<Instant>,
    swept: Option<Instant>,
    /// The network is to be knocked at.
    sweep: bool,
}

struct Inner {
    id: String,
    kind: Kind,
    port: u16,
    file: PathBuf,
    state: Mutex<State>,
    /// For the thread that saves, dials and sweeps.
    work: Condvar,
    opening: AtomicUsize,
    linked: AtomicBool,
    stop: AtomicBool,
    sweeping: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Remote {
    inner: Arc<Inner>,
    #[cfg(not(target_os = "ios"))]
    _bonjour: Option<search::Bonjour>,
}

impl Remote {
    /// Opens this device to others of the network. `file` keeps its key and
    /// the paired devices; `wake` is called, from any thread, when `peers` or
    /// `take_commands` have something new. Reads the disk: not for a UI
    /// thread. Dropping it ends all links at once.
    pub fn start(
        name: &str,
        kind: Kind,
        file: &Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let (host, port) = if crate::TESTING {
            (Ipv4Addr::LOCALHOST, 0)
        } else {
            (Ipv4Addr::UNSPECIFIED, PORT)
        };
        let listener = TcpListener::bind((host, port)).or_else(|_| TcpListener::bind((host, 0)))?;
        let port = listener.local_addr()?.port();
        let book = devices::load(file)?;
        let now = Instant::now();
        let places = book
            .devices
            .iter()
            .filter_map(|device| Some((device.address?, Place::new(device.id(), now))))
            .collect();
        let inner = Arc::new(Inner {
            id: devices::id(&book.public),
            kind,
            port,
            file: file.to_owned(),
            state: Mutex::new(State {
                name: wire::name(name),
                book,
                unsaved: false,
                links: HashMap::new(),
                places,
                serial: 0,
                now: None,
                commands: Vec::new(),
                quiet_until: None,
                swept: None,
                sweep: false,
            }),
            work: Condvar::new(),
            opening: AtomicUsize::new(0),
            linked: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            sweeping: AtomicBool::new(false),
            wake: Box::new(wake),
        });
        let taking = inner.clone();
        thread::Builder::new()
            .name("vk-remote-listen".into())
            .spawn(move || taking.listen(&listener))?;
        let working = inner.clone();
        let worker = thread::Builder::new()
            .name("vk-remote".into())
            .spawn(move || working.work());
        if let Err(error) = worker {
            inner.end();
            return Err(error);
        }
        #[cfg(not(target_os = "ios"))]
        let bonjour = (!crate::TESTING)
            .then(|| {
                let heard = Arc::downgrade(&inner);
                search::Bonjour::start(&inner.id, port, move |id, address| {
                    if let Some(inner) = heard.upgrade() {
                        inner.found(Some(id.to_owned()), address);
                    }
                })
            })
            .and_then(|bonjour| {
                if bonjour.is_err() {
                    crate::diagnostics::event("remote", "bonjour not available");
                }
                bonjour.ok()
            });
        crate::diagnostics::event("remote", "started");
        Ok(Self {
            inner,
            #[cfg(not(target_os = "ios"))]
            _bonjour: bonjour,
        })
    }

    /// What this device is called by Bonjour: its service `_vkfast._tcp` is
    /// named so and has it as `id` in its TXT record.
    pub fn id(&self) -> &str {
        &self.inner.id
    }

    /// Where it takes links.
    pub fn port(&self) -> u16 {
        self.inner.port
    }

    /// A device was found by the application's own search; `id` as it tells
    /// it, if it does.
    pub fn found(&self, id: Option<&str>, address: SocketAddrV4) {
        self.inner.found(id.map(str::to_owned), address);
    }

    /// The user looks for devices: paired ones are tried at once, and the
    /// network is knocked at, which finds those Bonjour does not.
    pub fn search(&self) {
        self.reconnect();
        let mut state = self.inner.state();
        if state.swept.is_none_or(|swept| swept.elapsed() >= SWEEP) {
            state.swept = Some(Instant::now());
            state.sweep = true;
            self.inner.work.notify_all();
        }
    }

    /// The network is being knocked at.
    pub fn searching(&self) -> bool {
        self.inner.sweeping.load(Ordering::Acquire) || self.inner.state().sweep
    }

    /// The application is in front again, or the network is another: known
    /// devices are tried at once.
    pub fn reconnect(&self) {
        let now = Instant::now();
        for place in self.inner.state().places.values_mut() {
            (place.next, place.wait, place.failed) = (now, AGAIN, 0);
        }
        self.inner.work.notify_all();
    }

    /// Paired devices first, then the others of this network.
    pub fn peers(&self) -> Vec<Peer> {
        let state = self.inner.state();
        let mut peers: Vec<Peer> = state
            .links
            .iter()
            .filter_map(|(id, live)| {
                let (name, kind) = live.hello.clone()?;
                let paired = state.paired(live);
                Some(Peer {
                    id: id.clone(),
                    name,
                    kind,
                    paired,
                    online: true,
                    pairing: live.stage.as_ref().map(|(stage, _)| stage.shown()),
                    now: live.now.as_ref().filter(|_| paired).map(|(now, at)| Now {
                        position: now.position_after(at.elapsed().as_secs_f64()),
                        ..now.clone()
                    }),
                })
            })
            .collect();
        for device in &state.book.devices {
            let Some(id) = device.id() else { continue };
            if !peers.iter().any(|peer| peer.id == id) {
                peers.push(Peer {
                    id,
                    name: device.name.clone(),
                    kind: device.kind,
                    paired: true,
                    online: false,
                    pairing: None,
                    now: None,
                });
            }
        }
        peers.sort_by(|a, b| {
            (!a.paired, !a.online, a.name.to_lowercase(), &a.id).cmp(&(
                !b.paired,
                !b.online,
                b.name.to_lowercase(),
                &b.id,
            ))
        });
        peers
    }

    /// Whether a paired device is there: nobody else is told what plays.
    pub fn linked(&self) -> bool {
        self.inner.linked.load(Ordering::Acquire)
    }

    /// What plays here. May be called as often as wanted: the devices are
    /// told of changes, and count the seconds in between themselves.
    pub fn publish(&self, now: Now) {
        let Some(now) = now.checked() else { return };
        let mut state = self.inner.state();
        let at = Instant::now();
        if let Some((told, then)) = &state.now {
            let expected = told.position_after(at.duration_since(*then).as_secs_f64());
            let moved = (now.position - expected).abs() > SEEK
                || !now.playing && now.position != told.position;
            let same = Now {
                position: told.position,
                ..now.clone()
            } == *told;
            if same && !moved {
                return;
            }
        }
        state.now = Some((now, at));
        for live in state.links.values() {
            if state.paired(live) {
                live.tell_state();
            }
        }
    }

    /// What paired devices asked for since the last call, in their order.
    pub fn take_commands(&self) -> Vec<Asked> {
        std::mem::take(&mut self.inner.state().commands)
    }

    /// Asks a paired device to do something. Whether it did is seen in its
    /// `now`.
    pub fn send(&self, id: &str, command: Command) {
        // Nothing leaves that the other side would not take.
        let Some(command) = command.checked() else {
            return;
        };
        let state = self.inner.state();
        if let Some(live) = state.links.get(id)
            && state.paired(live)
        {
            live.say(Message::Command { command });
        }
    }

    /// Begins pairing: soon both devices show a code.
    pub fn pair(&self, id: &str) {
        let mut number = [0; 32];
        if getrandom::fill(&mut number).is_err() {
            return;
        }
        let mut state = self.inner.state();
        if let Some(live) = state.links.get_mut(id)
            && live.hello.is_some()
            && live.stage.is_none()
        {
            let promise = promise(&live.hash, &number);
            live.stage = Some((Stage::Asked { number }, Instant::now()));
            live.say(Message::Ask { promise });
            // It ends by itself.
            self.inner.work.notify_all();
        }
    }

    /// The user sees the same code on both devices.
    pub fn confirm(&self, id: &str) {
        let mut state = self.inner.state();
        if let Some(live) = state.links.get_mut(id)
            && let Some((Stage::Code { here, .. }, _)) = &mut live.stage
            && !*here
        {
            *here = true;
            live.say(Message::Confirm);
            self.inner.finish_pairing(&mut state, id);
        }
    }

    /// The codes differ, or the user does not want it.
    pub fn refuse(&self, id: &str) {
        let mut state = self.inner.state();
        if let Some(live) = state.links.get_mut(id)
            && let Some((stage, _)) = live.stage.take()
        {
            live.say(Message::Refuse);
            if matches!(stage, Stage::Code { theirs: true, .. }) {
                state.quiet_until = Some(Instant::now() + QUIET);
            }
        }
    }

    /// The two devices are paired no more, there as well if it is online.
    pub fn forget(&self, id: &str) {
        let mut state = self.inner.state();
        state.forget(id);
        if let Some(live) = state.links.get_mut(id) {
            live.now = None;
            live.paired_there = false;
            live.say(Message::Paired { paired: false });
        }
        self.inner.note_linked(&state);
        self.inner.work.notify_all();
    }

    /// This device is called otherwise now; told as links are made.
    pub fn rename(&self, name: &str) {
        self.inner.state().name = wire::name(name);
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        self.inner.end();
    }
}

impl Stage {
    fn shown(&self) -> Pairing {
        match self {
            Self::Asked { .. } | Self::Answered { .. } => Pairing::Waiting,
            Self::Code {
                code, theirs, here, ..
            } => Pairing::Code {
                code: code.clone(),
                theirs: *theirs,
                confirmed: *here,
            },
        }
    }
}

impl Place {
    fn new(id: Option<String>, next: Instant) -> Self {
        Self {
            id,
            next,
            wait: AGAIN,
            failed: 0,
            busy: false,
        }
    }
}

impl State {
    fn device(&self, key: &[u8]) -> Option<&Device> {
        let key = devices::key_text(key);
        self.book.devices.iter().find(|device| device.key == key)
    }

    /// Both sides say so.
    fn paired(&self, live: &Live) -> bool {
        live.paired_there && self.device(&live.key).is_some()
    }

    fn forget(&mut self, id: &str) {
        let before = self.book.devices.len();
        self.book
            .devices
            .retain(|device| device.id().as_deref() != Some(id));
        self.unsaved |= self.book.devices.len() != before;
    }

    /// A paired device is called so now.
    fn rename(&mut self, id: &str, name: &str) {
        for device in &mut self.book.devices {
            if device.name != name && device.id().as_deref() == Some(id) {
                name.clone_into(&mut device.name);
                self.unsaved = true;
            }
        }
    }

    /// Where a device takes links, as it said itself over its link.
    fn lives_at(&mut self, id: &str, address: SocketAddrV4) {
        self.places.retain(|known, place| {
            *known == address || place.id.as_deref() != Some(id) || place.busy
        });
        let now = Instant::now();
        if self.places.len() < MAX_PLACES || self.places.contains_key(&address) {
            let place = self
                .places
                .entry(address)
                .or_insert_with(|| Place::new(None, now));
            place.id = Some(id.to_owned());
            (place.wait, place.failed) = (AGAIN, 0);
        }
        for device in &mut self.book.devices {
            if device.address != Some(address) && device.id().as_deref() == Some(id) {
                device.address = Some(address);
                self.unsaved = true;
            }
        }
    }
}

fn digest(words: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for word in words {
        hash.update((word.len() as u64).to_be_bytes());
        hash.update(word);
    }
    hash.finalize().into()
}

fn text(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn number(text: &str) -> Option<[u8; 32]> {
    let mut number = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (index, byte) in number.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(number)
}

fn promise(hash: &[u8], number: &[u8]) -> String {
    text(&digest(&[b"VK Fast promise", hash, number]))
}

/// The same on both ends of one link. Somebody in between has two links, and
/// must have promised his numbers before he sees the others: the codes are
/// the same once in a million.
fn code(hash: &[u8], asked: &[u8], answered: &[u8]) -> String {
    let bytes = digest(&[b"VK Fast code", hash, asked, answered]);
    let mut first = [0; 8];
    first.copy_from_slice(&bytes[..8]);
    format!("{:06}", u64::from_be_bytes(first) % 1_000_000)
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn end(&self) {
        self.stop.store(true, Ordering::Release);
        let state = self.state();
        for live in state.links.values() {
            let _ = live.stream.shutdown(Shutdown::Both);
        }
        drop(state);
        self.work.notify_all();
        // The listener wakes up and sees that it is to end.
        let own = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let _ = TcpStream::connect_timeout(&own, Duration::from_millis(100));
    }

    fn note_linked(&self, state: &State) {
        let linked = state.links.values().any(|live| state.paired(live));
        self.linked.store(linked, Ordering::Release);
    }

    fn found(&self, id: Option<String>, address: SocketAddrV4) {
        if !search::local(*address.ip()) || id.as_ref() == Some(&self.id) {
            return;
        }
        let mut state = self.state();
        if let Some(id) = &id
            && state.links.contains_key(id)
        {
            return;
        }
        if state.places.len() >= MAX_PLACES && !state.places.contains_key(&address) {
            return;
        }
        let now = Instant::now();
        let place = state
            .places
            .entry(address)
            .or_insert_with(|| Place::new(None, now));
        place.id = id.or(place.id.take());
        (place.next, place.wait, place.failed) = (now, AGAIN, 0);
        self.work.notify_all();
    }

    /// Saves, dials and sweeps, and sleeps while there is nothing of it.
    fn work(self: Arc<Self>) {
        let mut state = self.state();
        while !self.stopped() {
            if state.unsaved {
                state.unsaved = false;
                let book = state.book.clone();
                drop(state);
                if devices::save(&self.file, &book).is_err() {
                    crate::diagnostics::event("remote", "devices not saved");
                }
                state = self.state();
                continue;
            }
            if std::mem::take(&mut state.sweep) && !self.sweeping.swap(true, Ordering::AcqRel) {
                let inner = self.clone();
                let sweeping =
                    thread::Builder::new()
                        .name("vk-remote-sweep".into())
                        .spawn(move || {
                            if !crate::TESTING {
                                search::sweep(PORT, &inner.stop, |address| inner.knocked(address));
                            }
                            inner.sweeping.store(false, Ordering::Release);
                            (inner.wake)();
                        });
                if sweeping.is_err() {
                    self.sweeping.store(false, Ordering::Release);
                }
            }
            let now = Instant::now();
            let mut ended = false;
            for live in state.links.values_mut() {
                if live
                    .stage
                    .as_ref()
                    .is_some_and(|(_, since)| now.duration_since(*since) >= PAIRING)
                {
                    live.stage = None;
                    live.say(Message::Refuse);
                    ended = true;
                }
            }
            if ended {
                // Never with the lock: it may ask for `peers` at once.
                drop(state);
                (self.wake)();
                state = self.state();
                continue;
            }
            let mut next = self.dial_due(&mut state, now);
            for live in state.links.values() {
                if let Some((_, since)) = &live.stage {
                    let end = *since + PAIRING;
                    next = Some(next.map_or(end, |next| next.min(end)));
                }
            }
            state = match next {
                Some(next) => {
                    let wait = next.saturating_duration_since(Instant::now());
                    self.work
                        .wait_timeout(state, wait.max(Duration::from_millis(10)))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
                None => self
                    .work
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    /// Somebody opened at `address`: a device already linked is not disturbed.
    fn knocked(&self, address: SocketAddrV4) {
        let linked = {
            let state = self.state();
            state.places.iter().any(|(known, place)| {
                known == &address
                    && place
                        .id
                        .as_ref()
                        .is_some_and(|id| state.links.contains_key(id))
            })
        };
        if !linked {
            self.found(None, address);
        }
    }

    /// Calls the devices whose time has come, and returns the next time.
    fn dial_due(self: &Arc<Self>, state: &mut State, now: Instant) -> Option<Instant> {
        let State { links, places, .. } = state;
        let mut next: Option<Instant> = None;
        let mut calling: Vec<String> = places
            .values()
            .filter(|place| place.busy)
            .filter_map(|place| place.id.clone())
            .collect();
        for (address, place) in places.iter_mut() {
            let here = |id: &String| links.contains_key(id);
            if place.busy || place.id.as_ref().is_some_and(here) {
                continue;
            }
            // Of several addresses of one device, one after another.
            if place.next <= now && place.id.as_ref().is_some_and(|id| calling.contains(id)) {
                place.next = now + Duration::from_secs(1);
            }
            if place.next > now {
                next = Some(next.map_or(place.next, |next| next.min(place.next)));
                continue;
            }
            place.busy = true;
            calling.extend(place.id.clone());
            let (inner, address) = (self.clone(), *address);
            let dialing = thread::Builder::new()
                .name("vk-remote-link".into())
                .spawn(move || {
                    let answer = TcpStream::connect_timeout(&SocketAddr::V4(address), DIAL);
                    let call = match answer {
                        Ok(stream) => match inner.link(stream, address, true) {
                            Ok(()) => Call::Linked,
                            Err(_) => Call::Refused,
                        },
                        Err(_) => Call::Nobody,
                    };
                    inner.dialed(address, call);
                });
            if dialing.is_err() {
                place.busy = false;
                place.next = now + place.wait;
            }
        }
        next
    }

    /// A call to `address` is over: with a link that has ended by now, or
    /// without one.
    fn dialed(&self, address: SocketAddrV4, call: Call) {
        let mut state = self.state();
        let paired = state
            .places
            .get(&address)
            .and_then(|place| place.id.clone())
            .is_some_and(|id| {
                let mut devices = state.book.devices.iter();
                devices.any(|device| device.id().as_ref() == Some(&id))
            });
        if let Some(place) = state.places.get_mut(&address) {
            place.busy = false;
            if call == Call::Linked {
                (place.wait, place.failed) = (AGAIN, 0);
            } else {
                place.failed += 1;
            }
            // One that answers and does not link, say of another version, is
            // not asked every second.
            if paired && self.kind == Kind::Computer && call != Call::Refused {
                place.next = Instant::now() + CALL;
            } else {
                place.next = Instant::now() + place.wait;
                place.wait = (place.wait * 2).min(AGAIN_MOST);
            }
            if !paired && place.failed >= STRANGER_TRIES {
                state.places.remove(&address);
            }
        }
        self.work.notify_all();
    }

    fn listen(self: Arc<Self>, listener: &TcpListener) {
        loop {
            let taken = listener.accept();
            if self.stopped() {
                return;
            }
            let Ok((stream, SocketAddr::V4(from))) = taken else {
                // Out of sockets, say: not at full speed.
                thread::sleep(Duration::from_millis(200));
                continue;
            };
            if !search::local(*from.ip()) || self.opening.load(Ordering::Acquire) >= MAX_OPENING {
                continue;
            }
            self.opening.fetch_add(1, Ordering::AcqRel);
            let inner = self.clone();
            let linking = thread::Builder::new()
                .name("vk-remote-link".into())
                .spawn(move || {
                    let _ = inner.link(stream, from, false);
                });
            if linking.is_err() {
                self.opening.fetch_sub(1, Ordering::AcqRel);
            }
        }
    }

    /// Opens a link and stays with it to its end. An error means there was
    /// none.
    fn link(
        self: &Arc<Self>,
        stream: TcpStream,
        address: SocketAddrV4,
        dialed: bool,
    ) -> io::Result<()> {
        let private = self.state().book.private.clone();
        let opened = link::open(stream, &private, dialed);
        if !dialed {
            self.opening.fetch_sub(1, Ordering::AcqRel);
        }
        let link::Opened {
            mut reader,
            writer,
            key,
            hash,
        } = opened?;
        let id = devices::id(&key);
        if id == self.id {
            // This very device, by another of its addresses.
            self.state().places.remove(&address);
            return Err(io::ErrorKind::AddrInUse.into());
        }
        let stream = writer.stream()?;
        let (out, outgoing) = mpsc::sync_channel(64);
        let state_due = Arc::new(AtomicBool::new(false));
        let serial = {
            let mut state = self.state();
            if let Some(place) = state.places.get_mut(&address).filter(|_| dialed) {
                place.id = Some(id.clone());
            }
            if self.stopped() || !self.admits(&state, &id, &key, dialed) {
                let _ = stream.shutdown(Shutdown::Both);
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            state.serial += 1;
            let serial = state.serial;
            let live = Live {
                serial,
                hash,
                hello: None,
                paired_there: false,
                dialed,
                since: Instant::now(),
                out,
                state_due: state_due.clone(),
                stream,
                now: None,
                stage: None,
                key: key.clone(),
            };
            live.say(Message::Hello {
                name: state.name.clone(),
                kind: self.kind,
                port: self.port,
                paired: state.device(&live.key).is_some(),
            });
            if let Some(old) = state.links.insert(id.clone(), live) {
                let _ = old.stream.shutdown(Shutdown::Both);
            }
            serial
        };
        let inner = self.clone();
        let writing = thread::Builder::new()
            .name("vk-remote-say".into())
            .spawn(move || inner.say_all(writer, &outgoing, &state_due));
        if writing.is_ok() {
            while !self.stopped() {
                match reader.read() {
                    Ok(Some(message)) => self.hear(&id, serial, message, *address.ip()),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        }
        let mut state = self.state();
        if state
            .links
            .get(&id)
            .is_some_and(|live| live.serial == serial)
            && let Some(live) = state.links.remove(&id)
        {
            let _ = live.stream.shutdown(Shutdown::Both);
            // Paired or not, it is looked for a little where it was.
            let known = state.device(key.as_slice()).is_some();
            let again = if known && self.kind == Kind::Computer {
                CALL
            } else {
                AGAIN
            };
            for place in state.places.values_mut() {
                if place.id.as_ref() == Some(&id) {
                    (place.next, place.wait) = (Instant::now() + again, AGAIN);
                }
            }
            self.note_linked(&state);
            drop(state);
            self.work.notify_all();
            crate::diagnostics::event("remote", "link ended");
            (self.wake)();
        }
        Ok(())
    }

    /// Whether a new link to `id` takes the place of the one there is, if
    /// any. Called by each other at the same moment, both devices keep the
    /// link the one with the lesser id made.
    fn admits(&self, state: &State, id: &str, key: &[u8], dialed: bool) -> bool {
        match state.links.get(id) {
            Some(old) if old.since.elapsed() < SAME_MOMENT && old.dialed != dialed => {
                dialed == (self.id.as_str() < id)
            }
            Some(_) => true,
            None => state.links.len() < MAX_LINKS || state.device(key).is_some(),
        }
    }

    fn say_all(
        &self,
        mut writer: link::Writer,
        outgoing: &mpsc::Receiver<Out>,
        state_due: &AtomicBool,
    ) {
        let ping = match self.kind {
            Kind::Computer => link::PING_OFTEN,
            _ => link::PING,
        };
        loop {
            let message = match outgoing.recv_timeout(ping) {
                Ok(Out::Say(message)) => message,
                Ok(Out::State) => {
                    state_due.store(false, Ordering::Release);
                    let Some((now, at)) = self.state().now.clone() else {
                        continue;
                    };
                    Message::State {
                        now: Now {
                            position: now.position_after(at.elapsed().as_secs_f64()),
                            ..now
                        },
                    }
                }
                Err(RecvTimeoutError::Timeout) => Message::Ping,
                Err(RecvTimeoutError::Disconnected) => break,
            };
            if writer.write(&message).is_err() {
                break;
            }
        }
        if let Ok(stream) = writer.stream() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn hear(&self, id: &str, serial: u64, message: Message, from: Ipv4Addr) {
        let mut state = self.state();
        let Some(live) = state.links.get(id).filter(|live| live.serial == serial) else {
            return;
        };
        let paired = state.paired(live);
        if live.hello.is_none() && !matches!(message, Message::Hello { .. }) {
            return;
        }
        match message {
            Message::Ping => return,
            Message::Hello {
                name,
                kind,
                port,
                paired,
            } => {
                let name = wire::name(&name);
                state.lives_at(id, SocketAddrV4::new(from, port));
                state.rename(id, &name);
                if let Some(live) = state.links.get_mut(id) {
                    live.hello = Some((name, kind));
                }
                self.pair_told(&mut state, id, paired);
                crate::diagnostics::event("remote", &format!("linked; paired={paired}"));
            }
            Message::Paired { paired } => self.pair_told(&mut state, id, paired),
            Message::State { now } if paired => {
                let Some(now) = now.checked() else { return };
                if let Some(live) = state.links.get_mut(id) {
                    live.now = Some((now, Instant::now()));
                }
            }
            Message::Command { command } if paired => {
                let Some(command) = command.checked() else {
                    return;
                };
                if state.commands.len() < MAX_COMMANDS {
                    state.commands.push(Asked {
                        from: id.to_owned(),
                        command,
                    });
                }
            }
            Message::State { .. } | Message::Command { .. } => return,
            pairing => self.hear_pairing(&mut state, id, pairing),
        }
        drop(state);
        self.work.notify_all();
        (self.wake)();
    }

    /// The other side says whether it counts this one as paired. If not, it
    /// is not paired here either: one side alone could do nothing.
    fn pair_told(&self, state: &mut State, id: &str, paired: bool) {
        if !paired {
            state.forget(id);
        }
        if let Some(live) = state.links.get_mut(id) {
            live.paired_there = paired;
            if !paired {
                live.now = None;
            }
        }
        if let Some(live) = state.links.get(id)
            && state.paired(live)
            && state.now.is_some()
        {
            live.tell_state();
        }
        self.note_linked(state);
    }

    fn hear_pairing(&self, state: &mut State, id: &str, message: Message) {
        let quiet = state
            .quiet_until
            .is_some_and(|until| Instant::now() < until);
        // One question at a time.
        let asked = state.links.iter().any(|(other, live)| {
            other != id
                && matches!(
                    live.stage,
                    Some((Stage::Answered { .. } | Stage::Code { theirs: true, .. }, _))
                )
        });
        let Some(live) = state.links.get_mut(id) else {
            return;
        };
        let now = Instant::now();
        let stage = live.stage.take().map(|(stage, _)| stage);
        match (message, stage) {
            // Asked by both at once: the lesser id asks.
            (Message::Ask { .. }, Some(stage @ Stage::Asked { .. })) if self.id.as_str() < id => {
                live.stage = Some((stage, now));
            }
            (Message::Ask { promise }, _) => {
                let mut number = [0; 32];
                if quiet || asked || promise.len() != 64 || getrandom::fill(&mut number).is_err() {
                    live.say(Message::Refuse);
                    return;
                }
                live.say(Message::Answer {
                    number: text(&number),
                });
                live.stage = Some((Stage::Answered { promise, number }, now));
            }
            (Message::Answer { number: theirs }, Some(Stage::Asked { number: own })) => {
                let Some(theirs) = number(&theirs) else {
                    live.say(Message::Refuse);
                    return;
                };
                live.say(Message::Reveal { number: text(&own) });
                let code = code(&live.hash, &own, &theirs);
                live.stage = Some((Stage::code(code, false), now));
            }
            (
                Message::Reveal { number: theirs },
                Some(Stage::Answered {
                    promise: promised,
                    number: own,
                }),
            ) => {
                let Some(theirs) =
                    number(&theirs).filter(|theirs| promise(&live.hash, theirs) == promised)
                else {
                    live.say(Message::Refuse);
                    return;
                };
                let code = code(&live.hash, &theirs, &own);
                live.stage = Some((Stage::code(code, true), now));
            }
            (
                Message::Confirm,
                Some(Stage::Code {
                    code, theirs, here, ..
                }),
            ) => {
                live.stage = Some((
                    Stage::Code {
                        code,
                        theirs,
                        here,
                        there: true,
                    },
                    now,
                ));
                self.finish_pairing(state, id);
            }
            (Message::Refuse, _) => {}
            // Out of turn: what was under way goes on.
            (_, stage) => live.stage = stage.map(|stage| (stage, now)),
        }
    }

    /// Once the user has confirmed the code on both devices, each keeps the
    /// other's key.
    fn finish_pairing(&self, state: &mut State, id: &str) {
        let Some(live) = state.links.get_mut(id) else {
            return;
        };
        if !matches!(
            live.stage,
            Some((
                Stage::Code {
                    here: true,
                    there: true,
                    ..
                },
                _
            ))
        ) {
            return;
        }
        live.stage = None;
        let (name, kind) = live
            .hello
            .clone()
            .unwrap_or_else(|| (String::new(), Kind::Other));
        let device = Device {
            key: devices::key_text(&live.key),
            name,
            kind,
            address: None,
        };
        live.say(Message::Paired { paired: true });
        state.forget(id);
        // The oldest gives way; nobody has that many.
        if state.book.devices.len() >= devices::MAX_DEVICES {
            state.book.devices.remove(0);
        }
        state.book.devices.push(device);
        state.unsaved = true;
        let address = state
            .places
            .iter()
            .find(|(_, place)| place.id.as_deref() == Some(id))
            .map(|(address, _)| *address);
        if let Some(address) = address {
            state.lives_at(id, address);
        }
        crate::diagnostics::event("remote", "paired");
        // The other side does the same at this moment, and says so.
        if let Some(live) = state.links.get(id)
            && state.paired(live)
            && state.now.is_some()
        {
            live.tell_state();
        }
        self.note_linked(state);
        self.work.notify_all();
    }
}

impl Stage {
    fn code(code: String, theirs: bool) -> Self {
        Self::Code {
            code,
            theirs,
            here: false,
            there: false,
        }
    }
}

/// An address of the network as `found` wants it, from what the system gave.
pub fn address(ip: IpAddr, port: u16) -> Option<SocketAddrV4> {
    match ip {
        IpAddr::V4(ip) if port > 0 => Some(SocketAddrV4::new(ip, port)),
        IpAddr::V6(ip) if port > 0 => Some(SocketAddrV4::new(ip.to_ipv4_mapped()?, port)),
        _ => None,
    }
}
