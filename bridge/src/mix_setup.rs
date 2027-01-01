//! What the listener chooses for their own mix, as VK's "Configure VK Mix".
//! The application keeps the choices between runs and gives them back with
//! `set_mix_choices`.
use vk_fast_core::vk::api::{MixChoice, MixSettings, MixTuning};

use crate::{Failure, VkFast, account::lock, player::mix_session};

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MixPick {
    pub category: String,
    pub option: String,
    /// VK's name of the option.
    pub title: String,
    /// VK's icon of a mood: a picture, or a Lottie file with one in it.
    #[uniffi(default = None)]
    pub icon_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MixGroup {
    pub id: String,
    pub title: String,
    /// Its options have icons.
    pub pictured: bool,
    pub options: Vec<MixPick>,
    /// The option in use: the listener's, or VK's own.
    pub chosen: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct MixSetup {
    /// What `set_mix_choices` takes along with the choices.
    pub mix_id: String,
    pub groups: Vec<MixGroup>,
}

fn setup(settings: MixSettings, tuning: Option<&MixTuning>) -> MixSetup {
    let groups = settings
        .categories
        .into_iter()
        .map(|category| {
            let chosen = match tuning {
                Some(tuning) => tuning
                    .choices
                    .iter()
                    .find(|choice| choice.category == category.id)
                    .map(|choice| choice.option.clone())
                    // VK takes options away, such as the seasonal moods.
                    .filter(|id| category.options.iter().any(|option| option.id == *id)),
                None => category
                    .options
                    .iter()
                    .find(|option| option.selected)
                    .map(|option| option.id.clone()),
            };
            MixGroup {
                chosen,
                options: category
                    .options
                    .into_iter()
                    .map(|option| MixPick {
                        category: category.id.clone(),
                        option: option.id,
                        title: option.title,
                        icon_url: option.icon_url,
                    })
                    .collect(),
                pictured: category.pictured,
                id: category.id,
                title: category.title,
            }
        })
        .collect();
    MixSetup {
        mix_id: settings.mix_id,
        groups,
    }
}

#[uniffi::export]
impl VkFast {
    pub async fn mix_setup(&self) -> Result<MixSetup, Failure> {
        self.with_account("vk-mix-setup", |signed| {
            let settings =
                signed.ask(|client, owner, canceled| client.vk_mix_settings(owner, canceled))?;
            let tuning = lock(&signed.tuning).clone();
            Ok(setup(settings, tuning.as_ref()))
        })
        .await
    }

    /// The listener's own mix is asked for with these from its next start;
    /// with none it is VK's usual one.
    pub fn set_mix_choices(&self, mix_id: String, picks: Vec<MixPick>) {
        let Some(signed) = self.signed() else { return };
        *lock(&signed.tuning) = (!picks.is_empty()).then(|| MixTuning {
            mix_id,
            id: mix_session(),
            choices: picks
                .into_iter()
                .map(|pick| MixChoice {
                    category: pick.category,
                    option: pick.option,
                    title: pick.title,
                })
                .collect(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vk_fast_core::vk::api::{MixCategory, MixOption};

    fn settings() -> MixSettings {
        let option = |id: &str, selected| MixOption {
            id: id.into(),
            title: id.to_uppercase(),
            selected,
            icon_url: Some(format!("https://example.test/{id}.json")),
        };
        MixSettings {
            mix_id: "common".into(),
            categories: vec![MixCategory {
                id: "mood".into(),
                title: "Mood".into(),
                pictured: true,
                options: vec![option("calm", false), option("loud", true)],
            }],
            ..MixSettings::default()
        }
    }

    fn tuning(option: &str) -> MixTuning {
        MixTuning {
            mix_id: "common".into(),
            id: 1,
            choices: vec![MixChoice {
                category: "mood".into(),
                option: option.into(),
                title: option.into(),
            }],
        }
    }

    #[test]
    fn the_listeners_choice_comes_before_vks_own() {
        let chosen = |tuning: Option<&MixTuning>| {
            let setup = setup(settings(), tuning);
            setup.groups[0].chosen.clone()
        };
        assert_eq!(chosen(None).as_deref(), Some("loud"));
        assert_eq!(chosen(Some(&tuning("calm"))).as_deref(), Some("calm"));
        assert_eq!(chosen(Some(&tuning("gone"))), None);
    }

    #[test]
    fn moods_come_with_their_icons() {
        let setup = setup(settings(), None);
        let mood = &setup.groups[0];
        assert!(mood.pictured);
        let icon = mood.options[0].icon_url.as_deref();
        assert_eq!(icon, Some("https://example.test/calm.json"));
    }
}
