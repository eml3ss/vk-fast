//! The VK client: API transport, pacing, sign-in and the saved session.

pub(crate) mod api;
pub(crate) mod artist_catalog;
pub(crate) mod artist_releases;
pub(crate) mod audio_upload;
pub(crate) mod client_platform;
pub(crate) mod http;
pub(crate) mod music_session_store;
pub(crate) mod pace;
pub(crate) mod password_auth;
pub(crate) mod qr_auth;
pub(crate) mod release_info;
pub(crate) mod tokens;
