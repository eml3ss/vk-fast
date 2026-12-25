This directory contains souvlaki 0.9.3 from crates.io (MIT; see LICENSE).
Original source: https://github.com/Sinono3/souvlaki

VK Fast uses the pure-Rust `use_zbus` backend on Linux and SMTC on Windows.
The local changes are intentionally limited to system-media correctness:

- Stable optional `MediaMetadata::track_id` and targeted MPRIS SetPosition
  events. Stale track IDs are ignored before enqueueing and again by VK Fast.
- MPRIS DesktopEntry matches the configured D-Bus player name (`vk-fast`).
- Playing Position interpolates with a monotonic clock and is bounded by the
  duration. Routine engine progress does not spam PlaybackStatusChanged.
- Committed seeks can emit Seeked, including small or paused seeks.
- Bus startup errors are reported through attach, instead of a detached panic.
- The MPRIS thread (`vk-mpris`) sleeps until the player publishes something
  (`recv`); the original woke 100 times a second for nothing. D-Bus calls never
  went through it: zbus answers them on its own executor thread. It also ends
  when the sender is gone, and failing to start it is a startup error.
- Non-finite volume values cannot pollute the MPRIS state.
- MPRIS `Shuffle` and `LoopStatus` are read-write: writes become
  `SetShuffle`/`SetRepeat` events, and `set_shuffle`/`set_repeat` publish the
  state the player applied (with PropertiesChanged).
- Windows metadata clears the preceding album/artwork, and detach unregisters
  the position callback as well as the media-button callback.
- Windows `file:///C:/...` cover addresses become real paths (drive slash
  dropped, percent escapes decoded, backslashes) before `GetFileFromPathAsync`;
  the original only cut off `file://`, which no Windows path survives.

No media decoding, authentication, VK endpoints, or audio output was added to
this dependency. VK Fast owns playback and applies queued OS intents itself.
