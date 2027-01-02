// SPDX-License-Identifier: GPL-3.0-only
//! What VK Fast is without its interface, shared by the applications: it knows
//! nothing of egui. The desktop reaches it by its old paths
//! (`crate::model`, `crate::vk::api`).

pub mod audio;
pub mod diagnostics;
pub mod i18n;
pub mod links;
pub mod model;
pub mod remote;
pub mod storage;
pub mod vk;

/// Whether this build is for tests, which stay off VK, the system keyring and
/// the user's folders. `cfg(test)` is only true for the tests of this crate:
/// those of the applications turn the `testing` feature on instead.
pub const TESTING: bool = cfg!(any(test, feature = "testing"));

// A release that talks to nobody would look like a broken one.
#[cfg(all(feature = "testing", not(debug_assertions)))]
compile_error!("the `testing` feature is for tests, not for release builds");
