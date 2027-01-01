//! What the listener chose in the settings. The phone keeps it: here it is
//! only put to work, also in the account that signs in later.
use vk_fast_core::{
    audio::{
        equalizer::{BANDS, Builtin, Gains, clean_gain},
        quality::{self, Quality},
    },
    vk::{api::ApiError, tokens},
};

use crate::{
    Failure, VkFast,
    account::{CACHE, Signed, lock},
    lyrics::{LyricsSource, ORDER},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Enum)]
pub enum SoundQuality {
    Lossless,
    High,
    #[default]
    Medium,
    Low,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Settings {
    pub quality: SoundQuality,
    /// All tracks about as loud as one another.
    pub even_loudness: bool,
    /// The gains of `equalizer_bands`, in decibels; `None` while it is off.
    pub equalizer: Option<Vec<f32>>,
    /// How much of the phone saved music may take, in bytes.
    pub cache_limit: u64,
    /// Where lyrics are looked for, the most wanted source first.
    pub lyrics: Vec<LyricsSource>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quality: SoundQuality::default(),
            even_loudness: false,
            equalizer: None,
            cache_limit: CACHE,
            lyrics: ORDER.to_vec(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct EqualizerPreset {
    pub title: String,
    pub gains: Vec<f32>,
}

/// Missing bands stay as they are in the music.
fn gains(values: &[f32]) -> Gains {
    std::array::from_fn(|band| clean_gain(values.get(band).copied().unwrap_or_default()))
}

impl Signed {
    /// Quick: what may touch the disk is not for here.
    pub fn take_settings(&self, settings: &Settings) {
        quality::set(match settings.quality {
            SoundQuality::Lossless => Quality::Lossless,
            SoundQuality::High => Quality::High,
            SoundQuality::Medium => Quality::Medium,
            SoundQuality::Low => Quality::Low,
        });
        self.conductor.set_normalization(settings.even_loudness);
        self.words.set_order(&settings.lyrics);
        let values = settings.equalizer.as_deref();
        let enabled = values.is_some();
        self.conductor
            .set_equalizer(enabled, &gains(values.unwrap_or_default()));
    }
}

#[uniffi::export]
impl VkFast {
    pub fn set_settings(&self, settings: Settings) {
        if let Some(signed) = self.signed() {
            signed.take_settings(&settings);
        }
        *lock(&self.settings) = settings;
    }

    /// The middle of each band, in hertz.
    pub fn equalizer_bands(&self) -> Vec<f32> {
        BANDS.to_vec()
    }

    pub fn equalizer_presets(&self) -> Vec<EqualizerPreset> {
        let language = tokens::language();
        Builtin::ALL
            .into_iter()
            .map(|preset| EqualizerPreset {
                title: preset.name(language).to_owned(),
                gains: preset.gains().to_vec(),
            })
            .collect()
    }

    /// How much of the phone saved music takes, in bytes.
    pub async fn cache_used(&self) -> Result<u64, Failure> {
        self.with_account("vk-cache-size", |signed| {
            let cache = signed.cache.as_ref();
            Ok(cache.map_or(0, |cache| cache.stats().used_bytes))
        })
        .await
    }

    /// Makes room at once when it is less than what is taken.
    pub async fn apply_cache_limit(&self) -> Result<(), Failure> {
        let limit = lock(&self.settings).cache_limit;
        self.with_account("vk-cache-limit", move |signed| match &signed.cache {
            Some(cache) => cache.set_limit(limit).map_err(|_| ApiError::Format),
            None => Ok(()),
        })
        .await
    }

    pub async fn clear_cache(&self) -> Result<(), Failure> {
        self.with_account("vk-cache-clear", |signed| match &signed.cache {
            Some(cache) => cache.clear().map_err(|_| ApiError::Format),
            None => Ok(()),
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::tests::app;

    #[test]
    fn gains_are_made_to_fit_the_equalizer() {
        let fitted = gains(&[20.0, f32::NAN, 1.3]);
        assert_eq!(fitted[..4], [12.0, 0.0, 1.5, 0.0]);
    }

    #[test]
    fn settings_reach_the_player_and_are_kept_for_the_next_account() {
        let (app, _signed) = app();
        let settings = Settings {
            quality: SoundQuality::Lossless,
            even_loudness: true,
            equalizer: Some(vec![1.0; 10]),
            cache_limit: 5,
            lyrics: vec![LyricsSource::Vk],
        };
        app.set_settings(settings.clone());
        assert_eq!(quality::current(), Quality::Lossless);
        assert_eq!(*lock(&app.settings), settings);
        assert_eq!(app.equalizer_bands().len(), BANDS.len());
        let presets = app.equalizer_presets();
        assert!(
            presets
                .iter()
                .all(|preset| preset.gains.len() == BANDS.len())
        );
    }
}
