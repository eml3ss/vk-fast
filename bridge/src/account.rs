//! The application's one object and whoever is signed in to it.
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak, atomic::AtomicBool, mpsc};

use vk_fast_core::{
    audio::{
        audio_cache::AudioCache,
        conductor::{Conductor, Library},
        play_order::TrackKey,
        playback::Player,
        pulse::Pulse,
    },
    diagnostics,
    model::{Profile, Track},
    vk::{
        api::{ApiClient, ApiError, MixTuning},
        music_session_store as store,
        tokens::{self, TokenSession},
    },
};

use crate::{
    Account, Events, Failure, ends_sign_in, home, language, lyrics::Words, off, other, player, say,
    settings::Settings,
};

/// How much of the phone the saved music may take.
pub(crate) const CACHE: u64 = 1024 * 1024 * 1024;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl From<&Profile> for Account {
    fn from(profile: &Profile) -> Self {
        Self {
            id: profile.id,
            name: profile.display_name(),
            avatar_url: profile.avatar_url.clone(),
        }
    }
}

/// A signed-in account with its client and its player.
pub(crate) struct Signed {
    pub owner: i64,
    pub client: ApiClient,
    pub conductor: Conductor,
    pub home: Mutex<home::Kept>,
    /// Held while VK is asked for Home.
    pub home_loading: Mutex<()>,
    /// Where the music that played is kept.
    pub cache: Option<AudioCache>,
    /// What played lately, once it is read.
    pub recent: Mutex<Option<Vec<Track>>>,
    pub playing: Mutex<player::Playing>,
    pub likes: Mutex<player::Likes>,
    pub pulse: Mutex<Pulse>,
    pub words: Words,
    /// The artists' pages on their way, to stop those that are left.
    pub artists_loading: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Stops the search that is on its way.
    pub searching: Mutex<Option<Arc<AtomicBool>>>,
    /// What plays as it was last written down.
    pub kept_place: Mutex<Option<(TrackKey, u64, usize)>>,
    /// The tracks whose menus were opened last.
    pub held: Mutex<HashMap<String, Track>>,
    /// What the listener chose for their own mix.
    pub tuning: Mutex<Option<MixTuning>>,
    /// The rest of the listener's own music is on its way.
    pub library_loading: AtomicBool,
    /// One check of the account at a time.
    checking: Mutex<()>,
}

impl Signed {
    fn new(
        owner: i64,
        tokens: TokenSession,
        events: Arc<dyn Events>,
        settings: &Settings,
    ) -> Result<Arc<Self>, Failure> {
        let client = ApiClient::new_token(tokens)?;
        // A test neither reads nor writes the user's music.
        let cache = (!vk_fast_core::TESTING)
            .then(|| AudioCache::open_lazy(settings.cache_limit).ok())
            .flatten();
        let player = match &cache {
            Some(cache) => Player::with_cache(cache.clone()),
            None => Player::new(),
        };
        // The phone has its own volume.
        player.set_volume(1.0);
        let library = Library {
            client: client.clone(),
            owner,
            cache: cache.clone(),
        };
        let (changed, changes) = mpsc::channel();
        let told = events.clone();
        let conductor = Conductor::new(player, library, move || {
            told.playback_changed();
            let _ = changed.send(());
        })
        .ok_or_else(|| {
            other(
                "Не удалось запустить аудиоплеер.",
                "Could not start the audio player.",
            )
        })?;
        let signed = Arc::new(Self {
            owner,
            client,
            conductor,
            home: Mutex::default(),
            home_loading: Mutex::default(),
            cache,
            recent: Mutex::default(),
            playing: Mutex::default(),
            likes: Mutex::default(),
            pulse: Mutex::default(),
            words: Words::new(events.clone()),
            artists_loading: Mutex::default(),
            searching: Mutex::default(),
            kept_place: Mutex::default(),
            held: Mutex::default(),
            tuning: Mutex::default(),
            library_loading: AtomicBool::new(false),
            checking: Mutex::default(),
        });
        signed.take_settings(settings);
        player::keep_going(Arc::downgrade(&signed), changes, events);
        Ok(signed)
    }

    /// The client once VK has confirmed whose it is; most of its calls are
    /// refused before that. Waits for the network.
    pub fn ready(&self) -> Result<&ApiClient, ApiError> {
        if !self.client.verified() {
            let _one = lock(&self.checking);
            if !self.client.verified() {
                let profile = self.client.refresh_profile(self.owner)?;
                let _ = store::update_profile(&profile);
            }
        }
        Ok(&self.client)
    }

    /// Asks VK and keeps the sign-in if VK renewed it meanwhile.
    pub fn ask<T>(
        &self,
        question: impl FnOnce(&ApiClient, i64, &AtomicBool) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let answer = self
            .ready()
            .and_then(|client| question(client, self.owner, &AtomicBool::new(false)))
            .map_err(|error| self.client.confirm_expired(self.owner, error));
        self.save_tokens();
        answer
    }

    pub fn save_tokens(&self) {
        if !vk_fast_core::TESTING
            && let Some(tokens) = self.client.take_token_update()
        {
            let saved = store::update_tokens(self.owner, &tokens).is_ok();
            diagnostics::event("session", &format!("tokens_saved ok={saved}"));
        }
    }
}

/// VK Fast without its screens. One for the whole run.
#[derive(uniffi::Object)]
pub struct VkFast {
    pub(crate) events: Arc<dyn Events>,
    signed: Mutex<Option<Arc<Signed>>>,
    pub(crate) settings: Mutex<Settings>,
    this: OnceLock<Weak<VkFast>>,
}

#[uniffi::export]
impl VkFast {
    /// `language`: "ru", or anything else for English.
    #[uniffi::constructor]
    pub fn new(version: String, language_code: String, events: Arc<dyn Events>) -> Arc<Self> {
        tokens::set_language(language(&language_code));
        if !vk_fast_core::TESTING {
            // Kept for the whole run, as the log names it at every start.
            let _ = diagnostics::init(Box::leak(version.into_boxed_str()), true);
        }
        let app = Arc::new(Self {
            events,
            signed: Mutex::default(),
            settings: Mutex::default(),
            this: OnceLock::new(),
        });
        let _ = app.this.set(Arc::downgrade(&app));
        app
    }

    /// The saved sign-in, or none. VK is not asked: it works without a
    /// network, and the account is checked with the first request.
    pub async fn restore(&self) -> Result<Option<Account>, Failure> {
        let app = self.strong()?;
        off("vk-restore", move || {
            let saved = store::restore_session().map_err(|error| {
                if store::is_key_unavailable(&error) {
                    Failure::Locked {
                        text: say(
                            "Связка ключей не открыла сохранённый вход. Разблокируйте телефон и попробуйте ещё раз.",
                            "The keychain did not open the saved sign-in. Unlock the phone and try again.",
                        ),
                    }
                } else {
                    other(
                        "Не удалось прочитать сохранённый вход.",
                        "Could not read the saved sign-in.",
                    )
                }
            })?;
            let Some((profile, tokens)) = saved else {
                return Ok(None);
            };
            app.accept(&profile, tokens)?;
            Ok(Some(Account::from(&profile)))
        })
        .await
    }

    /// Forgets the account and stops the music.
    pub fn sign_out(&self) {
        let signed = lock(&self.signed).take();
        if let Some(signed) = signed {
            signed.conductor.clear();
        }
        if !vk_fast_core::TESTING && store::clear().is_err() {
            diagnostics::event("session", "sign_out: the saved session stayed");
        }
    }
}

impl VkFast {
    pub(crate) fn strong(&self) -> Result<Arc<Self>, Failure> {
        self.this
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| other("Приложение закрывается.", "The application is closing."))
    }

    pub(crate) fn accept(&self, profile: &Profile, tokens: TokenSession) -> Result<(), Failure> {
        let signed = Signed::new(
            profile.id,
            tokens,
            self.events.clone(),
            &lock(&self.settings),
        )?;
        signed.recall_home();
        // Dropped after the lock: an old player waits for its threads.
        let old = lock(&self.signed).replace(signed);
        drop(old);
        Ok(())
    }

    pub(crate) fn signed(&self) -> Option<Arc<Signed>> {
        lock(&self.signed).clone()
    }

    /// Runs a request of the signed-in account on a thread of its own. One
    /// that finds the sign-in over ends it here too.
    pub(crate) async fn with_account<T: Send + 'static>(
        &self,
        name: &str,
        work: impl FnOnce(&Arc<Signed>) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, Failure> {
        let signed = self.signed().ok_or(Failure::from(ApiError::NoSession))?;
        let app = self.strong()?;
        off(name, move || {
            work(&signed).map_err(|error| {
                if ends_sign_in(&error) {
                    diagnostics::event("session", &format!("account_disconnected: {error:?}"));
                    app.sign_out();
                }
                error.into()
            })
        })
        .await
    }
}
