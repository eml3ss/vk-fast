//! The sound quality setting: the choice itself, the file a track plays from
//! by it, and the playing track's move to a newly chosen quality.
use super::*;
use crate::{
    audio::{
        playback::Link,
        quality::{self, Format, Quality},
    },
    vk::api::AudioLink,
};

#[cfg(test)]
mod tests;

/// The playing track's file in a newly chosen quality, being found while the
/// old one plays on. Dropping it cancels the search.
pub(super) struct Switch {
    key: (i64, i64),
    cancel: Arc<AtomicBool>,
    receiver: ResolveReceiver,
}

impl Drop for Switch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

/// Which file of a track to take, and what stands in for it.
#[derive(Clone, Copy)]
pub(super) struct Wanted {
    /// The formats in the order they suit.
    pub formats: [Format; 4],
    /// Those that need no question to VK once they are stored whole.
    pub enough: &'static [Format],
}

impl Wanted {
    pub fn to_play(quality: Quality) -> Self {
        Self {
            formats: quality.formats(),
            enough: quality.stored(),
        }
    }

    /// A file to keep is the wanted one, not merely one as good.
    pub fn to_save(quality: Quality) -> Self {
        Self {
            formats: quality.formats(),
            enough: match quality {
                Quality::Lossless => &[Format::Flac],
                Quality::High | Quality::Medium | Quality::Low => &[Format::Mp3],
            },
        }
    }
}

/// Where the track `key` plays from. A stored file that will do plays from
/// disk; otherwise `ask` gives VK's link, unless that very file is stored.
/// When VK cannot be asked now (`reachable`) or does not answer, any stored
/// file of the track plays, whatever its quality.
pub(super) fn find(
    cache: Option<&AudioCache>,
    key: CacheKey,
    wanted: Wanted,
    reachable: bool,
    ask: impl FnOnce() -> Result<AudioLink, UiError>,
) -> Result<(CacheKey, Link), UiError> {
    let stored = |formats: &[Format]| {
        let whole = |key: &CacheKey| cache?.media_complete(key).ok().flatten();
        formats
            .iter()
            .map(|format| key.in_format(*format))
            .find(|key| whole(key).is_some())
    };
    if let Some(key) = stored(wanted.enough) {
        crate::diagnostics::event("playback", "resolve: complete_media_cache");
        return Ok((key, Link::default()));
    }
    let other = stored(&wanted.formats);
    let link = match other {
        Some(_) if !reachable => Err(UiError::Interrupted),
        _ => {
            crate::diagnostics::event("playback", "resolve: vk_session");
            ask()
        }
    };
    match (link, other) {
        (Ok(link), _) => {
            let key = key.in_format(link.format);
            if stored(&[link.format]).is_some() {
                crate::diagnostics::event("playback", "resolve: complete_media_cache");
                return Ok((key, Link::default()));
            }
            Ok((
                key,
                Link {
                    url: Some(link.url),
                    twin: link.twin,
                },
            ))
        }
        (Err(_), Some(key)) => {
            crate::diagnostics::event("playback", "resolve: cache_in_another_quality");
            Ok((key, Link::default()))
        }
        (Err(error), None) => Err(error),
    }
}

impl MusicApp {
    pub(super) fn quality_setting(&mut self, ui: &mut egui::Ui) {
        let language = self.language;
        let name = |quality| match quality {
            Quality::Lossless => language.text("Без потерь (FLAC)", "Lossless (FLAC)"),
            Quality::High => {
                language.text("Высокое (MP3, до 320 кбит/с)", "High (MP3, up to 320 kbps)")
            }
            Quality::Medium => language.text("Среднее (AAC, 256 кбит/с)", "Medium (AAC, 256 kbps)"),
            Quality::Low => language.text("Низкое (AAC, 128 кбит/с)", "Low (AAC, 128 kbps)"),
        };
        ui.label(language.text("Качество звука", "Sound quality"));
        let mut chosen = self.quality;
        egui::ComboBox::from_id_salt("settings-quality")
            .width(300.0)
            .selected_text(name(chosen))
            .show_ui(ui, |ui| {
                for quality in Quality::ALL {
                    ui.selectable_value(&mut chosen, quality, name(quality));
                }
            });
        ui.label(
            RichText::new(match self.quality {
                Quality::Lossless => language.text(
                    "Треки без FLAC играют в MP3. Трафика уходит в 3–5 раз больше.",
                    "Tracks without FLAC play as MP3. Uses 3–5 times more data.",
                ),
                Quality::High => language.text(
                    "Лучшее качество из тех, что есть у всех треков.",
                    "The best quality every track has.",
                ),
                Quality::Medium => language.text(
                    "Трафика уходит примерно на 20 % меньше. Скачиваются треки всё равно в MP3.",
                    "Uses about 20% less data. Downloads are still saved as MP3.",
                ),
                Quality::Low => language.text(
                    "Трафика уходит примерно в 2,5 раза меньше. Скачиваются треки всё равно в MP3.",
                    "Uses about 2.5 times less data. Downloads are still saved as MP3.",
                ),
            })
            .small()
            .color(theme::muted()),
        );
        if chosen != self.quality {
            self.set_quality(ui.ctx(), chosen);
        }
        if self.quality_save_failed {
            settings_app::setting_not_saved(ui, language);
        }
    }

    fn set_quality(&mut self, ctx: &egui::Context, chosen: Quality) {
        crate::diagnostics::event("settings", &format!("sound quality={chosen:?}"));
        self.quality = chosen;
        quality::set(chosen);
        self.quality_save_failed = !cfg!(test) && preferences::save_quality(chosen).is_err();
        self.quality_stand_in = false;
        // The next track may have been found in the old quality.
        self.drop_preload();
        self.quality_switch = self.find_in_new_quality(ctx);
    }

    fn find_in_new_quality(&mut self, ctx: &egui::Context) -> Option<Switch> {
        let track = self.playing.clone()?;
        if !self.switches_quality(track.key()) {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let cache_key = self.cache_key(&track)?;
        let key = track.key();
        let receiver = self.spawn_resolve(
            ctx,
            track,
            cache_key,
            cancel.clone(),
            playback_app::Ask::First,
        )?;
        Some(Switch {
            key,
            cancel,
            receiver,
        })
    }

    /// Whether the account is confirmed, so that VK gives links.
    fn asks_vk(&self) -> bool {
        self.session
            .as_ref()
            .and_then(|session| session.music.as_ref())
            .is_some_and(ApiClient::verified)
    }

    /// Whether `key` is the track in the player, from VK and in the middle.
    fn switches_quality(&self, key: (i64, i64)) -> bool {
        self.playing.as_ref().map(Track::key) == Some(key)
            && !crate::audio::local_music::is_local_key(key)
            && self.playback_pending.is_none()
            && self.resume_position.is_none()
            && !self.crossfading()
            && matches!(
                self.player.snapshot().state,
                PlaybackState::Playing | PlaybackState::Paused | PlaybackState::Loading
            )
    }

    /// Goes on with the playing track in the chosen quality once its file is
    /// found: after another choice, or after an older copy had to stand in
    /// for it. Nothing changes for a track that has no other.
    pub(super) fn poll_quality_switch(&mut self, ctx: &egui::Context) {
        if self.quality_stand_in && self.asks_vk() {
            let key = self.playing.as_ref().map(Track::key);
            if key.is_some_and(|key| self.switches_quality(key)) {
                self.quality_stand_in = false;
                self.quality_switch = self.find_in_new_quality(ctx);
            }
        }
        let Some(switch) = &self.quality_switch else {
            return;
        };
        let result = match switch.receiver.try_recv() {
            Err(TryRecvError::Empty) if self.switches_quality(switch.key) => return,
            Err(_) => None,
            Ok(result) => result.ok().filter(|_| self.switches_quality(switch.key)),
        };
        self.quality_switch = None;
        let Some(resolved) = result else { return };
        self.quality_stand_in = resolved.stand_in;
        if self.playing_format == Some(resolved.cache_key.format) {
            return;
        }
        crate::diagnostics::event("playback", "quality changed; the track goes on in it");
        let snapshot = self.player.snapshot();
        let position = self.seek_position.unwrap_or(snapshot.position);
        self.playing_offline = resolved.link.url.is_none();
        self.playing_format = Some(resolved.cache_key.format);
        self.player
            .play_cached(resolved.cache_key, resolved.link, position);
        if snapshot.state == PlaybackState::Paused {
            self.player.pause();
        }
    }

    /// The name of a VK track's audio in the cache, in the usual format.
    pub(super) fn cache_key(&self, track: &Track) -> Option<CacheKey> {
        Some(CacheKey {
            account_id: self.playback_account(track.key())?,
            owner_id: track.owner_id,
            track_id: track.id,
            duration: track.duration,
            format: Format::Mp3,
        })
    }
}
