//! The token session: renewing tokens, checking the signed-in account
//! and confirming an expired sign-in.

use super::*;

impl ApiClient {
    /// Creates a client authenticated with a direct VK API token session.
    pub fn new_token(tokens: TokenSession) -> Result<Self, ApiError> {
        if !tokens.is_valid() {
            return Err(ApiError::NoSession);
        }
        let http = Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| ApiError::Network)?;
        Ok(Self {
            http,
            token_session: Arc::new(RwLock::new(tokens)),
            token_revision: Arc::new(AtomicU64::new(0)),
            token_saved: Arc::new(AtomicU64::new(0)),
            state: Arc::new(Mutex::new(State::default())),
            mix_gate: Arc::new(Mutex::new(())),
            key_gate: Arc::new(Mutex::new(())),
            renew_gate: Arc::new(Mutex::new(())),
        })
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic() -> Self {
        Self::new_token(TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic".into()),
            exchange_token: None,
        })
        .expect("synthetic token client")
    }

    /// Verified for `account`: requests for any other one fail unsent.
    #[cfg(any(test, feature = "testing"))]
    pub fn synthetic_for(account: i64) -> Self {
        let client = Self::synthetic();
        client.accept_profile(account).expect("synthetic account");
        client
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn set_test_access_key(&self, key: (i64, i64), access_key: &str) {
        let mut state = self.state.lock().unwrap();
        state.streams.insert(
            key,
            StreamInfo {
                access_key: Some(Zeroizing::new(access_key.to_owned())),
                ..StreamInfo::default()
            },
        );
    }

    /// The token session when `auth.refreshTokens` renewed it since last asked.
    pub fn take_token_update(&self) -> Option<TokenSession> {
        let revision = self.token_revision.load(Ordering::Acquire);
        if self.token_saved.swap(revision, Ordering::AcqRel) == revision {
            return None;
        }
        self.token_session.read().ok().map(|tokens| tokens.clone())
    }

    pub(super) fn current_token_session(&self) -> Result<TokenSession, ApiError> {
        self.token_session
            .read()
            .map(|tokens| tokens.clone())
            .map_err(|_| ApiError::NoSession)
    }

    pub(super) fn apply_renewed_tokens(
        &self,
        renewed: TokenSession,
    ) -> Result<MixSession, ApiError> {
        let token = renewed.access_token.clone();
        if let Ok(mut guard) = self.token_session.write() {
            *guard = renewed;
        }
        self.token_revision.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut state) = self.state.lock() {
            state.token_needs_refresh = false;
        }
        crate::diagnostics::event("session", "token_renewed");
        Ok(MixSession::with_token(token))
    }

    pub(super) fn refresh_token_session(&self, owner: i64) -> Result<MixSession, ApiError> {
        let rejected = self.current_token_session()?.access_token;
        // Workers that find the token expired at once renew it once.
        let _renewing = self.renew_gate.lock().map_err(|_| ApiError::Unverified)?;
        let current = self.current_token_session()?;
        if current.access_token != rejected {
            return Ok(MixSession::with_token(current.access_token));
        }
        let Some(exchange) = current.exchange_token.as_deref() else {
            return Err(ApiError::Expired);
        };
        match tokens::refresh_access_token(exchange, owner) {
            Ok(renewed) => self.apply_renewed_tokens(renewed),
            Err(error) => {
                let mapped = token_error_to_web(error);
                if mapped == ApiError::Expired
                    && let Ok(mut guard) = self.token_session.write()
                {
                    if guard.access_token != current.access_token {
                        return Ok(MixSession::with_token(guard.access_token.clone()));
                    }
                    // Revoked/invalid exchange token cannot succeed on a recheck.
                    guard.exchange_token = None;
                }
                Err(mapped)
            }
        }
    }

    /// The session for the next request once one was turned down as expired:
    /// a renewed token, or the same one when it cannot be renewed and VK
    /// still knows the account by it. Only then is the sign-in over.
    pub(super) fn renew_or_confirm(&self, owner: i64) -> Result<MixSession, ApiError> {
        match self.refresh_token_session(owner) {
            Err(ApiError::Expired) => {}
            other => return other,
        }
        let token = self.current_token_session()?.access_token;
        tokens::fetch_profile(&token, owner).map_err(token_error_to_web)?;
        if let Ok(mut state) = self.state.lock() {
            state.token_needs_refresh = false;
        }
        crate::diagnostics::event("session", "token_not_renewed; still works");
        Ok(MixSession::with_token(token))
    }

    pub(super) fn fetch_token_profile(&self, expected_id: i64) -> Result<Profile, ApiError> {
        if expected_id <= 0 {
            return Err(ApiError::WrongAccount);
        }
        let current = self.current_token_session()?;
        match tokens::fetch_profile(&current.access_token, expected_id) {
            Ok(profile) => Ok(profile),
            Err(error) => match token_error_to_web(error) {
                ApiError::Expired if current.exchange_token.is_some() => {
                    let renewed = self.refresh_token_session(expected_id)?;
                    tokens::fetch_profile(&renewed.token, expected_id).map_err(token_error_to_web)
                }
                other => Err(other),
            },
        }
    }

    /// Verify the current viewer, not the owner of a requested playlist.
    pub fn verify_owner(&self, expected_id: i64) -> Result<(), ApiError> {
        self.reset_verification()?;
        if expected_id <= 0 {
            return Err(ApiError::WrongAccount);
        }
        let profile = self.fetch_token_profile(expected_id)?;
        if profile.id != expected_id {
            return Err(ApiError::WrongAccount);
        }
        let tokens = self.current_token_session()?;
        self.accept_profile(profile.id)?;
        if let Ok(mut state) = self.state.lock()
            && state.verified_owner == Some(profile.id)
        {
            state.mix = Some(MixSession::with_token(tokens.access_token));
        }
        Ok(())
    }

    /// Recheck the viewer during a library refresh without discarding the
    /// current radio, prefetched audio, or another view's stream credentials.
    pub fn refresh_profile(&self, expected_owner: i64) -> Result<Profile, ApiError> {
        self.refresh_profile_request(expected_owner, || self.fetch_token_profile(expected_owner))
    }

    pub(super) fn refresh_profile_request(
        &self,
        expected_owner: i64,
        fetch: impl FnOnce() -> Result<Profile, ApiError>,
    ) -> Result<Profile, ApiError> {
        let invalidate = |state: &mut State| {
            state.verified_owner = None;
            state.generation = state.generation.wrapping_add(1);
            state.streams.clear();
            state.mix = None;
        };
        let (generation, previous_owner) = {
            let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
            if expected_owner <= 0
                || state
                    .verified_owner
                    .is_some_and(|owner| owner != expected_owner)
            {
                invalidate(&mut state);
                return Err(ApiError::WrongAccount);
            }
            (state.generation, state.verified_owner)
        };
        let response = fetch();
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        if state.generation != generation || state.verified_owner != previous_owner {
            return Err(ApiError::Unverified);
        }
        match response {
            Ok(profile) if profile.id == expected_owner => {
                if previous_owner.is_none() {
                    // Only an initial verification starts a new generation.
                    invalidate(&mut state);
                    state.verified_owner = Some(expected_owner);
                }
                Ok(profile)
            }
            Ok(_) => {
                invalidate(&mut state);
                Err(ApiError::WrongAccount)
            }
            Err(
                error @ (ApiError::Expired
                | ApiError::NoSession
                | ApiError::WrongAccount
                | ApiError::Unverified),
            ) => {
                invalidate(&mut state);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    /// Before the app signs out on `Expired`, ask the website's own viewer page
    /// whether the session really ended. A redirect or relogin code from one
    /// music request is also how VK reports anti-bot checks and transient
    /// failures. Call it on a worker thread: it may perform one HTTP request.
    pub fn confirm_expired(&self, owner: i64, error: ApiError) -> ApiError {
        if error != ApiError::Expired {
            return error;
        }
        self.confirm_expired_request(owner, || self.fetch_token_profile(owner))
    }

    pub(super) fn confirm_expired_request(
        &self,
        owner: i64,
        fetch: impl FnOnce() -> Result<Profile, ApiError>,
    ) -> ApiError {
        let result = fetch();
        let outcome = match &result {
            Ok(profile) if profile.id == owner && owner > 0 => {
                // A failed viewer refresh may have invalidated verification;
                // restore it only when nothing else verified meanwhile.
                let restored = self.state.lock().is_ok_and(|mut state| {
                    if state.verified_owner.is_none() {
                        state.verified_owner = Some(owner);
                        state.generation = state.generation.wrapping_add(1);
                        state.streams.clear();
                        state.mix = None;
                    }
                    state.verified_owner == Some(owner)
                });
                if restored {
                    ApiError::Temporary
                } else {
                    ApiError::WrongAccount
                }
            }
            Ok(_) => ApiError::WrongAccount,
            Err(error @ (ApiError::Expired | ApiError::NoSession)) => error.clone(),
            // Network failures, anti-bot checks or an unreadable page do not
            // prove a sign-out; keep the session and report the failure.
            Err(ApiError::Unverified | ApiError::Format) => ApiError::Temporary,
            Err(other) => other.clone(),
        };
        crate::diagnostics::event("session", &format!("expired_recheck result={outcome:?}"));
        outcome
    }

    pub(super) fn reset_verification(&self) -> Result<(), ApiError> {
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        state.verified_owner = None;
        state.generation = state.generation.wrapping_add(1);
        state.streams.clear();
        state.mix = None;
        Ok(())
    }

    pub(super) fn accept_profile(&self, id: i64) -> Result<(), ApiError> {
        if id <= 0 {
            return Err(ApiError::Expired);
        }
        let mut state = self.state.lock().map_err(|_| ApiError::Unverified)?;
        state.verified_owner = Some(id);
        state.generation = state.generation.wrapping_add(1);
        state.streams.clear();
        state.mix = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
