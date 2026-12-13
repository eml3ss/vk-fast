//! iOS audio session (VK Fast patch).

use objc2_avf_audio::{AVAudioSession, AVAudioSessionCategoryPlayback};

/// Puts the application's audio session in the "playback" category and
/// activates it: music then keeps playing with the ring/silent switch on and,
/// with `UIBackgroundModes` `audio` in `Info.plist`, when the application is
/// in the background or the screen is locked. Without it iOS uses "solo
/// ambient", which the switch mutes and which stops in the background.
///
/// Returns the system's error text when iOS refuses.
#[allow(unsafe_code)]
pub fn use_playback_audio_session() -> Result<(), String> {
    // SAFETY: `sharedInstance` returns the process-wide session object and has
    // no preconditions. `AVAudioSessionCategoryPlayback` is an immutable
    // constant NSString exported by AVFAudio, linked for the whole process
    // lifetime; reading the extern static is sound. `setCategory:error:` and
    // `setActive:error:` take a valid category and a bool, report failure
    // through the returned NSError, and may be called from any thread.
    unsafe {
        let session = AVAudioSession::sharedInstance();
        let category = AVAudioSessionCategoryPlayback
            .ok_or_else(|| "AVAudioSessionCategoryPlayback is unavailable".to_owned())?;
        session
            .setCategory_error(category)
            .map_err(|error| error.localizedDescription().to_string())?;
        session
            .setActive_error(true)
            .map_err(|error| error.localizedDescription().to_string())
    }
}
