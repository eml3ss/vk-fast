//! Shows folders in the system's file manager without holding up the window.

use std::io;
use std::path::Path;

/// Runs `job` on its own thread: a launcher can take seconds to answer. The
/// thread is not joined, as some launchers live as long as what they opened.
/// Tests never run it, so they open nothing on the real desktop.
pub(crate) fn in_background(job: impl FnOnce() + Send + 'static) {
    if cfg!(test) {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("vk-system-open".into())
        .spawn(job);
}

/// Opens `folder` in the file manager. Call it off the UI thread.
#[cfg(not(windows))]
pub(crate) fn open(folder: &Path) -> io::Result<()> {
    open::that(folder)
}

/// Opens `folder` in Explorer. `open::that` starts PowerShell first, which
/// alone takes a second or two, so Explorer is started directly. Its exit code
/// is 1 even on success, so nobody waits for it.
#[cfg(windows)]
pub(crate) fn open(folder: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;

    // Explorer shows Documents instead of failing on a folder that is gone.
    if !folder.is_dir() {
        return Err(io::ErrorKind::NotFound.into());
    }
    // Explorer does not take `/` as a separator; collecting puts `\` there.
    let folder: std::path::PathBuf = folder.components().collect();
    let explorer = std::env::var_os("SystemRoot").map_or_else(
        || "explorer.exe".into(),
        |root| Path::new(&root).join("explorer.exe"),
    );
    std::process::Command::new(explorer)
        .raw_arg(quoted(&folder))
        .spawn()
        .map(drop)
        .or_else(|_| open::that(&folder))
}

/// Explorer splits its command line at commas too, and `Command::arg` quotes
/// only spaces. A Windows path cannot hold a quote itself.
#[cfg(any(windows, test))]
fn quoted(folder: &Path) -> std::ffi::OsString {
    let mut argument = std::ffi::OsString::from("\"");
    argument.push(folder);
    argument.push("\"");
    argument
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_commas_and_spaces_stays_one_explorer_argument() {
        assert_eq!(
            quoted(Path::new(r"C:\Music, new\a,b")),
            r#""C:\Music, new\a,b""#
        );
    }
}
