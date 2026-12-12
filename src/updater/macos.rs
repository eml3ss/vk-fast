//! macOS updates: the release's universal DMG carries `VK Fast.app`. Its code
//! signature seals the whole bundle, so the bundle is replaced as a whole and
//! the previous one is kept until the new version confirms its start.
use super::*;
use std::{process::Command, thread, time::Instant};

/// The bundle's executable, relative to the bundle.
pub(super) const EXECUTABLE: &str = "Contents/MacOS/vk-fast";
/// Every file of our bundle; anything else makes the package invalid.
/// The link helper (`link_router`), a bundle inside the bundle.
const HELPER_EXECUTABLE: &str = "Contents/Helpers/VK Fast Links.app/Contents/MacOS/vk-fast-links";
const BUNDLE_FILES: [&str; 8] = [
    "Contents/Info.plist",
    "Contents/MacOS/vk-fast",
    "Contents/Resources/VkFast.icns",
    "Contents/_CodeSignature/CodeResources",
    "Contents/Helpers/VK Fast Links.app/Contents/Info.plist",
    HELPER_EXECUTABLE,
    "Contents/Helpers/VK Fast Links.app/Contents/Resources/VkFast.icns",
    "Contents/Helpers/VK Fast Links.app/Contents/_CodeSignature/CodeResources",
];
const MAX_RESOURCE: u64 = 8 * 1024 * 1024;
const BUNDLE_NAME: &str = "VK Fast.app";

/// The running app bundle: the executable must sit at its usual place inside
/// a `.app` folder. A binary started outside a bundle cannot update itself.
pub(super) fn current_bundle() -> Result<PathBuf, Error> {
    let executable = fs::canonicalize(std::env::current_exe()?)?;
    let bundle = executable
        .ancestors()
        .nth(3)
        .ok_or(Error::Helper)?
        .to_path_buf();
    if executable != bundle.join(EXECUTABLE)
        || bundle.extension().and_then(|extension| extension.to_str()) != Some("app")
    {
        return Err(Error::Helper);
    }
    Ok(bundle)
}

/// Copies the bundle out of the downloaded (already verified) disk image into
/// `stage/next.app` and checks it. Returns the digest of its executable.
pub(super) fn extract_bundle(image: &Path, stage: &Path) -> Result<String, Error> {
    let volume = stage.join("volume");
    fs::create_dir(&volume)?;
    let attached = Command::new("/usr/bin/hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-quiet"])
        .arg("-mountpoint")
        .arg(&volume)
        .arg(image)
        .status()
        .map_err(|_| Error::InvalidPackage)?;
    if !attached.success() {
        return Err(Error::InvalidPackage);
    }
    let copied = (|| {
        let source = volume.join(BUNDLE_NAME);
        plain(&source, true).map_err(|_| Error::InvalidPackage)?;
        copy_bundle(&source, &stage.join("next.app"))
    })();
    let detached = Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet"])
        .arg(&volume)
        .status();
    if !detached.is_ok_and(|status| status.success()) {
        let _ = Command::new("/usr/bin/hdiutil")
            .args(["detach", "-force", "-quiet"])
            .arg(&volume)
            .status();
    }
    copied?;
    let _ = fs::remove_dir(&volume);
    check_bundle(&stage.join("next.app"))
}

fn copy_bundle(from: &Path, to: &Path) -> Result<(), Error> {
    let status = Command::new("/usr/bin/ditto")
        .arg(from)
        .arg(to)
        .status()
        .map_err(|_| Error::Disk)?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::Disk)
    }
}

/// Exactly our files, no links or other entries, a Mach-O executable and an
/// intact code signature. Returns the digest of the executable.
fn check_bundle(bundle: &Path) -> Result<String, Error> {
    plain(bundle, true).map_err(|_| Error::InvalidPackage)?;
    let mut found = Vec::new();
    collect(bundle, "", &mut found, 0)?;
    found.sort();
    let mut expected = BUNDLE_FILES.map(String::from).to_vec();
    expected.sort();
    if found != expected {
        return Err(Error::InvalidPackage);
    }
    for file in BUNDLE_FILES {
        let limit = if file == EXECUTABLE || file == HELPER_EXECUTABLE {
            MAX_EXECUTABLE
        } else {
            MAX_RESOURCE
        };
        let size = fs::symlink_metadata(bundle.join(file))?.len();
        if !(1..=limit).contains(&size) {
            return Err(Error::InvalidPackage);
        }
    }
    validate_macho(&bundle.join(EXECUTABLE))?;
    validate_macho(&bundle.join(HELPER_EXECUTABLE))?;
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"])
        .arg(bundle)
        .status()
        .map_err(|_| Error::Integrity)?;
    if !verified.success() {
        return Err(Error::Integrity);
    }
    hash_file(&bundle.join(EXECUTABLE), MAX_EXECUTABLE)
}

fn collect(folder: &Path, prefix: &str, found: &mut Vec<String>, depth: u8) -> Result<(), Error> {
    // Contents/Helpers/VK Fast Links.app/Contents/MacOS is the deepest.
    if depth > 5 {
        return Err(Error::InvalidPackage);
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| Error::InvalidPackage)?;
        let relative = format!("{prefix}{name}");
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(Error::InvalidPackage);
        } else if kind.is_dir() {
            collect(&entry.path(), &format!("{relative}/"), found, depth + 1)?;
        } else if kind.is_file() {
            found.push(relative);
        } else {
            return Err(Error::InvalidPackage);
        }
        if found.len() > BUNDLE_FILES.len() {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(())
}

/// A universal (fat) or 64-bit Mach-O executable.
fn validate_macho(path: &Path) -> Result<(), Error> {
    let mut magic = [0; 4];
    File::open(path)?
        .read_exact(&mut magic)
        .map_err(|_| Error::InvalidPackage)?;
    if magic == [0xca, 0xfe, 0xba, 0xbe] || magic == [0xcf, 0xfa, 0xed, 0xfe] {
        Ok(())
    } else {
        Err(Error::InvalidPackage)
    }
}

/// The program lock lies next to the bundle: a file inside it would break
/// its code signature.
pub(super) fn program_lock(job: &Job) -> Result<PathBuf, Error> {
    let (folder, name) = bundle_parts(&job.install_dir)?;
    Ok(folder.join(format!(".{name}.update.lock")))
}

fn bundle_parts(bundle: &Path) -> Result<(&Path, &str), Error> {
    let folder = bundle.parent().ok_or(Error::Disk)?;
    let name = bundle
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::Disk)?;
    Ok((folder, name))
}

/// Replaces the running bundle with the staged one. The previous bundle is
/// kept beside it until `restart` confirms the new version, and put back if
/// anything fails.
pub(super) fn apply(
    stage: &Path,
    job: &Job,
    restart: impl FnOnce(&Job) -> Result<(), Error>,
) -> Result<(), Error> {
    let bundle = &job.install_dir;
    plain(bundle, true)?;
    if hash_file(&bundle.join(EXECUTABLE), MAX_EXECUTABLE)? != job.previous_exe {
        return Err(Error::Changed);
    }
    if check_bundle(&stage.join("next.app"))? != job.executable {
        return Err(Error::Integrity);
    }
    let (folder, name) = bundle_parts(bundle)?;
    let pending = folder.join(format!(".{name}-{}.new", job.nonce));
    let backup = folder.join(format!(".{name}-{}.previous", job.nonce));
    let failed = folder.join(format!(".{name}-{}.failed", job.nonce));
    if pending.try_exists()? || backup.try_exists()? || failed.try_exists()? {
        return Err(Error::Changed);
    }
    let staged = copy_bundle(&stage.join("next.app"), &pending).and_then(|()| {
        if hash_file(&pending.join(EXECUTABLE), MAX_EXECUTABLE)? == job.executable {
            Ok(())
        } else {
            Err(Error::Integrity)
        }
    });
    if let Err(error) = staged {
        let _ = fs::remove_dir_all(&pending);
        return Err(error);
    }
    if fs::rename(bundle, &backup).is_err() {
        let _ = fs::remove_dir_all(&pending);
        return Err(Error::Busy);
    }
    if fs::rename(&pending, bundle).is_err() {
        fs::rename(&backup, bundle).map_err(|_| Error::Rollback)?;
        let _ = fs::remove_dir_all(&pending);
        return Err(Error::Disk);
    }
    match restart(job) {
        Ok(()) => {
            let _ = fs::remove_dir_all(&backup);
            Ok(())
        }
        Err(error) => {
            // Never delete the previous bundle unless it is back in place.
            if fs::rename(bundle, &failed).is_err() || fs::rename(&backup, bundle).is_err() {
                return Err(Error::Rollback);
            }
            let _ = fs::remove_dir_all(&failed);
            Err(error)
        }
    }
}

/// Starts a bundle through Launch Services, as the Finder would.
pub(super) fn open(bundle: &Path, update_stage: Option<&Path>) -> Result<(), Error> {
    let mut command = Command::new("/usr/bin/open");
    command.arg("-n").arg(bundle);
    if let Some(stage) = update_stage {
        command.arg("--args").arg("--update-complete").arg(stage);
    }
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        _ => Err(Error::Helper),
    }
}

pub(super) fn restart_and_confirm(stage: &Path, job: &Job) -> Result<(), Error> {
    open(&job.install_dir, Some(stage))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        if super::install::marker_matches(&stage.join("restarted"), &job.nonce) {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err(Error::Helper)
}
