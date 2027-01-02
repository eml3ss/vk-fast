//! This device's own key and the devices it is paired with, in a file only
//! the user can read. It holds nothing of the VK account.
use super::{link, wire::Kind};
use crate::storage::small_file;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    net::SocketAddrV4,
    path::Path,
};

const VERSION: u32 = 1;
const MAX_BYTES: u64 = 256 * 1024;
pub(super) const MAX_DEVICES: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Device {
    /// Its public key, in Base64.
    pub key: String,
    pub name: String,
    pub kind: Kind,
    /// Where it was last seen.
    pub address: Option<SocketAddrV4>,
}

impl Device {
    pub(super) fn id(&self) -> Option<String> {
        STANDARD.decode(&self.key).ok().map(|key| id(&key))
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Stored {
    version: u32,
    private: String,
    public: String,
    devices: Vec<Device>,
}

#[derive(Clone)]
pub(super) struct Book {
    pub private: Vec<u8>,
    pub public: Vec<u8>,
    pub devices: Vec<Device>,
}

/// A device's name among devices: short, and the same for the same key.
pub(super) fn id(public: &[u8]) -> String {
    Sha256::digest(public)[..12]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) fn key_text(public: &[u8]) -> String {
    STANDARD.encode(public)
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn read(path: &Path) -> io::Result<Option<Book>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(invalid());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    let stored: Stored = serde_json::from_slice(&fs::read(path)?).map_err(|_| invalid())?;
    let key = |text: &str| {
        STANDARD
            .decode(text)
            .ok()
            .filter(|key| key.len() == 32)
            .ok_or_else(invalid)
    };
    if stored.version != VERSION {
        return Err(invalid());
    }
    let mut devices = stored.devices;
    devices.retain(|device| key(&device.key).is_ok());
    devices.truncate(MAX_DEVICES);
    Ok(Some(Book {
        private: key(&stored.private)?,
        public: key(&stored.public)?,
        devices,
    }))
}

/// What the file has. The first time, and when it cannot be read (it is set
/// aside then), this device gets a new key.
pub(super) fn load(path: &Path) -> io::Result<Book> {
    if let Some(book) = small_file::load(path, read) {
        return Ok(book);
    }
    let (private, public) = link::new_key()?;
    let book = Book {
        private,
        public,
        devices: Vec::new(),
    };
    save(path, &book)?;
    Ok(book)
}

pub(super) fn save(path: &Path, book: &Book) -> io::Result<()> {
    let stored = Stored {
        version: VERSION,
        private: STANDARD.encode(&book.private),
        public: STANDARD.encode(&book.public),
        devices: book.devices.clone(),
    };
    let bytes = serde_json::to_vec(&stored).map_err(|_| invalid())?;
    let folder = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(folder)?;
    // Only the user may read it: so temporary files are made.
    let mut file = tempfile::NamedTempFile::new_in(folder)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}
