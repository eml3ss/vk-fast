// SPDX-License-Identifier: GPL-3.0-only
//! VK Fast's core as the phone applications see it. Their screens are native
//! (Swift on iOS, in `ios/`); everything else happens here and in
//! `vk-fast-core`. What crosses the bridge is what the screens show: tokens,
//! access keys and audio links stay on this side, and the screens name
//! things by the ids given to them.
//!
//! Calls marked `async` do their work on a thread of their own; the others
//! return at once and may be made on the main thread.

mod account;
mod artist;
mod home;
mod library;
mod lyrics;
mod mix_setup;
mod player;
mod resume;
mod search;
mod settings;
mod sign_in;
mod song;

pub use account::VkFast;

use vk_fast_core::{i18n::Language, vk::api::ApiError, vk::tokens};

uniffi::setup_scaffolding!();

/// Who is signed in.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct Account {
    pub id: i64,
    pub name: String,
    pub avatar_url: Option<String>,
}

/// Why something did not work, in the language of the interface.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Error)]
pub enum Failure {
    /// The sign-in is over: the sign-in screen is next.
    SignedOut { text: String },
    /// The saved sign-in is intact, but the keychain did not open it.
    Locked { text: String },
    /// `again`: the same may well work a little later.
    Other { text: String, again: bool },
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignedOut { text } | Self::Locked { text } | Self::Other { text, .. } => {
                f.write_str(text)
            }
        }
    }
}

impl std::error::Error for Failure {}

impl From<ApiError> for Failure {
    fn from(error: ApiError) -> Self {
        let text = error.localized(tokens::language());
        if ends_sign_in(&error) {
            Self::SignedOut { text }
        } else {
            let again = error.passes()
                || matches!(
                    error,
                    ApiError::Network | ApiError::Timeout | ApiError::Http(500..=599)
                );
            Self::Other { text, again }
        }
    }
}

fn ends_sign_in(error: &ApiError) -> bool {
    matches!(
        error,
        ApiError::Expired | ApiError::NoSession | ApiError::WrongAccount
    )
}

fn say(russian: &'static str, english: &'static str) -> String {
    tokens::language().text(russian, english).to_owned()
}

fn other(russian: &'static str, english: &'static str) -> Failure {
    Failure::Other {
        text: say(russian, english),
        again: true,
    }
}

fn language(code: &str) -> Language {
    Language::from_code(code).unwrap_or(Language::English)
}

/// What the application is told, from any thread.
#[uniffi::export(with_foreign)]
pub trait Events: Send + Sync {
    /// `VkFast::now` says something else, except for the position moving on.
    fn playback_changed(&self);
    /// An opened page has more songs, or all of them: `VkFast::page`.
    fn page_changed(&self, id: String);
    /// `VkFast::lyrics` says something else.
    fn lyrics_changed(&self);
    /// VK ended the sign-in.
    fn signed_out(&self, text: String);
}

/// Runs `work` on a thread of its own: the core waits for the network there.
async fn off<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    let (done, result) = futures_channel::oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let _ = done.send(work());
        })
        .map_err(|_| other("Не удалось начать загрузку.", "Could not start loading."))?;
    result
        .await
        .unwrap_or_else(|_| Err(other("Загрузка прервалась.", "Loading was interrupted.")))
}
