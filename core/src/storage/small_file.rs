//! Small files with the user's own choices (blocked artists, local likes, the
//! order of rows), read once at start and then written back as a whole. What
//! could not be read must not be lost to the next save.
use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

/// What `read` finds at `path`; empty when there is no file. One a backup
/// restored with open permissions is made private again; one that still does
/// not load is set aside beside its old place.
pub fn load<T: Default>(path: &Path, read: impl Fn(&Path) -> io::Result<T>) -> T {
    let error = match read(path) {
        Ok(value) => return value,
        Err(error) => error,
    };
    if error.kind() == io::ErrorKind::PermissionDenied
        && make_private(path).is_ok()
        && let Ok(value) = read(path)
    {
        return value;
    }
    let kept = set_aside(path).is_ok();
    crate::diagnostics::event("storage", &format!("small file not read; set_aside={kept}"));
    T::default()
}

#[cfg(unix)]
fn make_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // Never through a link: that would change something else.
    if !fs::symlink_metadata(parent)?.is_dir() || !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn make_private(_: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

fn set_aside(path: &Path) -> io::Result<PathBuf> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut name = path
        .file_name()
        .ok_or(io::ErrorKind::InvalidInput)?
        .to_owned();
    name.push(".unreadable");
    let free = (1..100)
        .map(|number| {
            let mut name = name.clone();
            if number > 1 {
                name.push(format!("-{number}"));
            }
            path.with_file_name(name)
        })
        .find(|candidate| fs::symlink_metadata(candidate).is_err())
        .ok_or(io::ErrorKind::AlreadyExists)?;
    fs::rename(path, &free)?;
    Ok(free)
}

/// The saves of one file, each on its own thread: an older state never
/// replaces a newer one.
#[derive(Default)]
pub struct Saves {
    taken: AtomicU64,
    written: Mutex<u64>,
}

/// One save's place in line, taken where the state is.
pub struct Turn {
    saves: &'static Saves,
    number: u64,
}

impl Saves {
    pub const fn new() -> Self {
        Self {
            taken: AtomicU64::new(0),
            written: Mutex::new(0),
        }
    }

    pub fn turn(&'static self) -> Turn {
        Turn {
            saves: self,
            number: self.taken.fetch_add(1, Ordering::Relaxed) + 1,
        }
    }
}

impl Turn {
    pub fn save(self, write: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut written = self
            .saves
            .written
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.number < *written {
            return Ok(());
        }
        write()?;
        *written = self.number;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(path: &Path) -> io::Result<Vec<u32>> {
        match fs::read(path) {
            Ok(bytes) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                }
                serde_json::from_slice(&bytes).map_err(|_| io::ErrorKind::InvalidData.into())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    #[test]
    fn a_file_that_does_not_load_is_kept_beside() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("likes.json");
        assert!(load(&path, read).is_empty());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
        for (text, kept) in [
            ("[1, 2", "likes.json.unreadable"),
            ("[3,", "likes.json.unreadable-2"),
        ] {
            fs::write(&path, text).unwrap();
            assert!(load(&path, read).is_empty());
            assert!(!path.exists());
            let kept = fs::read_to_string(directory.path().join(kept)).unwrap();
            assert_eq!(kept, text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_restored_with_open_permissions_is_read() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("likes.json");
        fs::write(&path, "[1, 2]").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load(&path, read), [1, 2]);
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn an_older_state_never_replaces_a_newer_one() {
        static SAVES: Saves = Saves::new();
        let (older, newer) = (SAVES.turn(), SAVES.turn());
        let mut file = 0;
        newer
            .save(|| {
                file = 2;
                Ok(())
            })
            .unwrap();
        older
            .save(|| {
                file = 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(file, 2);
    }
}
