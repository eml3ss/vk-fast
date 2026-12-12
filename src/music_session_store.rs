//! Private, account-bound profile and cookies of the application's VK session.
//!
//! The file is sealed (AES-256-GCM) with a random key kept in the system
//! keyring: Secret Service on Linux (GNOME Keyring, KWallet, KeePassXC and
//! others), Credential Manager on Windows. Without a keyring it is written
//! as before, readable only by its owner, and sealed once a keyring answers.
//! A sealed file whose key cannot be had is kept as it is, never replaced.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, PoisonError},
};

use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit, Payload},
};
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    model::{Profile, valid_cover_url},
    vk_tokens::{self, TokenSession},
    web_session::SessionCookie,
};

const MAX_BYTES: u64 = 128 * 1024;
/// A sealed file is base64 of the sealed record: a third larger.
const MAX_FILE_BYTES: u64 = MAX_BYTES * 3 / 2 + 1024;
const MAX_COOKIES: usize = 256;
// Serialize metadata updates with login/logout so a delayed refresh cannot
// recreate a deleted session or write over a different account's credentials.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

// No Debug implementation: tokens grant access to the account.
#[derive(Deserialize, Serialize)]
struct StoredTokens {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exchange_token: Option<String>,
}

impl Drop for StoredTokens {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(exchange) = &mut self.exchange_token {
            exchange.zeroize();
        }
    }
}

impl StoredTokens {
    fn from_session(tokens: &TokenSession) -> Self {
        Self {
            access_token: tokens.access_token.as_str().to_owned(),
            exchange_token: tokens
                .exchange_token
                .as_deref()
                .map(|token| token.as_str().to_owned()),
        }
    }

    fn to_session(&self) -> TokenSession {
        TokenSession {
            access_token: Zeroizing::new(self.access_token.clone()),
            exchange_token: self
                .exchange_token
                .as_ref()
                .map(|token| Zeroizing::new(token.clone())),
        }
    }

    fn is_valid(&self) -> bool {
        vk_tokens::valid_token(&self.access_token)
            && self
                .exchange_token
                .as_deref()
                .is_none_or(vk_tokens::valid_token)
    }
}

// No Debug implementation: cookies (legacy) and tokens grant access to the session.
#[derive(Deserialize, Serialize)]
struct StoredSession {
    format_version: u8,
    owner_id: i64,
    #[serde(default)]
    cookies: Vec<SessionCookie>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<Profile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tokens: Option<StoredTokens>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid saved VK music session")
}

/// The keyring entry of the key that seals the session file.
const KEY_SERVICE: &str = "VK Fast";
const KEY_USER: &str = "music-session-key";
/// Bound into every sealed file: a sealed blob from anything else never opens.
const SEALED_CONTEXT: &[u8] = b"vk-fast music session v2";

/// The session file is sealed, and its key is not in the keyring or the
/// keyring cannot be reached (none running, locked, access declined).
#[derive(Debug)]
struct KeyUnavailable;

impl std::fmt::Display for KeyUnavailable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The key of the saved VK session is unavailable")
    }
}

impl std::error::Error for KeyUnavailable {}

fn key_unavailable() -> io::Error {
    io::Error::other(KeyUnavailable)
}

/// The saved session is intact but sealed with a key the system keyring did
/// not give: unlocking the keyring brings it back.
pub fn is_key_unavailable(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<KeyUnavailable>())
}

/// Where the sealing key is kept. Tests use their own, never the system's.
trait Secrets: Send + Sync {
    fn read(&self) -> io::Result<Option<Zeroizing<String>>>;
    fn write(&self, secret: &str) -> io::Result<()>;
    fn delete(&self) -> io::Result<()>;
}

/// The system keyring, through `keyring-core`.
struct SystemSecrets {
    service: &'static str,
}

impl SystemSecrets {
    fn entry(&self) -> io::Result<keyring_core::Entry> {
        #[cfg(target_os = "linux")]
        let store: std::sync::Arc<keyring_core::CredentialStore> =
            zbus_secret_service_keyring_store::Store::new().map_err(io::Error::other)?;
        #[cfg(windows)]
        let store: std::sync::Arc<keyring_core::CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(io::Error::other)?;
        #[cfg(any(target_os = "linux", windows))]
        {
            keyring_core::Entry::new_in_store(&store, self.service, KEY_USER)
                .map_err(io::Error::other)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = self.service;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "No system keyring on this platform",
            ))
        }
    }
}

impl Secrets for SystemSecrets {
    fn read(&self) -> io::Result<Option<Zeroizing<String>>> {
        match self.entry()?.get_password() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(io::Error::other(error)),
        }
    }

    fn write(&self, secret: &str) -> io::Result<()> {
        self.entry()?.set_password(secret).map_err(io::Error::other)
    }

    fn delete(&self) -> io::Result<()> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(io::Error::other(error)),
        }
    }
}

/// How a save may get the key: any way off the UI thread, only from memory
/// on it (the keyring is D-Bus and may ask to be unlocked).
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyUse {
    Any,
    CachedOnly,
}

/// The sealing key, read from or put in the keyring once and then kept in
/// memory for the rest of the run.
struct Keys {
    secrets: Box<dyn Secrets>,
    cached: Mutex<Option<Zeroizing<[u8; 32]>>>,
}

static SYSTEM_KEYS: LazyLock<Keys> = LazyLock::new(|| {
    Keys::new(Box::new(SystemSecrets {
        service: KEY_SERVICE,
    }))
});

impl Keys {
    fn new(secrets: Box<dyn Secrets>) -> Self {
        Self {
            secrets,
            cached: Mutex::new(None),
        }
    }

    fn cached(&self) -> Option<Zeroizing<[u8; 32]>> {
        self.cached
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn remember(&self, key: &Zeroizing<[u8; 32]>) {
        *self.cached.lock().unwrap_or_else(PoisonError::into_inner) = Some(key.clone());
    }

    /// The key the keyring has, if it has one.
    fn existing(&self) -> io::Result<Option<Zeroizing<[u8; 32]>>> {
        if let Some(key) = self.cached() {
            return Ok(Some(key));
        }
        let Some(secret) = self.secrets.read()? else {
            return Ok(None);
        };
        let key = decode_key(&secret)?;
        self.remember(&key);
        Ok(Some(key))
    }

    /// The keyring's key, or a new one put there and read back first, so a
    /// keyring that quietly drops it never seals a file nobody can open.
    fn existing_or_new(&self) -> io::Result<Zeroizing<[u8; 32]>> {
        if let Some(key) = self.existing()? {
            return Ok(key);
        }
        let mut key = Zeroizing::new([0_u8; 32]);
        getrandom::fill(key.as_mut()).map_err(|_| io::Error::other("No random key"))?;
        let secret = Zeroizing::new(STANDARD.encode(key.as_ref()));
        self.secrets.write(&secret)?;
        match self.secrets.read()? {
            Some(stored) if stored.as_str() == secret.as_str() => {}
            _ => return Err(io::Error::other("The keyring did not keep the key")),
        }
        self.remember(&key);
        Ok(key)
    }

    fn for_save(&self, using: KeyUse) -> io::Result<Zeroizing<[u8; 32]>> {
        match using {
            KeyUse::Any => self.existing_or_new(),
            KeyUse::CachedOnly => self.cached().ok_or_else(key_unavailable),
        }
    }

    /// Delete the key from the keyring and from memory.
    fn forget(&self) -> io::Result<()> {
        *self.cached.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.secrets.delete()
    }
}

fn decode_key(secret: &str) -> io::Result<Zeroizing<[u8; 32]>> {
    let bytes = Zeroizing::new(STANDARD.decode(secret.trim()).map_err(|_| invalid())?);
    let mut key = Zeroizing::new([0_u8; 32]);
    if bytes.len() != key.len() {
        return Err(invalid());
    }
    key.copy_from_slice(&bytes);
    Ok(key)
}

/// `plain` sealed with `key`: a random nonce followed by the ciphertext.
fn seal(key: &[u8; 32], plain: &[u8]) -> io::Result<String> {
    let mut nonce = [0_u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| io::Error::other("No random nonce"))?;
    let cipher = Aes256Gcm::new(&(*key).into());
    let sealed = cipher
        .encrypt(
            &nonce.into(),
            Payload {
                msg: plain,
                aad: SEALED_CONTEXT,
            },
        )
        .map_err(|_| invalid())?;
    let mut blob = Vec::with_capacity(nonce.len() + sealed.len());
    blob.extend_from_slice(&nonce);
    blob.extend_from_slice(&sealed);
    Ok(STANDARD.encode(blob))
}

fn open(key: &[u8; 32], sealed: &str) -> io::Result<Zeroizing<Vec<u8>>> {
    let blob = STANDARD.decode(sealed).map_err(|_| invalid())?;
    if blob.len() < 12 + 16 {
        return Err(invalid());
    }
    let (nonce, sealed) = blob.split_at(12);
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| invalid())?;
    let cipher = Aes256Gcm::new(&(*key).into());
    cipher
        .decrypt(
            &nonce.into(),
            Payload {
                msg: sealed,
                aad: SEALED_CONTEXT,
            },
        )
        .map(Zeroizing::new)
        // Another key (the keyring entry replaced or deleted): the file is
        // kept as it is, as if the key were missing.
        .map_err(|_| key_unavailable())
}

/// The session file sealed with the keyring's key.
#[derive(Deserialize, Serialize)]
struct SealedSession {
    format_version: u8,
    sealed: String,
}

#[derive(Deserialize)]
struct FileFormat {
    format_version: u8,
}

fn allowed_domain(domain: &str) -> bool {
    matches!(
        domain,
        "vk.ru"
            | ".vk.ru"
            | "www.vk.ru"
            | ".www.vk.ru"
            | "vk.com"
            | ".vk.com"
            | "www.vk.com"
            | ".www.vk.com"
            | "login.vk.ru"
            | "login.vk.com"
    )
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn valid_cookie(cookie: &SessionCookie) -> bool {
    allowed_domain(&cookie.domain)
        && valid_name(&cookie.name)
        && cookie.value.len() <= 16 * 1024
        // RFC 6265 cookie-octet: exclude separators and header injection.
        && cookie.value.bytes().all(|byte| {
            matches!(byte, 0x21 | 0x23..=0x2b | 0x2d..=0x3a | 0x3c..=0x5b | 0x5d..=0x7e)
        })
        && cookie.path.starts_with('/')
        && cookie.path.len() <= 2048
        && !cookie.path.bytes().any(|byte| byte.is_ascii_control())
        && cookie.expires_unix.is_none_or(|expiry| expiry >= 0)
}

fn validate_session(
    owner_id: i64,
    cookies: &[SessionCookie],
    tokens: Option<&StoredTokens>,
) -> io::Result<()> {
    if owner_id <= 0 {
        return Err(invalid());
    }
    let has_cookies = !cookies.is_empty();
    let has_tokens = tokens.is_some();
    if !has_cookies && !has_tokens {
        return Err(invalid());
    }
    if has_cookies && (cookies.len() > MAX_COOKIES || !cookies.iter().all(valid_cookie)) {
        return Err(invalid());
    }
    if let Some(tokens) = tokens
        && !tokens.is_valid()
    {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(test)]
fn validate(owner_id: i64, cookies: &[SessionCookie]) -> io::Result<()> {
    if owner_id <= 0
        || cookies.is_empty()
        || cookies.len() > MAX_COOKIES
        || !cookies.iter().all(valid_cookie)
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_profile(owner_id: i64, profile: &Profile) -> io::Result<()> {
    if profile.id <= 0
        || profile.id != owner_id
        || profile.first_name.len() > 1024
        || profile.last_name.len() > 1024
        || profile
            .avatar_url
            .as_ref()
            .is_some_and(|url| valid_cover_url(url).is_none())
    {
        return Err(invalid());
    }
    Ok(())
}

fn session_path() -> io::Result<PathBuf> {
    #[cfg(windows)]
    {
        Ok(crate::app_paths::state_dir()?.join("music-session.json"))
    }
    #[cfg(not(windows))]
    {
        let state = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .map(|home| home.join(".local/state"))
            })
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "User state directory is unavailable",
                )
            })?;
        Ok(state.join("vk-fast/music-session.json"))
    }
}

fn checked_parent(path: &Path, create: bool) -> io::Result<&Path> {
    let parent = path.parent().ok_or_else(invalid)?;
    if create {
        fs::create_dir_all(parent)?;
    }
    let metadata = fs::symlink_metadata(parent)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if create {
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        } else if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Music session directory is not private",
            ));
        }
    }
    Ok(parent)
}

fn check_target(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            Ok(Some(metadata))
        }
        Ok(_) => Err(invalid()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn random_suffix() -> io::Result<String> {
    let mut bytes = [0_u8; 12];
    getrandom::fill(&mut bytes)
        .map_err(|_| io::Error::other("Music session temporary file name unavailable"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

struct TemporaryFile(Option<PathBuf>);
impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

fn sync_parent(parent: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = parent;
    Ok(())
}

#[cfg(test)]
fn save_at(path: &Path, owner_id: i64, cookies: &[SessionCookie], keys: &Keys) -> io::Result<()> {
    save_record_at(path, owner_id, cookies, None, None, keys, KeyUse::Any)
}

#[cfg(test)]
fn save_profile_at(
    path: &Path,
    profile: &Profile,
    cookies: &[SessionCookie],
    keys: &Keys,
    using: KeyUse,
) -> io::Result<()> {
    save_record_at(path, profile.id, cookies, Some(profile), None, keys, using)
}

fn save_token_profile_at(
    path: &Path,
    profile: &Profile,
    tokens: &TokenSession,
    keys: &Keys,
    using: KeyUse,
) -> io::Result<()> {
    let stored = StoredTokens::from_session(tokens);
    save_record_at(
        path,
        profile.id,
        &[],
        Some(profile),
        Some(&stored),
        keys,
        using,
    )
}

fn save_record_at(
    path: &Path,
    owner_id: i64,
    cookies: &[SessionCookie],
    profile: Option<&Profile>,
    tokens: Option<&StoredTokens>,
    keys: &Keys,
    using: KeyUse,
) -> io::Result<()> {
    validate_session(owner_id, cookies, tokens)?;
    if let Some(profile) = profile {
        validate_profile(owner_id, profile)?;
    }
    #[derive(Serialize)]
    struct BorrowedSession<'a> {
        format_version: u8,
        owner_id: i64,
        cookies: &'a [SessionCookie],
        #[serde(skip_serializing_if = "Option::is_none")]
        profile: Option<&'a Profile>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens: Option<&'a StoredTokens>,
    }
    let bytes = Zeroizing::new(
        serde_json::to_vec(&BorrowedSession {
            format_version: 1,
            owner_id,
            cookies,
            profile,
            tokens,
        })
        .map_err(|_| invalid())?,
    );
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let bytes = match keys.for_save(using) {
        Ok(key) => Zeroizing::new(
            serde_json::to_vec(&SealedSession {
                format_version: 2,
                sealed: seal(&key, &bytes)?,
            })
            .map_err(|_| invalid())?,
        ),
        Err(_) => {
            // As before the keyring: readable only by its owner.
            crate::diagnostics::event("session", "stored without keyring");
            bytes
        }
    };
    let parent = checked_parent(path, true)?;
    check_target(path)?;
    let (mut file, mut temporary) = loop {
        let temporary_path = parent.join(format!(".music-session-{}.tmp", random_suffix()?));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&temporary_path) {
            Ok(file) => break (file, TemporaryFile(Some(temporary_path))),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    file.write_all(&bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary.0.as_ref().ok_or_else(invalid)?, path)?;
    temporary.0 = None;
    sync_parent(parent)
}

#[cfg(test)]
fn load_at(path: &Path, owner_id: i64, keys: &Keys) -> io::Result<Option<Vec<SessionCookie>>> {
    if owner_id <= 0 {
        return Err(invalid());
    }
    let Some((session, _)) = load_record_at(path, keys)? else {
        return Ok(None);
    };
    if session.owner_id != owner_id {
        return Err(invalid());
    }
    Ok(Some(session.cookies))
}

/// The saved token session; a file from before the keyring is sealed now, if a
/// keyring answers (the record stays as it is otherwise). Legacy cookie-only
/// files are removed once opened so the user signs in once via QR.
fn restore_session_at(path: &Path, keys: &Keys) -> io::Result<Option<(Profile, TokenSession)>> {
    let Some((session, sealed)) = load_record_at(path, keys)? else {
        return Ok(None);
    };
    let Some(tokens) = &session.tokens else {
        let _ = clear_at(path);
        crate::diagnostics::event("session", "retired legacy cookie session");
        return Ok(None);
    };
    if !sealed && keys.existing_or_new().is_ok() {
        let resealed = save_record_at(
            path,
            session.owner_id,
            &[],
            session.profile.as_ref(),
            Some(tokens),
            keys,
            KeyUse::Any,
        )
        .is_ok();
        crate::diagnostics::event(
            "session",
            if resealed {
                "sealed with the keyring"
            } else {
                "not sealed"
            },
        );
    }
    Ok(session
        .profile
        .map(|profile| (profile, tokens.to_session())))
}

#[cfg(test)]
fn restore_profile_at(
    path: &Path,
    keys: &Keys,
) -> io::Result<Option<(Profile, Vec<SessionCookie>)>> {
    let Some((session, sealed)) = load_record_at(path, keys)? else {
        return Ok(None);
    };
    if !sealed && keys.existing_or_new().is_ok() {
        let _ = save_record_at(
            path,
            session.owner_id,
            &session.cookies,
            session.profile.as_ref(),
            session.tokens.as_ref(),
            keys,
            KeyUse::Any,
        );
    }
    if session.cookies.is_empty() {
        return Ok(None);
    }
    Ok(session.profile.map(|profile| (profile, session.cookies)))
}

/// The record and whether it was sealed.
fn load_record_at(path: &Path, keys: &Keys) -> io::Result<Option<(StoredSession, bool)>> {
    let Some(metadata) = check_target(path)? else {
        return Ok(None);
    };
    checked_parent(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Music session file is not private",
            ));
        }
    }
    if metadata.len() > MAX_FILE_BYTES {
        return Err(invalid());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    File::open(path)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(invalid());
    }
    let format: FileFormat = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let (bytes, sealed) = match format.format_version {
        1 if bytes.len() as u64 <= MAX_BYTES => (bytes, false),
        2 => {
            let file: SealedSession = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
            // A keyring that cannot be reached is the same as no key: the
            // file stays for when it can.
            let key = keys
                .existing()
                .map_err(|_| key_unavailable())?
                .ok_or_else(key_unavailable)?;
            (open(&key, &file.sealed)?, true)
        }
        _ => return Err(invalid()),
    };
    let session: StoredSession = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if session.format_version != 1 {
        return Err(invalid());
    }
    validate_session(session.owner_id, &session.cookies, session.tokens.as_ref())?;
    if let Some(profile) = &session.profile {
        validate_profile(session.owner_id, profile)?;
    }
    Ok(Some((session, sealed)))
}

fn clear_at(path: &Path) -> io::Result<()> {
    if check_target(path)?.is_none() {
        return Ok(());
    }
    let parent = checked_parent(path, false)?;
    fs::remove_file(path)?;
    sync_parent(parent)
}

/// Get the sealing key from the keyring (or put a new one there) ahead of a
/// save on the UI thread, which only takes it from memory. Called off the UI
/// thread; without a keyring the save writes the file as before.
pub fn prepare_key() -> bool {
    !cfg!(test) && SYSTEM_KEYS.existing_or_new().is_ok()
}

/// Save a verified profile alongside its OAuth tokens. Called on the UI thread:
/// it seals with the key [`prepare_key`] got.
pub fn save_token_profile(profile: &Profile, tokens: &TokenSession) -> io::Result<()> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    save_token_profile_at(
        &session_path()?,
        profile,
        tokens,
        &SYSTEM_KEYS,
        KeyUse::CachedOnly,
    )
}

fn update_profile_at(path: &Path, fresh: &Profile, keys: &Keys) -> io::Result<()> {
    validate_profile(fresh.id, fresh)?;
    let Some((session, _)) = load_record_at(path, keys)? else {
        return Ok(());
    };
    if session.owner_id != fresh.id {
        return Ok(());
    }
    let missing_profile = session.profile.is_none();
    let mut profile = session.profile.unwrap_or_else(|| fresh.clone());
    if profile.merge_metadata(fresh) || missing_profile {
        save_record_at(
            path,
            session.owner_id,
            &session.cookies,
            Some(&profile),
            session.tokens.as_ref(),
            keys,
            KeyUse::Any,
        )?;
    }
    Ok(())
}

/// Renewed OAuth tokens for the same, still signed-in account. A deleted
/// session is not recreated and another account's session is not touched.
fn update_tokens_at(
    path: &Path,
    owner_id: i64,
    tokens: &TokenSession,
    keys: &Keys,
) -> io::Result<()> {
    let stored = StoredTokens::from_session(tokens);
    validate_session(owner_id, &[], Some(&stored))?;
    let Some((session, _)) = load_record_at(path, keys)? else {
        return Ok(());
    };
    if session.owner_id != owner_id {
        return Ok(());
    }
    save_record_at(
        path,
        owner_id,
        &session.cookies,
        session.profile.as_ref(),
        Some(&stored),
        keys,
        KeyUse::Any,
    )
}

/// Called off the UI thread when `auth.refreshTokens` renews a token session.
pub fn update_tokens(owner_id: i64, tokens: &TokenSession) -> io::Result<()> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    update_tokens_at(&session_path()?, owner_id, tokens, &SYSTEM_KEYS)
}

#[cfg(test)]
fn update_cookies_at(
    path: &Path,
    owner_id: i64,
    cookies: &[SessionCookie],
    keys: &Keys,
) -> io::Result<()> {
    validate(owner_id, cookies)?;
    if !cookies.iter().any(|cookie| {
        matches!(cookie.name.as_str(), "remixsid" | "remixsid6") && !cookie.value.is_empty()
    }) {
        return Err(invalid());
    }
    let Some((session, _)) = load_record_at(path, keys)? else {
        return Ok(());
    };
    if session.owner_id != owner_id {
        return Ok(());
    }
    save_record_at(
        path,
        owner_id,
        cookies,
        session.profile.as_ref(),
        session.tokens.as_ref(),
        keys,
        KeyUse::Any,
    )
}

/// Update only a still-existing account. Called off the UI thread.
pub fn update_profile(fresh: &Profile) -> io::Result<()> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    update_profile_at(&session_path()?, fresh, &SYSTEM_KEYS)
}

/// Restores a saved token session; retires legacy cookie-only files on sight.
pub fn restore_session() -> io::Result<Option<(Profile, TokenSession)>> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    restore_session_at(&session_path()?, &SYSTEM_KEYS)
}

#[cfg(test)]
pub fn restore_profile() -> io::Result<Option<(Profile, Vec<SessionCookie>)>> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    restore_profile_at(&session_path()?, &SYSTEM_KEYS)
}

/// Delete data left by the retired website and VK ID sign-in methods: the
/// private webview profile (it held that browser's VK cookies) and the old
/// OAuth session file. Runs off the UI thread; failures are not fatal.
pub fn remove_retired_logins() {
    let Some(directory) = session_path()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned))
    else {
        return;
    };
    remove_retired_at(&directory);
}

fn remove_retired_at(directory: &Path) {
    let webview = directory.join("webview");
    // Never follow a link out of the application's own state directory.
    if fs::symlink_metadata(&webview).is_ok_and(|meta| meta.file_type().is_dir()) {
        let _ = fs::remove_dir_all(&webview);
    }
    let oauth = directory.join("session.json");
    if fs::symlink_metadata(&oauth).is_ok_and(|meta| meta.file_type().is_file()) {
        let _ = fs::remove_file(&oauth);
    }
}

/// Sign out: the file goes at once, the keyring's key in the background
/// (the keyring is D-Bus), unless a new sign-in saved a session meanwhile.
pub fn clear() -> io::Result<()> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    let path = session_path()?;
    clear_at(&path)?;
    // Tests never touch the system keyring.
    if !cfg!(test) {
        let _ = std::thread::Builder::new()
            .name("vk-session-key-forget".into())
            .spawn(move || {
                let _ = forget_key_at(&path, &SYSTEM_KEYS);
            });
    }
    Ok(())
}

/// Delete the sealing key, if there is still no session file to open.
fn forget_key_at(path: &Path, keys: &Keys) -> io::Result<()> {
    let _write = WRITE_LOCK.lock().map_err(|_| invalid())?;
    if check_target(path)?.is_some() {
        return Ok(());
    }
    let forgotten = keys.forget();
    crate::diagnostics::event(
        "session",
        if forgotten.is_ok() {
            "keyring key deleted"
        } else {
            "keyring key not deleted"
        },
    );
    forgotten
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A keyring in memory. `broken` answers nothing, like none running or a
    /// declined unlock; `drops_writes` accepts a key and keeps none.
    #[derive(Default)]
    struct MemorySecrets {
        secret: Mutex<Option<String>>,
        broken: bool,
        drops_writes: bool,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl MemorySecrets {
        fn call(&self) -> io::Result<()> {
            self.calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if self.broken {
                Err(io::Error::other("no keyring"))
            } else {
                Ok(())
            }
        }
    }

    impl Secrets for std::sync::Arc<MemorySecrets> {
        fn read(&self) -> io::Result<Option<Zeroizing<String>>> {
            self.call()?;
            Ok(self.secret.lock().unwrap().clone().map(Zeroizing::new))
        }
        fn write(&self, secret: &str) -> io::Result<()> {
            self.call()?;
            if !self.drops_writes {
                *self.secret.lock().unwrap() = Some(secret.to_owned());
            }
            Ok(())
        }
        fn delete(&self) -> io::Result<()> {
            self.call()?;
            *self.secret.lock().unwrap() = None;
            Ok(())
        }
    }

    fn keys_with(secrets: MemorySecrets) -> (Keys, std::sync::Arc<MemorySecrets>) {
        let secrets = std::sync::Arc::new(secrets);
        (Keys::new(Box::new(secrets.clone())), secrets)
    }

    fn keyring() -> Keys {
        keys_with(MemorySecrets::default()).0
    }

    fn no_keyring() -> Keys {
        keys_with(MemorySecrets {
            broken: true,
            ..Default::default()
        })
        .0
    }

    fn profile() -> Profile {
        Profile {
            id: 42,
            first_name: "Synthetic".into(),
            last_name: "User".into(),
            avatar_url: None,
        }
    }

    fn format_of(path: &Path) -> u64 {
        let value: serde_json::Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        value["format_version"].as_u64().unwrap()
    }

    #[test]
    fn a_sealed_file_shows_no_cookie_and_opens_only_with_its_key() {
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        let (keys, secrets) = keys_with(MemorySecrets::default());
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::Any).unwrap();
        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(format_of(&path), 2);
        for hidden in ["synthetic-cookie-value", "remixsid", "Synthetic", "vk.ru"] {
            assert!(!text.contains(hidden), "{hidden} is in the sealed file");
        }
        let (restored, cookies) = restore_profile_at(&path, &keys).unwrap().unwrap();
        assert_eq!(restored.first_name, "Synthetic");
        assert_eq!(cookies[0].value, "synthetic-cookie-value");
        // A fresh run reads the key from the keyring again.
        let (again, _) = keys_with(MemorySecrets {
            secret: Mutex::new(secrets.secret.lock().unwrap().clone()),
            ..Default::default()
        });
        assert_eq!(load_at(&path, 42, &again).unwrap().unwrap().len(), 1);
        // Another key, no key or no keyring: the file is kept, untouched.
        let (other, _) = keys_with(MemorySecrets::default());
        other.existing_or_new().unwrap();
        for keys in [other, keyring(), no_keyring()] {
            let Err(error) = restore_profile_at(&path, &keys) else {
                panic!("a sealed file opened without its key");
            };
            assert!(is_key_unavailable(&error), "{error}");
            assert!(!is_key_unavailable(&invalid()));
        }
        assert_eq!(fs::read(&path).unwrap(), bytes);
        // A tampered file does not open either.
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let mut sealed = STANDARD.decode(value["sealed"].as_str().unwrap()).unwrap();
        *sealed.last_mut().unwrap() ^= 1;
        value["sealed"] = STANDARD.encode(sealed).into();
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_at(&path, 42, &keys).is_err());
    }

    #[test]
    fn a_session_from_before_the_keyring_is_sealed_once_one_answers() {
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        save_profile_at(&path, &profile(), &fixture(), &no_keyring(), KeyUse::Any).unwrap();
        assert_eq!(format_of(&path), 1);
        assert!(
            String::from_utf8(fs::read(&path).unwrap())
                .unwrap()
                .contains("synthetic-cookie-value")
        );
        // Still no keyring: it restores and stays as it is.
        assert!(restore_profile_at(&path, &no_keyring()).unwrap().is_some());
        assert_eq!(format_of(&path), 1);
        let keys = keyring();
        let (restored, _) = restore_profile_at(&path, &keys).unwrap().unwrap();
        assert_eq!(restored.id, 42);
        assert_eq!(format_of(&path), 2);
        assert!(restore_profile_at(&path, &keys).unwrap().is_some());
        // A keyring that takes the key and keeps none never seals a file.
        let (dropping, _) = keys_with(MemorySecrets {
            drops_writes: true,
            ..Default::default()
        });
        let other = directory.0.join("other/music-session.json");
        save_profile_at(&other, &profile(), &fixture(), &dropping, KeyUse::Any).unwrap();
        assert_eq!(format_of(&other), 1);
    }

    #[test]
    fn the_ui_thread_save_never_asks_the_keyring() {
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        let (keys, secrets) = keys_with(MemorySecrets::default());
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::CachedOnly).unwrap();
        assert_eq!(secrets.calls.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(
            format_of(&path),
            1,
            "no key in memory yet: written as before"
        );
        keys.existing_or_new().unwrap();
        let asked = secrets.calls.load(std::sync::atomic::Ordering::Relaxed);
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::CachedOnly).unwrap();
        assert_eq!(
            secrets.calls.load(std::sync::atomic::Ordering::Relaxed),
            asked
        );
        assert_eq!(format_of(&path), 2);
    }

    #[test]
    fn signing_out_forgets_the_key_unless_a_new_session_was_saved() {
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        let (keys, secrets) = keys_with(MemorySecrets::default());
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::Any).unwrap();
        forget_key_at(&path, &keys).unwrap();
        assert!(
            secrets.secret.lock().unwrap().is_some(),
            "a session still needs it"
        );
        clear_at(&path).unwrap();
        forget_key_at(&path, &keys).unwrap();
        assert!(secrets.secret.lock().unwrap().is_none());
        assert!(keys.cached().is_none());
        // The next sign-in makes a new key.
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::Any).unwrap();
        assert_eq!(format_of(&path), 2);
        assert!(restore_profile_at(&path, &keys).unwrap().is_some());
    }

    /// The real Secret Service, in a private D-Bus session with its own
    /// keyring daemon (never the user's): see docs.
    #[test]
    #[ignore]
    fn isolated_system_keyring_keeps_and_forgets_the_key() {
        assert_eq!(
            std::env::var("VK_FAST_KEYRING_ISOLATED_TEST").as_deref(),
            Ok("1")
        );
        let keys = Keys::new(Box::new(SystemSecrets {
            service: "VK Fast isolated test",
        }));
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        save_profile_at(&path, &profile(), &fixture(), &keys, KeyUse::Any).unwrap();
        assert_eq!(format_of(&path), 2);
        let fresh = Keys::new(Box::new(SystemSecrets {
            service: "VK Fast isolated test",
        }));
        assert!(restore_profile_at(&path, &fresh).unwrap().is_some());
        clear_at(&path).unwrap();
        forget_key_at(&path, &fresh).unwrap();
        let after = Keys::new(Box::new(SystemSecrets {
            service: "VK Fast isolated test",
        }));
        assert!(after.existing().unwrap().is_none());
    }

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "vk-fast-music-session-test-{}",
                random_suffix().unwrap()
            ));
            fs::create_dir(&path).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
            }
            Self(path)
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> Vec<SessionCookie> {
        vec![SessionCookie {
            domain: ".vk.ru".into(),
            path: "/".into(),
            name: "remixsid".into(),
            value: "synthetic-cookie-value".into(),
            secure: true,
            expires_unix: Some(2_000_000_000),
        }]
    }

    #[test]
    fn renewed_cookies_update_only_the_same_still_saved_account() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        let profile = Profile {
            id: 42,
            first_name: "Synthetic".into(),
            last_name: "User".into(),
            avatar_url: None,
        };
        let mut renewed = fixture();
        renewed[0].value = "renewed-cookie-value".into();
        renewed.push(SessionCookie {
            domain: "vk.ru".into(),
            path: "/".into(),
            name: "remixnsid".into(),
            value: "synthetic-new".into(),
            secure: true,
            expires_unix: None,
        });
        // Signed out meanwhile: the session is not recreated.
        update_cookies_at(&path, 42, &renewed, &keys).unwrap();
        assert!(load_record_at(&path, &keys).unwrap().is_none());

        save_profile_at(&path, &profile, &fixture(), &keys, KeyUse::Any).unwrap();
        // Another account signed in meanwhile: its session is untouched.
        update_cookies_at(&path, 7, &renewed, &keys).unwrap();
        assert_eq!(
            load_at(&path, 42, &keys).unwrap().unwrap()[0].value,
            "synthetic-cookie-value"
        );

        update_cookies_at(&path, 42, &renewed, &keys).unwrap();
        let (restored, cookies) = restore_profile_at(&path, &keys).unwrap().unwrap();
        assert_eq!(restored.first_name, "Synthetic", "the profile is kept");
        assert_eq!(cookies.len(), 2);
        assert_eq!(cookies[0].value, "renewed-cookie-value");

        // A set without the sign-in cookie is never written.
        assert!(update_cookies_at(&path, 42, &renewed[1..], &keys).is_err());
        assert_eq!(load_at(&path, 42, &keys).unwrap().unwrap().len(), 2);
    }

    #[test]
    fn music_cache_is_private_account_bound_atomic_and_clearable() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        assert!(load_at(&path, 42, &keys).unwrap().is_none());
        let mut cookies = fixture();
        save_at(&path, 42, &cookies, &keys).unwrap();
        assert!(restore_profile_at(&path, &keys).unwrap().is_none());
        assert_eq!(
            load_at(&path, 42, &keys).unwrap().unwrap()[0].value,
            cookies[0].value
        );
        assert!(load_at(&path, 43, &keys).is_err());
        cookies[0].value = "synthetic-updated-cookie".into();
        save_at(&path, 42, &cookies, &keys).unwrap();
        assert_eq!(
            load_at(&path, 42, &keys).unwrap().unwrap()[0].value,
            cookies[0].value
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        clear_at(&path).unwrap();
        clear_at(&path).unwrap();
        assert!(load_at(&path, 42, &keys).unwrap().is_none());
    }

    #[test]
    fn verified_website_profile_restores_without_an_oauth_record() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("state/music-session.json");
        assert!(restore_profile_at(&path, &keys).unwrap().is_none());
        let profile = Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: "Пользователь".into(),
            avatar_url: Some("https://images.example.test/self.jpg".into()),
        };
        save_profile_at(&path, &profile, &fixture(), &keys, KeyUse::Any).unwrap();
        let (restored, cookies) = restore_profile_at(&path, &keys).unwrap().unwrap();
        assert_eq!(restored.id, profile.id);
        assert_eq!(restored.first_name, profile.first_name);
        assert_eq!(restored.last_name, profile.last_name);
        assert_eq!(restored.avatar_url, profile.avatar_url);
        assert_eq!(cookies[0].value, "synthetic-cookie-value");
        assert_eq!(load_at(&path, profile.id, &keys).unwrap().unwrap().len(), 1);
        assert!(load_at(&path, profile.id + 1, &keys).is_err());
    }

    #[test]
    fn retired_sign_in_data_is_removed_without_touching_the_music_session() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let state = directory.0.join("state");
        fs::create_dir_all(state.join("webview/profile")).unwrap();
        fs::write(state.join("webview/profile/Cookies"), "synthetic").unwrap();
        fs::write(state.join("session.json"), "{}").unwrap();
        let music = state.join("music-session.json");
        save_at(&music, 42, &fixture(), &keys).unwrap();
        remove_retired_at(&state);
        assert!(!state.join("webview").exists());
        assert!(!state.join("session.json").exists());
        assert!(load_at(&music, 42, &keys).unwrap().is_some());
        remove_retired_at(&state);
    }

    #[test]
    fn metadata_refresh_repairs_legacy_names_without_replacing_cookies_or_reviving_logout() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        let old = Profile {
            id: 42,
            first_name: "VK".into(),
            last_name: "42".into(),
            avatar_url: Some("https://images.example.test/cached.jpg".into()),
        };
        let fresh = Profile {
            id: 42,
            first_name: "Анна".into(),
            last_name: "Test".into(),
            avatar_url: None,
        };
        save_profile_at(&path, &old, &fixture(), &keys, KeyUse::Any).unwrap();
        update_profile_at(&path, &fresh, &keys).unwrap();
        let (saved, cookies) = restore_profile_at(&path, &keys).unwrap().unwrap();
        assert_eq!(saved.display_name(), "Анна Test");
        assert_eq!(saved.avatar_url, old.avatar_url);
        assert_eq!(cookies[0].value, "synthetic-cookie-value");
        let before = fs::read(&path).unwrap();
        for incoming in [
            old.clone(),
            Profile {
                first_name: String::new(),
                last_name: String::new(),
                ..old.clone()
            },
            Profile {
                id: 43,
                ..fresh.clone()
            },
        ] {
            update_profile_at(&path, &incoming, &keys).unwrap();
            assert_eq!(fs::read(&path).unwrap(), before);
        }
        clear_at(&path).unwrap();
        update_profile_at(&path, &fresh, &keys).unwrap();
        assert!(
            !path.exists(),
            "A late metadata reply must not recreate a signed-out session"
        );
        let other = Profile {
            id: 43,
            ..fresh.clone()
        };
        save_profile_at(&path, &other, &fixture(), &keys, KeyUse::Any).unwrap();
        update_profile_at(&path, &fresh, &keys).unwrap();
        assert_eq!(restore_profile_at(&path, &keys).unwrap().unwrap().0.id, 43);
    }

    #[test]
    fn foreign_or_oversized_website_profile_cannot_restore() {
        let keys = no_keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        let mut profile = Profile {
            id: 42,
            first_name: "Test".into(),
            last_name: String::new(),
            avatar_url: None,
        };
        save_profile_at(&path, &profile, &fixture(), &keys, KeyUse::Any).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["profile"]["id"] = serde_json::json!(43);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(restore_profile_at(&path, &keys).is_err());
        assert!(load_at(&path, 42, &keys).is_err());
        value["profile"]["id"] = serde_json::json!(42);
        value["profile"]["last_name"] = serde_json::json!("x".repeat(1025));
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(restore_profile_at(&path, &keys).is_err());
        profile.first_name = "x".repeat(1025);
        assert!(save_profile_at(&path, &profile, &fixture(), &keys, KeyUse::Any).is_err());
        profile.first_name.clear();
        profile.id = 0;
        assert!(save_profile_at(&path, &profile, &fixture(), &keys, KeyUse::Any).is_err());
    }

    #[test]
    fn only_vk_root_domains_and_safe_cookie_headers_are_accepted() {
        let mut cookies = fixture();
        for domain in ["id.vk.ru", "vk.ru.example.com", ".example.com", "VK.RU"] {
            cookies[0].domain = domain.into();
            assert!(validate(42, &cookies).is_err());
        }
        cookies[0].domain = ".vk.com".into();
        assert!(validate(42, &cookies).is_ok());
        cookies[0].value = "value\r\nHeader: injected".into();
        assert!(validate(42, &cookies).is_err());
        cookies[0].value = "safe".into();
        cookies[0].name = "name=value".into();
        assert!(validate(42, &cookies).is_err());
        assert!(validate(42, &[]).is_err());
    }

    #[test]
    fn malformed_foreign_and_oversized_music_cache_are_rejected() {
        let keys = no_keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        save_at(&path, 42, &fixture(), &keys).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["format_version"] = serde_json::json!(2);
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_at(&path, 42, &keys).is_err());
        value["format_version"] = serde_json::json!(1);
        value["cookies"][0]["domain"] = serde_json::json!("example.com");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load_at(&path, 42, &keys).is_err());
        fs::write(&path, vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        assert!(load_at(&path, 42, &keys).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_permissions_and_symlink_music_caches_are_rejected() {
        let keys = keyring();
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        let target = directory.0.join("real.json");
        save_at(&target, 42, &fixture(), &keys).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            matches!(load_at(&target, 42, &keys), Err(error) if error.kind() == io::ErrorKind::PermissionDenied)
        );
        symlink(&target, &path).unwrap();
        assert!(load_at(&path, 42, &keys).is_err());
        assert!(save_at(&path, 42, &fixture(), &keys).is_err());
        assert!(clear_at(&path).is_err());
    }

    #[test]
    fn token_session_roundtrips_sealed_updates_and_preserves_profile_and_account_bound() {
        let keys = keyring();
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        let profile = Profile {
            id: 42,
            first_name: "Ada".into(),
            last_name: "Lovelace".into(),
            avatar_url: None,
        };
        let initial = TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic-access-1".into()),
            exchange_token: Some(Zeroizing::new("synthetic-exchange-1".into())),
        };
        save_token_profile_at(&path, &profile, &initial, &keys, KeyUse::Any).unwrap();
        // Raw file must be sealed (format 2) and must never contain plaintext tokens.
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"format_version\":2"));
        assert!(!raw.contains("synthetic-access-1"));
        assert!(!raw.contains("synthetic-exchange-1"));

        match restore_session_at(&path, &keys).unwrap() {
            Some((restored_profile, restored_tokens)) => {
                assert_eq!(restored_profile.id, profile.id);
                assert_eq!(restored_profile.first_name, profile.first_name);
                assert_eq!(restored_profile.last_name, profile.last_name);
                assert_eq!(restored_profile.avatar_url, profile.avatar_url);
                assert_eq!(
                    restored_tokens.access_token.as_str(),
                    "vk1.a.synthetic-access-1"
                );
                assert_eq!(
                    restored_tokens
                        .exchange_token
                        .as_deref()
                        .map(String::as_str),
                    Some("synthetic-exchange-1")
                );
            }
            _ => panic!("expected restored token session"),
        }

        // Updating profile metadata preserves tokens.
        let refreshed_profile = Profile {
            id: 42,
            first_name: "Ada".into(),
            last_name: "Byron".into(),
            avatar_url: None,
        };
        update_profile_at(&path, &refreshed_profile, &keys).unwrap();
        match restore_session_at(&path, &keys).unwrap() {
            Some((p, t)) => {
                assert_eq!(p.last_name, "Byron");
                assert_eq!(t.access_token.as_str(), "vk1.a.synthetic-access-1");
            }
            _ => panic!("expected tokens preserved after profile update"),
        }

        // Updating tokens for the same owner succeeds; another owner is ignored.
        let renewed = TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic-access-2".into()),
            exchange_token: Some(Zeroizing::new("synthetic-exchange-2".into())),
        };
        update_tokens_at(&path, 99, &renewed, &keys).unwrap();
        match restore_session_at(&path, &keys).unwrap() {
            Some((_, t)) => {
                assert_eq!(t.access_token.as_str(), "vk1.a.synthetic-access-1");
            }
            _ => panic!("wrong owner update must be ignored"),
        }
        update_tokens_at(&path, 42, &renewed, &keys).unwrap();
        match restore_session_at(&path, &keys).unwrap() {
            Some((_, t)) => {
                assert_eq!(t.access_token.as_str(), "vk1.a.synthetic-access-2");
                assert_eq!(
                    t.exchange_token.as_deref().map(String::as_str),
                    Some("synthetic-exchange-2")
                );
            }
            _ => panic!("expected renewed tokens"),
        }

        // Invalid tokens are rejected; cleared sessions are never recreated by update_tokens.
        let invalid_tok = TokenSession {
            access_token: Zeroizing::new("bad token".into()),
            exchange_token: None,
        };
        assert!(update_tokens_at(&path, 42, &invalid_tok, &keys).is_err());
        clear_at(&path).unwrap();
        update_tokens_at(&path, 42, &renewed, &keys).unwrap();
        assert!(restore_session_at(&path, &keys).unwrap().is_none());
    }

    #[test]
    fn unsealed_token_session_reseals_and_legacy_cookie_sessions_retire_only_after_unlock() {
        let directory = TestDirectory::new();
        let path = directory.0.join("music-session.json");
        let profile = Profile {
            id: 42,
            first_name: "Ada".into(),
            last_name: "Lovelace".into(),
            avatar_url: None,
        };
        let tokens = TokenSession {
            access_token: Zeroizing::new("vk1.a.synthetic-unsealed".into()),
            exchange_token: None,
        };
        save_token_profile_at(&path, &profile, &tokens, &no_keyring(), KeyUse::Any).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("\"format_version\":1")
        );

        let live_keys = keyring();
        match restore_session_at(&path, &live_keys).unwrap() {
            Some((p, t)) => {
                assert_eq!(p.id, 42);
                assert_eq!(t.access_token.as_str(), "vk1.a.synthetic-unsealed");
            }
            _ => panic!("expected resealed token session"),
        }
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("\"format_version\":2")
        );

        // Sealed legacy cookie session stays intact while keyring is locked,
        // and is quietly removed once unlocked so the user signs in via QR.
        let cookie_path = directory.0.join("legacy-session.json");
        save_profile_at(&cookie_path, &profile, &fixture(), &live_keys, KeyUse::Any).unwrap();
        let locked = restore_session_at(&cookie_path, &no_keyring());
        assert!(matches!(locked, Err(error) if is_key_unavailable(&error)));
        assert!(cookie_path.exists());

        assert!(
            restore_session_at(&cookie_path, &live_keys)
                .unwrap()
                .is_none()
        );
        assert!(!cookie_path.exists());
    }
}
