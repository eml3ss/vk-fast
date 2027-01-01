//! Lyrics run beside the window: one thread applies settings, and each
//! search runs on a fetch thread of its own (at most `MAX_FETCHERS`), so a
//! slow source never holds up a change of settings or the next search. A
//! search a newer one replaced may still be waiting on its source; its
//! answer is dropped. Fetches take one coalesced latest-track slot, so
//! rapid skips do not fan out HTTP.
use super::{Error, Lyrics, Provider, Query, Source, Status, store};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroize;

/// Fetch threads at most: the current search and the ones it replaced that
/// still wait on a source.
const MAX_FETCHERS: usize = 3;

pub enum ConfigAction {
    Reload,
    Source(Source),
    /// Whether a source is asked when the chosen one has nothing.
    Fallback(Source, bool),
}
pub enum Event {
    Settings {
        result: Result<Status, Error>,
        completed: bool,
    },
    /// Plain lyrics to show while the other sources are asked for timed
    /// ones. `Lyrics` always follows, unless the search is canceled.
    Provisional {
        id: u64,
        query: Query,
        lyrics: Arc<Lyrics>,
    },
    Lyrics {
        id: u64,
        query: Query,
        result: Result<Arc<Lyrics>, Error>,
    },
}
pub struct VkSession {
    pub owner: i64,
    pub client: crate::vk::api::ApiClient,
}

struct Fetch {
    id: u64,
    query: Query,
    vk: Option<VkSession>,
    cancel: Arc<AtomicBool>,
    /// Skip the in-memory cache: a reload, or a source picked.
    fresh: bool,
    /// The only source to ask, instead of those chosen in the settings.
    picked: Option<Source>,
    /// The sources to ask one after another, for an application that keeps
    /// their order itself.
    order: Option<Vec<Source>>,
}
#[derive(Default)]
struct Jobs {
    config: VecDeque<ConfigAction>,
    fetch: Option<Fetch>,
    cancel: Option<Arc<AtomicBool>>,
    /// The settings are read: fetches may start.
    loaded: bool,
    /// Fetch threads alive, and those waiting for work.
    fetchers: usize,
    idle: usize,
}

type Cache = VecDeque<(Query, Instant, Arc<Lyrics>, Option<i64>)>;

/// What the settings thread and the fetch threads share.
struct Shared {
    jobs: Mutex<Jobs>,
    /// Wakes fetch threads: a fetch to run, or the settings read.
    ready: Condvar,
    /// `None` until read on the settings thread.
    config: Mutex<Option<Result<store::Config, Error>>>,
    cache: Mutex<Cache>,
    latest: AtomicU64,
    canceled: AtomicBool,
    reply: Mutex<Sender<Event>>,
    /// Told of every event: there is something to `poll`.
    told: Box<dyn Fn() + Send + Sync>,
}

impl Shared {
    fn send(&self, event: Event) {
        if let Ok(reply) = self.reply.lock() {
            let _ = reply.send(event);
        }
        (self.told)();
    }

    fn status(&self) -> Option<Result<Status, Error>> {
        let config = self.config.lock().ok()?;
        Some(
            config
                .as_ref()?
                .as_ref()
                .map(store::Config::status)
                .map_err(|error| *error),
        )
    }

    /// What a fetch learned (a pause after a refusal, a new or rejected
    /// token) joins the settings as they are now and is saved; the source
    /// and fallbacks chosen meanwhile stay.
    fn persist(&self, learned: &store::Config) -> Result<(), Error> {
        let mut config = self.config.lock().map_err(|_| Error::Storage)?;
        let Some(Ok(current)) = config.as_mut() else {
            return Err(Error::Storage);
        };
        let mut candidate = current.clone();
        candidate.adopt_service_state(learned);
        store::save(&candidate)?;
        *current = candidate;
        Ok(())
    }
}

pub struct Service {
    shared: Arc<Shared>,
    wake: SyncSender<()>,
    replies: Receiver<Event>,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.shared.canceled.store(true, Ordering::Release);
        self.cancel_fetch();
        self.shared.ready.notify_all();
        let _ = self.wake.try_send(());
    }
}
impl Service {
    /// `told` is called, from any thread, when there is an event to
    /// [`poll`](Self::poll).
    pub fn new(told: impl Fn() + Send + Sync + 'static) -> Result<Self, Error> {
        let (wake, wakes) = mpsc::sync_channel(1);
        let (reply, replies) = mpsc::channel();
        let shared = Arc::new(Shared {
            jobs: Mutex::new(Jobs::default()),
            ready: Condvar::new(),
            config: Mutex::new(None),
            cache: Mutex::new(VecDeque::new()),
            latest: AtomicU64::new(0),
            canceled: AtomicBool::new(false),
            reply: Mutex::new(reply),
            told: Box::new(told),
        });
        let worker = shared.clone();
        thread::Builder::new()
            .name("vk-lyrics".into())
            .spawn(move || settings_thread(&worker, &wakes))
            .map_err(|_| Error::Network)?;
        Ok(Self {
            shared,
            wake,
            replies,
        })
    }

    pub fn configure(&self, action: ConfigAction) {
        self.shared.latest.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut jobs) = self.shared.jobs.lock() {
            if let Some(cancel) = jobs.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            jobs.config.push_back(action);
            jobs.fetch = None;
        }
        let _ = self.wake.try_send(());
    }
    /// Looks for lyrics where the settings say, or in the `picked` source
    /// alone; `fresh` asks again even for ones found a moment ago.
    pub fn fetch(
        &self,
        query: Query,
        vk: Option<VkSession>,
        fresh: bool,
        picked: Option<Source>,
    ) -> u64 {
        self.ask(query, vk, fresh, picked, None)
    }

    /// Looks for lyrics in the sources of `order` and in no other: timed ones
    /// first, then the first plain ones.
    pub fn fetch_in_order(
        &self,
        query: Query,
        vk: Option<VkSession>,
        fresh: bool,
        order: Vec<Source>,
    ) -> u64 {
        self.ask(query, vk, fresh, None, Some(order))
    }

    fn ask(
        &self,
        query: Query,
        vk: Option<VkSession>,
        fresh: bool,
        picked: Option<Source>,
        order: Option<Vec<Source>>,
    ) -> u64 {
        let id = self.shared.latest.fetch_add(1, Ordering::AcqRel) + 1;
        let mut spawn = false;
        if let Ok(mut jobs) = self.shared.jobs.lock() {
            if let Some(cancel) = jobs.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            let cancel = Arc::new(AtomicBool::new(false));
            jobs.cancel = Some(cancel.clone());
            jobs.fetch = Some(Fetch {
                id,
                query,
                vk,
                cancel,
                fresh: fresh || picked.is_some(),
                picked,
                order,
            });
            // Every thread still waits on an older search: one more starts
            // this one at once.
            if jobs.idle == 0 && jobs.fetchers < MAX_FETCHERS {
                jobs.fetchers += 1;
                spawn = true;
            }
        }
        if spawn {
            let worker = self.shared.clone();
            let started = thread::Builder::new()
                .name("vk-lyrics-fetch".into())
                .spawn(move || fetch_thread(&worker));
            if started.is_err()
                && let Ok(mut jobs) = self.shared.jobs.lock()
            {
                jobs.fetchers -= 1;
            }
        }
        self.shared.ready.notify_one();
        id
    }
    pub fn cancel_fetch(&self) {
        self.shared.latest.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut jobs) = self.shared.jobs.lock() {
            if let Some(cancel) = jobs.cancel.take() {
                cancel.store(true, Ordering::Release);
            }
            jobs.fetch = None;
        }
    }
    pub fn poll(&self) -> Option<Event> {
        self.replies.try_recv().ok()
    }
}

/// Reads the settings, then applies every change as it comes: a few
/// milliseconds to save, never behind a search.
fn settings_thread(shared: &Shared, wakes: &Receiver<()>) {
    let loaded = store::load();
    let status = loaded
        .as_ref()
        .map(store::Config::status)
        .map_err(|error| *error);
    if let Ok(mut config) = shared.config.lock() {
        *config = Some(loaded);
    }
    if let Ok(mut jobs) = shared.jobs.lock() {
        jobs.loaded = true;
    }
    shared.ready.notify_all();
    shared.send(Event::Settings {
        result: status,
        completed: false,
    });
    let shutdown = || shared.canceled.load(Ordering::Acquire);
    let next = || shared.jobs.lock().ok()?.config.pop_front();
    loop {
        // One wake may stand for several changes.
        let Some(action) = next() else {
            if wakes.recv().is_err() || shutdown() {
                return;
            }
            continue;
        };
        if shutdown() {
            return;
        }
        let Ok(mut guard) = shared.config.lock() else {
            continue;
        };
        let Some(config) = guard.as_mut() else {
            continue;
        };
        let result = match action {
            ConfigAction::Reload => match store::load() {
                Ok(loaded) => {
                    let status = loaded.status();
                    *config = Ok(loaded);
                    Ok(status)
                }
                Err(error) => Err(error),
            },
            action => match &mut *config {
                Ok(config) => configure(config, action),
                Err(error) => Err(*error),
            },
        };
        let current = config
            .as_ref()
            .map(store::Config::status)
            .map_err(|error| *error);
        drop(guard);
        if result.is_ok()
            && let Ok(mut cache) = shared.cache.lock()
        {
            cache.clear();
        }
        let failed = result.is_err();
        shared.send(Event::Settings {
            result,
            completed: true,
        });
        if failed && let Ok(status) = current {
            shared.send(Event::Settings {
                result: Ok(status),
                completed: false,
            });
        }
    }
}

/// Runs searches until the service goes. A search answers only if it is
/// still the latest one.
fn fetch_thread(shared: &Shared) {
    let provider = Provider::new();
    let shutdown = || shared.canceled.load(Ordering::Acquire);
    loop {
        let request = {
            let Ok(mut jobs) = shared.jobs.lock() else {
                return;
            };
            loop {
                if shutdown() {
                    jobs.fetchers -= 1;
                    return;
                }
                if jobs.loaded
                    && let Some(fetch) = jobs.fetch.take()
                {
                    break fetch;
                }
                jobs.idle += 1;
                jobs = match shared.ready.wait(jobs) {
                    Ok(jobs) => jobs,
                    Err(_) => return,
                };
                jobs.idle -= 1;
            }
        };
        run_fetch(shared, &provider, request, &shutdown);
    }
}

fn run_fetch(
    shared: &Shared,
    provider: &Result<Provider, Error>,
    request: Fetch,
    shutdown: &impl Fn() -> bool,
) {
    let stop = || {
        shutdown()
            || shared.latest.load(Ordering::Acquire) != request.id
            || request.cancel.load(Ordering::Acquire)
    };
    if stop() {
        return;
    }
    let displayed = answer(shared, &request, &stop, |provisional| {
        // The settings as they are when the search starts: a change cancels
        // it and starts another.
        let config = shared
            .config
            .lock()
            .ok()
            .and_then(|config| config.clone())
            .unwrap_or(Err(Error::Storage));
        match (provider, config) {
            (Ok(provider), Ok(mut config)) => {
                let order = request.order.clone().unwrap_or_else(|| {
                    let (source, fallbacks) = asked_sources(&config.status(), request.picked);
                    order_of(source, fallbacks)
                });
                // Genius stands last in the settings' order even when chosen.
                let main = match request.order {
                    Some(_) => order.first().copied(),
                    None => Some(asked_sources(&config.status(), request.picked).0),
                };
                let result = resolve_in_order(&order, main, &stop, provisional, |source| {
                    fetch_source(
                        provider,
                        &mut config,
                        source,
                        &request,
                        &stop,
                        shutdown,
                        &|learned| shared.persist(learned),
                    )
                });
                config.user_token.zeroize();
                if let Some(status) = shared.status() {
                    shared.send(Event::Settings {
                        result: status,
                        completed: false,
                    });
                }
                result
            }
            (Err(error), _) => Err(*error),
            (_, Err(error)) => Err(error),
        }
    });
    if let (Ok(provider), Some(lyrics)) = (provider, displayed) {
        provider.record_display(&lyrics, &stop);
    }
}

/// Answers `request` with the recent lyrics kept in memory, or with what
/// `search` finds. Lyrics it hands over on the way are only shown; what it
/// ends with is kept, answered and returned.
fn answer(
    shared: &Shared,
    request: &Fetch,
    stop: &impl Fn() -> bool,
    search: impl FnOnce(&dyn Fn(Arc<Lyrics>)) -> Result<Arc<Lyrics>, Error>,
) -> Option<Arc<Lyrics>> {
    let owner = request.vk.as_ref().map(|vk| vk.owner);
    let cached = shared.cache.lock().ok().and_then(|mut cache| {
        let index = cache.iter().position(|(query, at, _, account)| {
            !request.fresh
                && query == &request.query
                && *account == owner
                && at.elapsed().as_secs() < 900
        })?;
        let entry = cache.remove(index)?;
        let lyrics = entry.2.clone();
        cache.push_back(entry);
        Some(lyrics)
    });
    let result = if let Some(lyrics) = cached {
        Ok(lyrics)
    } else {
        search(&|lyrics| {
            if !stop() {
                shared.send(Event::Provisional {
                    id: request.id,
                    query: request.query.clone(),
                    lyrics,
                });
            }
        })
    };
    if stop() {
        return None;
    }
    if let Ok(lyrics) = &result
        && let Ok(mut cache) = shared.cache.lock()
    {
        cache.retain(|(query, _, _, account)| query != &request.query || *account != owner);
        cache.push_back((request.query.clone(), Instant::now(), lyrics.clone(), owner));
        while cache.len() > 32 {
            cache.pop_front();
        }
    }
    let displayed = result.as_ref().ok().cloned();
    shared.send(Event::Lyrics {
        id: request.id,
        query: request.query.clone(),
        result,
    });
    displayed
}

/// The chosen source, then VK, Musixmatch, LRCLIB and NetEase as enabled, and
/// Genius, chosen or not, after every source that may have timing.
fn order_of(source: Source, fallbacks: [bool; 5]) -> Vec<Source> {
    let enabled = |other: Source| other != source && fallbacks[other.index()];
    let mut order: Vec<Source> = std::iter::once(source)
        .chain(Source::ALL.into_iter().filter(|other| enabled(*other)))
        .filter(|asked| *asked != Source::Genius)
        .collect();
    if source == Source::Genius || enabled(Source::Genius) {
        order.push(Source::Genius);
    }
    order
}

/// Timed lyrics first, plain ones only when no source has timing: each source
/// is asked once and kept if its lyrics are timed (or an instrumental). With
/// none timed, the first plain lyrics in that order. Genius never has timing:
/// it is not asked when plain lyrics have been found already. With nothing
/// found, the error of `main` is kept, or else the first one. The first plain
/// lyrics go to `provisional` at once, unless no source is left to ask: only
/// timed ones (or an instrumental) can still replace them.
fn resolve_in_order(
    order: &[Source],
    main: Option<Source>,
    canceled: &impl Fn() -> bool,
    provisional: &dyn Fn(Arc<Lyrics>),
    mut fetch: impl FnMut(Source) -> Result<Arc<Lyrics>, Error>,
) -> Result<Arc<Lyrics>, Error> {
    let mut failure = None;
    let mut plain = None;
    for (index, source) in order.iter().copied().enumerate() {
        if source == Source::Genius && plain.is_some() {
            continue;
        }
        if canceled() {
            return Err(Error::Canceled);
        }
        match fetch(source) {
            Err(Error::Canceled) => return Err(Error::Canceled),
            Err(error) if Some(source) == main => failure = Some(error),
            Err(error) => {
                failure.get_or_insert(error);
            }
            Ok(lyrics) if lyrics.synced || lyrics.instrumental => return Ok(lyrics),
            Ok(lyrics) => {
                if plain.is_none() {
                    let left = &order[index + 1..];
                    if left.iter().any(|source| *source != Source::Genius) {
                        provisional(lyrics.clone());
                    }
                    plain = Some(lyrics);
                }
            }
        }
    }
    plain.ok_or(failure.unwrap_or(Error::NotFound))
}

/// Where to look: the chosen source with its fallbacks, or the one picked for
/// this track with none.
fn asked_sources(status: &Status, picked: Option<Source>) -> (Source, [bool; 5]) {
    match picked {
        Some(source) => (source, [false; 5]),
        None => (status.source, status.fallbacks),
    }
}

fn fetch_source(
    provider: &Provider,
    config: &mut store::Config,
    source: Source,
    request: &Fetch,
    canceled: &impl Fn() -> bool,
    shutdown: &impl Fn() -> bool,
    persist: &impl Fn(&store::Config) -> Result<(), Error>,
) -> Result<Arc<Lyrics>, Error> {
    if canceled() {
        return Err(Error::Canceled);
    }
    let started = Instant::now();
    let mut result = fetch_source_now(
        provider, config, source, request, canceled, shutdown, persist,
    );
    if let Ok(lyrics) = &mut result {
        Arc::make_mut(lyrics).source = Some(source);
    }
    if crate::diagnostics::enabled() {
        let outcome = match &result {
            Ok(lyrics) if lyrics.instrumental => "instrumental".into(),
            Ok(lyrics) if lyrics.synced => format!("synced, {} lines", lyrics.lines.len()),
            Ok(lyrics) => format!("plain, {} lines", lyrics.lines.len()),
            Err(error) => format!("{error:?}"),
        };
        crate::diagnostics::event(
            "lyrics",
            &format!(
                "source={source:?} {outcome} ms={}",
                started.elapsed().as_millis()
            ),
        );
    }
    result
}

fn fetch_source_now(
    provider: &Provider,
    config: &mut store::Config,
    source: Source,
    request: &Fetch,
    canceled: &impl Fn() -> bool,
    shutdown: &impl Fn() -> bool,
    persist: &impl Fn(&store::Config) -> Result<(), Error>,
) -> Result<Arc<Lyrics>, Error> {
    let now = store::now();
    let retry = match source {
        Source::Genius => config.genius_retry_after,
        Source::Lrclib => config.lrclib_retry_after,
        Source::NetEase => config.netease_retry_after,
        Source::Vk => config.vk_retry_after,
        Source::Musixmatch => config.anonymous_retry_after,
    };
    if retry > now {
        return Err(Error::RateLimited(retry - now));
    }
    let result = match source {
        Source::Musixmatch => with_token(
            config,
            canceled,
            |config| prepare(provider, config, shutdown, persist),
            |config| {
                let delays: &[Duration] = if crate::TESTING {
                    &[]
                } else {
                    &MUSIXMATCH_RETRY_DELAYS
                };
                retry_transient(delays, canceled, || {
                    provider.fetch(config, &request.query, canceled)
                })
            },
        ),
        Source::Genius => provider.genius(&request.query, canceled),
        Source::Lrclib => provider.lrclib(&request.query, canceled),
        Source::NetEase => provider.netease(&request.query, canceled),
        // Signed in or not, VK has nothing for a file of this computer.
        Source::Vk if crate::audio::local_music::is_local_key(request.query.key) => {
            Err(Error::NotFound)
        }
        Source::Vk => request.vk.as_ref().ok_or(Error::NoSession).and_then(|vk| {
            if crate::TESTING {
                return Err(Error::NotFound);
            }
            vk.client
                .track_lyrics(vk.owner, request.query.key, &request.cancel)
                .map_err(super::vk::error)
                .and_then(|value| super::vk::parse(&value))
                .map(Arc::new)
        }),
    };
    if let Err(error) = result {
        let wait = match error {
            Error::RateLimited(seconds) => seconds.clamp(30, 86400),
            Error::Captcha => 300,
            _ => 0,
        };
        if source == Source::Musixmatch && error == Error::Auth {
            config.token_rejected = true;
        }
        if wait > 0 {
            let slot = match source {
                Source::Genius => &mut config.genius_retry_after,
                Source::Lrclib => &mut config.lrclib_retry_after,
                Source::NetEase => &mut config.netease_retry_after,
                Source::Vk => &mut config.vk_retry_after,
                Source::Musixmatch => &mut config.anonymous_retry_after,
            };
            *slot = now + wait;
        }
        if wait > 0 || error == Error::Auth {
            let _ = persist(config);
        }
    }
    result
}

/// Pauses before asking Musixmatch again after a failure that may pass.
const MUSIXMATCH_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_millis(700), Duration::from_millis(1500)];

/// Musixmatch now and then fails a request that succeeds when asked again: a
/// dropped connection, a server error, a broken body or a passing "not
/// found". Such failures are asked again after each delay before a fallback
/// takes over. Refusals that repeat (authorization, a challenge, a limit, a
/// restriction) are returned at once and never retried.
fn retry_transient(
    delays: &[Duration],
    canceled: &impl Fn() -> bool,
    mut attempt: impl FnMut() -> Result<Arc<Lyrics>, Error>,
) -> Result<Arc<Lyrics>, Error> {
    let mut result = attempt();
    for delay in delays {
        if !matches!(
            result,
            Err(Error::Network | Error::Format | Error::NotFound)
        ) {
            break;
        }
        let until = Instant::now() + *delay;
        while Instant::now() < until {
            if canceled() {
                return Err(Error::Canceled);
            }
            thread::sleep((until - Instant::now()).min(Duration::from_millis(50)));
        }
        if canceled() {
            return Err(Error::Canceled);
        }
        result = attempt();
    }
    result
}

/// How long a new Musixmatch token is kept even when it is refused: another
/// one would not help, and tokens are not made in a row.
const TOKEN_REST: u64 = 3600;

/// Asks Musixmatch with the saved token, and once more with a new one when
/// the saved one is no longer accepted. A challenge or a limit is not a
/// refused token: those only pause the source.
fn with_token<T>(
    config: &mut store::Config,
    canceled: &impl Fn() -> bool,
    mut prepare: impl FnMut(&mut store::Config) -> Result<(), Error>,
    mut ask: impl FnMut(&store::Config) -> Result<T, Error>,
) -> Result<T, Error> {
    prepare(config)?;
    let result = ask(config);
    if !matches!(result, Err(Error::Auth)) || canceled() {
        return result;
    }
    config.token_rejected = true;
    prepare(config)?;
    ask(config)
}

fn generate(
    provider: &Provider,
    config: &mut store::Config,
    canceled: &impl Fn() -> bool,
    persist: &impl Fn(&store::Config) -> Result<(), Error>,
) -> Result<(), Error> {
    let now = store::now();
    let next = config.token_retry_after.max(config.anonymous_retry_after);
    if next > now {
        return Err(Error::RateLimited(next - now));
    }
    config.token_retry_after = now + 300;
    persist(config)?;
    let token = provider.token(canceled)?;
    if canceled() {
        return Err(Error::Canceled);
    }
    let mut candidate = config.clone();
    candidate.user_token.zeroize();
    candidate.user_token = token.to_string();
    candidate.token_app_id = super::APP_ID.into();
    // Never before the one it replaces, even if the clock was moved back:
    // the settings keep the newest token.
    candidate.token_created = now.max(config.token_created);
    candidate.token_rejected = false;
    persist(&candidate)?;
    *config = candidate;
    Ok(())
}

fn prepare(
    provider: &Provider,
    config: &mut store::Config,
    canceled: &impl Fn() -> bool,
    persist: &impl Fn(&store::Config) -> Result<(), Error>,
) -> Result<(), Error> {
    let now = store::now();
    let retry = config.anonymous_retry_after;
    if retry > now {
        return Err(Error::RateLimited(retry - now));
    }
    if config.token_rejected && config.token_created.abs_diff(now) < TOKEN_REST {
        Err(Error::Auth)
    } else if config.token_rejected || !config.has_current_token() {
        generate(provider, config, canceled, persist)
    } else {
        Ok(())
    }
}

fn configure(config: &mut store::Config, action: ConfigAction) -> Result<Status, Error> {
    match action {
        ConfigAction::Reload => {}
        ConfigAction::Source(source) => {
            let mut candidate = config.clone();
            candidate.source = source;
            store::save(&candidate)?;
            *config = candidate;
        }
        ConfigAction::Fallback(source, enabled) => {
            let mut candidate = config.clone();
            candidate.set_fallback(source, enabled);
            store::save(&candidate)?;
            *config = candidate;
        }
    }
    Ok(config.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the settings of the desktop ask.
    fn resolve_sources(
        source: Source,
        fallbacks: [bool; 5],
        canceled: &impl Fn() -> bool,
        provisional: &dyn Fn(Arc<Lyrics>),
        fetch: impl FnMut(Source) -> Result<Arc<Lyrics>, Error>,
    ) -> Result<Arc<Lyrics>, Error> {
        let order = order_of(source, fallbacks);
        resolve_in_order(&order, Some(source), canceled, provisional, fetch)
    }

    #[test]
    fn an_order_of_ones_own_decides_which_lyrics_are_taken() {
        use Source::{Genius, Lrclib, NetEase, Vk};
        let plain = || Arc::new(crate::lyrics::test_data(3, false));
        let timed = || Arc::new(crate::lyrics::test_data(3, true));
        let search = |order: &[Source], has: &dyn Fn(Source) -> Result<Arc<Lyrics>, Error>| {
            let mut asked = Vec::new();
            let result = resolve_in_order(
                order,
                order.first().copied(),
                &|| false,
                &|_| (),
                |source| {
                    asked.push(source);
                    let mut found = has(source)?;
                    Arc::make_mut(&mut found).source = Some(source);
                    Ok(found)
                },
            );
            (result.map(|lyrics| lyrics.source), asked)
        };
        // The highest with timing, and nobody after it is asked.
        let all_timed = search(&[NetEase, Lrclib, Vk], &|_| Ok(timed()));
        assert_eq!(all_timed, (Ok(Some(NetEase)), vec![NetEase]));
        // Timing counts for more than the order; without any, the order does.
        let order = [Genius, Vk, Lrclib];
        let one_timed = search(&order, &|source| {
            Ok(if source == Lrclib { timed() } else { plain() })
        });
        assert_eq!(one_timed, (Ok(Some(Lrclib)), order.to_vec()));
        assert_eq!(search(&order, &|_| Ok(plain())).0, Ok(Some(Genius)));
        // Genius below plain lyrics has nothing better to offer.
        let below = search(&[Vk, Genius], &|_| Ok(plain()));
        assert_eq!(below, (Ok(Some(Vk)), vec![Vk]));
        assert_eq!(search(&[], &|_| Ok(timed())).0, Err(Error::NotFound));
        let refused = |source| {
            Err(if source == Vk {
                Error::NoSession
            } else {
                Error::Network
            })
        };
        assert_eq!(search(&[Vk, Lrclib], &refused).0, Err(Error::NoSession));
    }
    #[test]
    fn musixmatch_failures_that_may_pass_are_asked_again_but_refusals_are_not() {
        let delays = [Duration::ZERO; 2];
        let found = Arc::new(crate::lyrics::test_data(3, true));
        // A passing failure, then the lyrics.
        for passing in [Error::Network, Error::Format, Error::NotFound] {
            let mut calls = 0;
            let result = retry_transient(&delays, &|| false, || {
                calls += 1;
                if calls < 3 {
                    Err(passing)
                } else {
                    Ok(found.clone())
                }
            });
            assert_eq!(calls, 3, "{passing:?}");
            assert!(result.is_ok(), "{passing:?}");
        }
        // Three failures in a row: the last error goes on to the fallback.
        let mut calls = 0;
        let result = retry_transient(&delays, &|| false, || {
            calls += 1;
            Err(Error::NotFound)
        });
        assert_eq!((calls, result.unwrap_err()), (3, Error::NotFound));
        // Refusals are not asked again.
        for refusal in [
            Error::Auth,
            Error::Captcha,
            Error::RateLimited(60),
            Error::Restricted,
            Error::Canceled,
        ] {
            let mut calls = 0;
            let result = retry_transient(&delays, &|| false, || {
                calls += 1;
                Err(refusal)
            });
            assert_eq!((calls, result.unwrap_err()), (1, refusal));
        }
        // Found at once: one request.
        let mut calls = 0;
        assert!(
            retry_transient(&delays, &|| false, || {
                calls += 1;
                Ok(found.clone())
            })
            .is_ok()
        );
        assert_eq!(calls, 1);
        // A newer track cancels the wait.
        let mut calls = 0;
        let result = retry_transient(&[Duration::from_secs(60)], &|| true, || {
            calls += 1;
            Err(Error::Network)
        });
        assert_eq!((calls, result.unwrap_err()), (1, Error::Canceled));
    }

    /// Fallbacks by `Source::ALL`: VK, Musixmatch, LRCLIB, NetEase, Genius.
    fn only(genius: bool) -> [bool; 5] {
        [false, false, false, false, genius]
    }
    const ALL: [bool; 5] = [true; 5];

    #[test]
    fn genius_fallback_is_opt_in_runs_once_and_respects_cancellation() {
        let mut calls = Vec::new();
        let result = resolve_sources(Source::Vk, only(true), &|| false, &|_| {}, |source| {
            calls.push(source);
            match source {
                Source::Vk => Err(Error::NotFound),
                _ => Ok(Arc::new(super::super::test_data(2, false))),
            }
        })
        .unwrap();
        assert!(!result.synced);
        assert_eq!(calls, [Source::Vk, Source::Genius]);
        for (source, fallback, error, expected) in [
            (Source::Vk, false, Error::NotFound, vec![Source::Vk]),
            (Source::Genius, true, Error::NotFound, vec![Source::Genius]),
            (Source::Vk, true, Error::Canceled, vec![Source::Vk]),
        ] {
            calls.clear();
            assert_eq!(
                resolve_sources(source, only(fallback), &|| false, &|_| {}, |source| {
                    calls.push(source);
                    Err(error)
                })
                .unwrap_err(),
                error
            );
            assert_eq!(calls, expected);
        }
        assert_eq!(
            resolve_sources(Source::Vk, ALL, &|| true, &|_| {}, |_| panic!(
                "canceled work must not fetch"
            ))
            .unwrap_err(),
            Error::Canceled
        );
    }

    #[test]
    fn timed_lyrics_from_any_source_come_before_plain_ones() {
        for (source, other) in [
            (Source::Vk, Source::Musixmatch),
            (Source::Musixmatch, Source::Vk),
            (Source::Lrclib, Source::Vk),
        ] {
            let lrclib = (source != Source::Lrclib).then_some(Source::Lrclib);
            let synced_order: Vec<Source> = std::iter::once(source)
                .chain(
                    [
                        Source::Vk,
                        Source::Musixmatch,
                        Source::Lrclib,
                        Source::NetEase,
                    ]
                    .into_iter()
                    .filter(|asked| *asked != source),
                )
                .collect();
            // Each timed source in turn: the ones before it are asked, the
            // ones after it are not.
            for (index, timed) in synced_order.iter().enumerate() {
                let mut calls = Vec::new();
                let found = resolve_sources(source, ALL, &|| false, &|_| {}, |asked| {
                    calls.push(asked);
                    if asked == *timed {
                        Ok(Arc::new(super::super::test_data(2, true)))
                    } else {
                        Ok(Arc::new(super::super::test_data(5, false)))
                    }
                })
                .unwrap();
                assert!(found.synced, "{source:?} via {timed:?}");
                assert_eq!(calls, synced_order[..=index]);
            }
            // None timed: the first plain lyrics in that order, Genius unasked.
            let mut calls = Vec::new();
            let found = resolve_sources(source, ALL, &|| false, &|_| {}, |asked| {
                calls.push(asked);
                if asked == other {
                    Ok(Arc::new(super::super::test_data(3, false)))
                } else if Some(asked) == lrclib {
                    Ok(Arc::new(super::super::test_data(4, false)))
                } else {
                    Err(Error::NotFound)
                }
            })
            .unwrap();
            assert_eq!(found.lines.len(), 3, "{source:?}: the first plain in order");
            assert_eq!(calls, synced_order);
            // Nothing anywhere but Genius: Genius last; the chosen error kept.
            calls.clear();
            let found = resolve_sources(source, ALL, &|| false, &|_| {}, |asked| {
                calls.push(asked);
                match asked {
                    Source::Genius => Ok(Arc::new(super::super::test_data(6, false))),
                    asked if asked == source => Err(Error::Restricted),
                    _ => Err(Error::NotFound),
                }
            })
            .unwrap();
            assert_eq!(found.lines.len(), 6);
            assert_eq!(calls.last(), Some(&Source::Genius));
            let error = resolve_sources(source, ALL, &|| false, &|_| {}, |asked| {
                if asked == source {
                    Err(Error::Restricted)
                } else {
                    Err(Error::NotFound)
                }
            })
            .unwrap_err();
            assert_eq!(error, Error::Restricted);
        }
        // LRCLIB off: it is not asked.
        let mut calls = Vec::new();
        let _ = resolve_sources(
            Source::Vk,
            [true, true, false, true, true],
            &|| false,
            &|_| {},
            |asked| {
                calls.push(asked);
                Err(Error::NotFound)
            },
        );
        assert_eq!(
            calls,
            [
                Source::Vk,
                Source::Musixmatch,
                Source::NetEase,
                Source::Genius
            ]
        );
    }

    /// Runs a search over fake sources, as a fetch thread would; returns
    /// what the window is told. `track_changes` cancels it at that source.
    fn search(
        fresh: bool,
        source: Source,
        shared: &Shared,
        replies: &Receiver<Event>,
        track_changes: Option<Source>,
        mut found: impl FnMut(Source) -> Result<Arc<Lyrics>, Error>,
    ) -> Vec<Event> {
        let request = Fetch {
            id: shared.latest.load(Ordering::Acquire),
            query: synthetic_query(),
            vk: None,
            cancel: Arc::new(AtomicBool::new(false)),
            fresh,
            picked: None,
            order: None,
        };
        let stop = || shared.latest.load(Ordering::Acquire) != request.id;
        answer(shared, &request, &stop, |provisional| {
            resolve_sources(source, ALL, &stop, provisional, |asked| {
                if track_changes == Some(asked) {
                    shared.latest.fetch_add(1, Ordering::AcqRel);
                    return Err(Error::Canceled);
                }
                found(asked)
            })
        });
        replies.try_iter().collect()
    }

    fn synthetic_query() -> Query {
        Query {
            key: (42, 1),
            title: "Synthetic".into(),
            artist: "Test".into(),
            artists: "Test".into(),
            album: String::new(),
            duration: 180,
            speed_variant: false,
        }
    }

    fn synthetic_shared() -> (Shared, Receiver<Event>) {
        let (reply, replies) = mpsc::channel();
        let shared = Shared {
            jobs: Mutex::new(Jobs::default()),
            ready: Condvar::new(),
            config: Mutex::new(None),
            cache: Mutex::new(VecDeque::new()),
            latest: AtomicU64::new(1),
            canceled: AtomicBool::new(false),
            reply: Mutex::new(reply),
            told: Box::new(|| ()),
        };
        (shared, replies)
    }

    #[test]
    fn plain_lyrics_show_at_once_and_only_the_final_ones_are_kept() {
        let plain = Arc::new(super::super::test_data(5, false));
        let later = Arc::new(super::super::test_data(6, false));
        let timed = Arc::new(super::super::test_data(7, true));
        let kept = |shared: &Shared| -> Vec<Arc<Lyrics>> {
            let cache = shared.cache.lock().unwrap();
            cache.iter().map(|entry| entry.2.clone()).collect()
        };
        // Plain first, then a source with timing: shown at once, replaced.
        let (shared, replies) = synthetic_shared();
        let events = search(false, Source::Vk, &shared, &replies, None, |asked| {
            assert!(kept(&shared).is_empty(), "nothing kept before the end");
            match asked {
                Source::Vk => Ok(plain.clone()),
                Source::Musixmatch => Err(Error::NotFound),
                Source::Lrclib => Ok(timed.clone()),
                other => panic!("{other:?} asked after timed lyrics"),
            }
        });
        let [
            Event::Provisional { id: 1, lyrics, .. },
            Event::Lyrics {
                id: 1,
                result: Ok(result),
                ..
            },
        ] = events.as_slice()
        else {
            panic!("plain, then timed")
        };
        assert!(Arc::ptr_eq(lyrics, &plain) && Arc::ptr_eq(result, &timed));
        let cache = kept(&shared);
        assert!(cache.len() == 1 && Arc::ptr_eq(&cache[0], &timed));
        // Kept: no source is asked, nothing provisional.
        let events = search(false, Source::Vk, &shared, &replies, None, |_| {
            panic!("kept lyrics ask no source")
        });
        assert!(
            matches!(events.as_slice(), [Event::Lyrics { result: Ok(result), .. }]
            if Arc::ptr_eq(result, &timed))
        );

        // Nothing better anywhere: the same lyrics end the search, once,
        // whatever other plain ones were found; Genius is not asked.
        let (shared, replies) = synthetic_shared();
        let events = search(
            true,
            Source::Musixmatch,
            &shared,
            &replies,
            None,
            |asked| match asked {
                Source::Musixmatch => Err(Error::NotFound),
                Source::Vk => Ok(plain.clone()),
                Source::Lrclib => Ok(later.clone()),
                Source::NetEase => Err(Error::Network),
                Source::Genius => panic!("Genius asked after plain lyrics"),
            },
        );
        let [
            Event::Provisional { lyrics, .. },
            Event::Lyrics {
                result: Ok(result), ..
            },
        ] = events.as_slice()
        else {
            panic!("shown once, then settled")
        };
        assert!(Arc::ptr_eq(lyrics, &plain) && Arc::ptr_eq(result, &plain));
        let cache = kept(&shared);
        assert!(cache.len() == 1 && Arc::ptr_eq(&cache[0], &plain));

        // Timed at once, or plain from the last source: nothing provisional.
        for (first, last) in [(Some(&timed), None), (None, Some(&later))] {
            let (shared, replies) = synthetic_shared();
            let events = search(false, Source::Vk, &shared, &replies, None, |asked| {
                match asked {
                    Source::Vk => first.cloned(),
                    Source::NetEase => last.cloned(),
                    _ => None,
                }
                .ok_or(Error::NotFound)
            });
            assert!(matches!(
                events.as_slice(),
                [Event::Lyrics { result: Ok(_), .. }]
            ));
        }

        // The track changes while timed lyrics are looked for: no answer,
        // nothing kept.
        let (shared, replies) = synthetic_shared();
        let changes = Some(Source::Musixmatch);
        let events = search(false, Source::Vk, &shared, &replies, changes, |asked| {
            assert_eq!(asked, Source::Vk);
            Ok(plain.clone())
        });
        assert!(matches!(events.as_slice(), [Event::Provisional { .. }]));
        assert!(kept(&shared).is_empty());
        // It changed while the plain ones were on their way: not even those.
        let (shared, replies) = synthetic_shared();
        let events = search(false, Source::Vk, &shared, &replies, None, |_| {
            shared.latest.fetch_add(1, Ordering::AcqRel);
            Ok(plain.clone())
        });
        assert!(events.is_empty() && kept(&shared).is_empty());
    }

    #[test]
    fn a_picked_source_is_asked_alone_and_leaves_the_chosen_ones() {
        let mut status = store::Config::default().status();
        for source in Source::ALL {
            status.set_fallback(source, true);
        }
        let chosen = status.source;
        for picked in Source::ALL {
            let (source, fallbacks) = asked_sources(&status, Some(picked));
            // What it has is shown, timed or not, and nothing in its place.
            for answer in [Some(false), Some(true), None] {
                let mut calls = Vec::new();
                let found = resolve_sources(source, fallbacks, &|| false, &|_| {}, |asked| {
                    calls.push(asked);
                    answer
                        .map(|synced| Arc::new(super::super::test_data(2, synced)))
                        .ok_or(Error::NotFound)
                });
                assert_eq!(calls, [picked]);
                assert_eq!(found.ok().map(|lyrics| lyrics.synced), answer);
            }
        }
        assert_eq!(asked_sources(&status, None), (chosen, ALL));
    }

    #[test]
    fn selecting_sources_preserves_credentials_and_independent_backoff() {
        let mut config = store::Config::default();
        config.user_token = "synthetic-existing-token".into();
        config.anonymous_retry_after = store::now() + 300;
        configure(&mut config, ConfigAction::Source(Source::Vk)).unwrap();
        configure(&mut config, ConfigAction::Fallback(Source::Genius, true)).unwrap();
        assert_eq!(config.source, Source::Vk);
        assert!(config.fallback_to_genius);
        assert_eq!(config.status().request_retry_after, 0);
        assert_eq!(config.user_token, "synthetic-existing-token");
        assert!(config.anonymous_retry_after > store::now());
    }
    #[test]
    fn rapid_track_changes_keep_only_the_latest_fetch_and_configuration_cancels_old_work() {
        let (wake, _receive) = mpsc::sync_channel(1);
        let (reply, replies) = mpsc::channel();
        let shared = Arc::new(Shared {
            jobs: Mutex::new(Jobs::default()),
            ready: Condvar::new(),
            config: Mutex::new(None),
            cache: Mutex::new(VecDeque::new()),
            latest: AtomicU64::new(0),
            canceled: AtomicBool::new(false),
            reply: Mutex::new(reply),
            told: Box::new(|| ()),
        });
        let jobs = &shared.jobs;
        let service = Service {
            shared: shared.clone(),
            wake,
            replies,
        };
        let mut query = Query {
            key: (42, 1),
            title: "Synthetic".into(),
            artist: "Test".into(),
            artists: "Test".into(),
            album: String::new(),
            duration: 180,
            speed_variant: false,
        };
        let first = service.fetch(query.clone(), None, false, None);
        query.key.1 = 2;
        let last = service.fetch(query.clone(), None, false, None);
        assert!(last > first);
        let pending = jobs.lock().unwrap().fetch.take().unwrap();
        assert_eq!(pending.id, last);
        assert_eq!(pending.query, query);
        service.fetch(query, None, false, None);
        assert!(pending.cancel.load(Ordering::Acquire));
        service.configure(ConfigAction::Source(Source::Genius));
        assert!(jobs.lock().unwrap().fetch.is_none());
        assert!(matches!(
            jobs.lock().unwrap().config.back(),
            Some(ConfigAction::Source(Source::Genius))
        ));
    }
    #[test]
    fn a_search_stuck_on_its_source_holds_up_neither_settings_nor_the_next_search() {
        let service = Service::new(|| ()).unwrap();
        let wait = |until: &dyn Fn(&Event) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                while let Some(event) = service.poll() {
                    if until(&event) {
                        return true;
                    }
                }
                thread::sleep(Duration::from_millis(5));
            }
            false
        };
        assert!(wait(&|event| matches!(
            event,
            Event::Settings {
                completed: false,
                ..
            }
        )));
        // A fetch thread busy with a source that does not answer.
        service.shared.jobs.lock().unwrap().fetchers += 1;
        service.configure(ConfigAction::Source(Source::Genius));
        assert!(wait(&|event| matches!(
            event,
            Event::Settings { result: Ok(status), completed: true } if status.source == Source::Genius
        )));
        let query = Query {
            key: (42, 1),
            title: "Synthetic".into(),
            artist: "Test".into(),
            artists: "Test".into(),
            album: String::new(),
            duration: 180,
            speed_variant: false,
        };
        let id = service.fetch(query, None, false, None);
        assert!(wait(
            &|event| matches!(event, Event::Lyrics { id: answered, .. } if *answered == id)
        ));
        // Another thread took it; the stuck one was not waited for.
        assert_eq!(service.shared.jobs.lock().unwrap().fetchers, 2);
    }
    #[test]
    fn generation_and_credentials_respect_backoff_without_rotating_tokens_or_exposing_secrets() {
        let provider = Provider::new().unwrap();
        let mut config = store::Config::default();
        config.user_token = "synthetic-current-token".into();
        config.token_app_id = super::super::APP_ID.into();
        config.token_retry_after = store::now() + 300;
        assert!(matches!(
            generate(&provider, &mut config, &|| false, &|_| Ok(())),
            Err(Error::RateLimited(_))
        ));
        assert_eq!(config.user_token, "synthetic-current-token");
        // Moving away from the retired API must not reset an existing quota.
        config.token_app_id.clear();
        assert!(matches!(
            prepare(&provider, &mut config, &|| false, &|_| Ok(())),
            Err(Error::RateLimited(_))
        ));
        assert_eq!(config.user_token, "synthetic-current-token");
        // A refused old token is replaced, within the same quota; one made
        // just now is not.
        config.token_rejected = true;
        assert!(matches!(
            prepare(&provider, &mut config, &|| false, &|_| Ok(())),
            Err(Error::RateLimited(_))
        ));
        config.token_retry_after = 0;
        config.token_created = store::now();
        assert_eq!(
            prepare(&provider, &mut config, &|| false, &|_| Ok(())),
            Err(Error::Auth)
        );
        let public = format!("{:?}", config.status());
        assert!(!public.contains("synthetic"));
        assert_eq!(config.user_token, "synthetic-current-token");
    }

    /// Nothing in Settings renews the token: a refused one is replaced on
    /// the way, once, and only a refusal does it.
    #[test]
    fn a_refused_token_is_replaced_once_and_a_limit_or_challenge_keeps_it() {
        // What Musixmatch answers in turn; how many tokens and requests it
        // took, and the end.
        let run = |answers: &[Result<u8, Error>], canceled: bool| {
            let mut config = store::Config::default();
            let (mut tokens, mut asked) = (0, 0);
            let result = with_token(
                &mut config,
                &|| canceled,
                |config| {
                    if config.token_rejected {
                        tokens += 1;
                        config.token_rejected = false;
                    }
                    Ok(())
                },
                |_| {
                    asked += 1;
                    answers[asked - 1]
                },
            );
            (tokens, asked, result)
        };
        assert_eq!(run(&[Ok(7)], false), (0, 1, Ok(7)));
        assert_eq!(run(&[Err(Error::Auth), Ok(7)], false), (1, 2, Ok(7)));
        assert_eq!(
            run(&[Err(Error::Auth), Err(Error::Auth)], false),
            (1, 2, Err(Error::Auth))
        );
        assert_eq!(run(&[Err(Error::Auth)], true), (0, 1, Err(Error::Auth)));
        for refusal in [
            Error::Captcha,
            Error::RateLimited(60),
            Error::Restricted,
            Error::NotFound,
        ] {
            assert_eq!(run(&[Err(refusal)], false), (0, 1, Err(refusal)));
        }
    }

    /// Two switches changed while the settings thread is busy: both count.
    #[test]
    fn settings_changed_one_right_after_another_all_apply() {
        let service = Service::new(|| ()).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while service.shared.config.lock().unwrap().is_none() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        let busy = service.shared.config.lock().unwrap();
        service.configure(ConfigAction::Reload);
        thread::sleep(Duration::from_millis(50));
        service.configure(ConfigAction::Fallback(Source::Lrclib, false));
        service.configure(ConfigAction::Fallback(Source::NetEase, false));
        drop(busy);
        let off = || {
            let config = service.shared.config.lock().unwrap();
            let config = config.as_ref().unwrap().as_ref().unwrap();
            !config.fallback_to_lrclib && !config.fallback_to_netease
        };
        while !off() && Instant::now() < until {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(off());
    }
}
