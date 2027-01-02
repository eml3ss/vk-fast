//! Settings and saved state on disk.

pub(crate) use vk_fast_core::storage::{app_paths, library_cache, recent_cache, small_file};

pub(crate) mod blocked_artists;
pub(crate) mod choice_order;
pub(crate) mod playlist_pins;
pub(crate) mod preferences;
pub(crate) mod screen_cache;
pub(crate) mod search_history;
