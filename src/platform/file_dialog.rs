//! System file dialogs. The desktop uses rfd; iOS has no such dialogs yet
//! (rfd does not build there), so every dialog there returns "cancelled".

use std::path::{Path, PathBuf};

#[cfg(not(target_os = "ios"))]
pub struct FileDialog(rfd::FileDialog);

#[cfg(target_os = "ios")]
pub struct FileDialog;

#[cfg(not(target_os = "ios"))]
impl FileDialog {
    pub fn new() -> Self {
        Self(rfd::FileDialog::new())
    }

    pub fn set_title(self, title: impl Into<String>) -> Self {
        Self(self.0.set_title(title))
    }

    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        Self(self.0.set_file_name(name))
    }

    pub fn set_directory(self, path: impl AsRef<Path>) -> Self {
        Self(self.0.set_directory(path))
    }

    pub fn add_filter(self, name: impl Into<String>, extensions: &[impl ToString]) -> Self {
        Self(self.0.add_filter(name, extensions))
    }

    pub fn pick_file(self) -> Option<PathBuf> {
        self.0.pick_file()
    }

    pub fn pick_folder(self) -> Option<PathBuf> {
        self.0.pick_folder()
    }

    pub fn save_file(self) -> Option<PathBuf> {
        self.0.save_file()
    }
}

#[cfg(target_os = "ios")]
impl FileDialog {
    pub fn new() -> Self {
        Self
    }

    pub fn set_title(self, _: impl Into<String>) -> Self {
        self
    }

    pub fn set_file_name(self, _: impl Into<String>) -> Self {
        self
    }

    pub fn set_directory(self, _: impl AsRef<Path>) -> Self {
        self
    }

    pub fn add_filter(self, _: impl Into<String>, _: &[impl ToString]) -> Self {
        self
    }

    pub fn pick_file(self) -> Option<PathBuf> {
        None
    }

    pub fn pick_folder(self) -> Option<PathBuf> {
        None
    }

    pub fn save_file(self) -> Option<PathBuf> {
        None
    }
}
