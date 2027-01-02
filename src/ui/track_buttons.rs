//! Which small buttons a track shows beside its title: in the player and in
//! track lists, chosen separately in the Interface settings.
use crate::{i18n::Language, ui::icons::Icon};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Like,
    Dislike,
    Mix,
    Download,
    PlayNext,
    AddToQueue,
    /// Opens the list of playlists to add to.
    AddToPlaylist,
    /// Only in the account's own open playlist.
    RemoveFromPlaylist,
    /// Opens the choice of what to copy.
    CopyDetails,
    CopyLink,
}

impl Button {
    /// The track menu's items, but for "Show in folder" and its links to the
    /// artist and album (the row has those itself), in the order they stand until
    /// the user changes it ([`Order`]). It is also the bits': add new ones at
    /// the end.
    pub const ALL: [Self; 10] = [
        Self::Like,
        Self::Dislike,
        Self::Mix,
        Self::Download,
        Self::PlayNext,
        Self::AddToQueue,
        Self::AddToPlaylist,
        Self::RemoveFromPlaylist,
        Self::CopyDetails,
        Self::CopyLink,
    ];

    fn bit(self) -> u16 {
        1 << self as u16
    }

    /// Whether a file on this computer has the button: the others reach VK.
    fn local(self) -> bool {
        matches!(
            self,
            Self::Like | Self::PlayNext | Self::AddToQueue | Self::CopyDetails
        )
    }

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Like => language.text("Добавить в мою музыку", "Add to My music"),
            Self::Dislike => language.text("Не нравится", "Dislike"),
            Self::Mix => language.text("Микс по треку", "Go to track mix"),
            Self::Download => language.text("Скачать", "Download"),
            Self::PlayNext => language.text("Воспроизвести следующим", "Play next"),
            Self::AddToQueue => language.text("Добавить в очередь", "Add to queue"),
            Self::AddToPlaylist => language.text("Добавить в плейлист", "Add to playlist"),
            Self::RemoveFromPlaylist => {
                language.text("Удалить из плейлиста", "Remove from playlist")
            }
            Self::CopyDetails => language.text("Копировать данные", "Copy details"),
            Self::CopyLink => language.text("Копировать ссылку", "Copy link"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Like => Icon::Heart,
            Self::Dislike => Icon::Dislike,
            Self::Mix => Icon::Radio,
            Self::Download => Icon::Save,
            Self::PlayNext => Icon::PlayNext,
            Self::AddToQueue => Icon::QueueAdd,
            Self::AddToPlaylist => Icon::PlaylistAdd,
            Self::RemoveFromPlaylist => Icon::PlaylistRemove,
            Self::CopyDetails => Icon::Copy,
            Self::CopyLink => Icon::CopyLink,
        }
    }
}

/// The user's order of the buttons: in the settings from top to bottom, in the
/// player from left to right. A list row runs the other way, so the first one
/// (the heart, at first) stays next to the time.
pub type Order = [Button; 10];

/// A choice of buttons, kept in the preferences as bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Set(u16);

impl Set {
    /// A new install's player: the heart and Dislike.
    pub const PLAYER: Self = Self(1 | 2);
    /// A new install's track lists: only the heart.
    pub const LISTS: Self = Self(1);

    pub fn from_bits(bits: u16) -> Self {
        Self(bits & ((1 << Button::ALL.len()) - 1))
    }
    pub fn bits(self) -> u16 {
        self.0
    }
    pub fn has(self, button: Button) -> bool {
        self.0 & button.bit() != 0
    }
    pub fn with(self, button: Button, shown: bool) -> Self {
        if shown {
            Self(self.0 | button.bit())
        } else {
            Self(self.0 & !button.bit())
        }
    }
    pub fn count(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Of these, the buttons a local file has, or all for a track of VK's.
    pub fn for_track(self, local: bool) -> Self {
        Button::ALL
            .into_iter()
            .filter(|button| local && !button.local())
            .fold(self, |set, button| set.with(button, false))
    }

    /// The first buttons of `order` that fit into `width` at 28 px each, at least one:
    /// with many chosen, a narrow place keeps room for the title.
    pub fn fitting(self, order: Order, width: f32) -> Self {
        let most = (width / 28.0).max(1.0) as usize;
        order
            .into_iter()
            .filter(|button| self.has(*button))
            .take(most)
            .fold(Self(0), |set, button| set.with(button, true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_installs_show_the_heart_and_dislike_in_the_player_and_the_heart_in_lists() {
        let player = Set::PLAYER;
        assert!(player.has(Button::Like) && player.has(Button::Dislike));
        assert!(!player.has(Button::Mix) && !player.has(Button::Download));
        let lists = Set::LISTS;
        assert!(lists.has(Button::Like) && lists.count() == 1);
        let set = player.with(Button::Mix, true);
        let changed = set
            .with(Button::Download, true)
            .with(Button::Dislike, false);
        assert_eq!(Set::from_bits(changed.bits()), changed);
        assert_eq!(changed.count(), 3);
        let all = Set::from_bits(u16::MAX);
        assert_eq!(all.count(), 10, "unknown bits are dropped");
        assert!(Button::ALL.into_iter().all(|button| all.has(button)));
        // Choices saved before the menu's other items became buttons.
        let saved = Set::from_bits(0b1001);
        assert!(saved.has(Button::Like) && saved.has(Button::Download) && saved.count() == 2);
    }

    #[test]
    fn buttons_follow_the_kind_of_track_and_the_room() {
        let all = Set::from_bits(u16::MAX);
        let local = all.for_track(true);
        assert!(local.has(Button::CopyDetails) && local.has(Button::Like));
        assert!(!local.has(Button::Download) && !local.has(Button::CopyLink));
        assert_eq!(all.for_track(false), all);
        assert_eq!(all.fitting(Button::ALL, 1000.0), all);
        assert_eq!(all.fitting(Button::ALL, 60.0), Set::PLAYER, "the first two");
        assert_eq!(
            all.fitting(Button::ALL, -5.0),
            Set::LISTS,
            "the heart always stays"
        );
        let mut order = Button::ALL;
        order.swap(0, 9);
        let first = all.fitting(order, 30.0);
        assert!(first.has(Button::CopyLink) && first.count() == 1);
    }
}
