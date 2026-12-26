//! Operating-system integration: windows, tray, media keys, links and updates.

pub(crate) mod discord_rpc;
pub(crate) mod file_dialog;
pub(crate) mod file_manager;
pub(crate) mod flatpak;
pub(crate) mod link_router;
pub(crate) mod single_instance;
pub(crate) mod system_media;
pub(crate) mod system_tray;
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) mod updater;
pub(crate) mod volume_keys;
pub(crate) mod window_focus;
pub(crate) mod window_shell;
pub(crate) mod window_state;
