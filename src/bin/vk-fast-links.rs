//! macOS link helper (`VK Fast.app/Contents/Helpers/VK Fast Links.app`): the
//! default web browser while "Open VK Music links in VK Fast" is on. It has
//! no window or Dock icon, hands every link to `vk-fast --open-url` (which
//! keeps VK Music links and gives the others to the previous browser) and
//! exits once links stop coming. Other systems do not use it.

#[cfg(target_os = "macos")]
fn main() {
    use std::{
        process::{Command, Stdio},
        time::Duration,
    };

    // …/VK Fast.app/Contents/Helpers/VK Fast Links.app/Contents/MacOS/vk-fast-links
    let Some(vk_fast) = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.ancestors().nth(5)?.join("MacOS/vk-fast")))
        .filter(|path| path.is_file())
    else {
        eprintln!("VK Fast Links must run from the VK Fast bundle.");
        std::process::exit(1);
    };
    let result = eframe::run_url_receiver(Duration::from_secs(3), move |url| {
        if url.len() > 8192 || !(url.starts_with("https://") || url.starts_with("http://")) {
            return;
        }
        let _ = Command::new(&vk_fast)
            .arg("--open-url")
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    });
    if let Err(error) = result {
        eprintln!("VK Fast Links: {error}");
        std::process::exit(1);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}
