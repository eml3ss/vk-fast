//! Curators: whose page it is, and which ones the account follows.
use super::*;

const FOLLOWINGS: &str = "https://vk.ru/audio?section=followings";

#[derive(Clone, PartialEq, Eq)]
pub struct Curator {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub image_url: Option<String>,
    pub url: String,
    /// Not known where VK does not let the account follow it.
    pub followed: Option<bool>,
}

/// A curator's page starts with a banner of them and one of their community,
/// which the app shows as the page's header.
pub(super) fn is_banner(block: &Value) -> bool {
    block["layout"]["name"] == "banner"
        && (block["data_type"] == "curator" || block["data_type"] == "groups_items")
}

/// Whose page this is, if it is a curator's.
pub(super) fn of_page(value: &Value, holder: &Value) -> Option<Curator> {
    let banner =
        list(holder, "blocks").find(|block| is_banner(block) && block["data_type"] == "curator")?;
    let curator = named(value, "curators", ids(banner, "curators_ids"))
        .into_iter()
        .next()?;
    let url = curator["url"].as_str()?;
    if !matches!(
        url_target(url, "", &Value::Null),
        Some(ExploreTarget::Page(ExploreLink {
            source: ExploreSource::Curator { .. },
            ..
        }))
    ) {
        return None;
    }
    Some(Curator {
        id: number(&curator["id"]).filter(|id| *id > 0)?,
        name: title_of(curator)?,
        description: curator["description"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .filter(|letter| *letter == '\n' || !letter.is_control())
            .take(4000)
            .collect::<String>()
            .trim()
            .to_owned(),
        image_url: image(curator, CARD_IMAGE),
        url: url.to_owned(),
        followed: curator["is_followed"]
            .as_bool()
            .filter(|followed| *followed || curator["can_follow"] == true),
    })
}

/// The row of curators on VK's page of what the account follows.
pub(super) fn followed(page: ExplorePage) -> Option<ExploreBlock> {
    page.blocks.into_iter().find(|block| {
        matches!(&block.items, ExploreItems::Cards(_, cards) if cards.iter().all(|card| {
            matches!(
                &card.target,
                ExploreTarget::Page(ExploreLink { source: ExploreSource::Curator { .. }, .. })
            )
        }))
    })
}

impl ApiClient {
    /// The curators the account follows; none without any.
    pub fn followed_curators(
        &self,
        owner: i64,
        canceled: &AtomicBool,
    ) -> Result<Option<ExploreBlock>, ApiError> {
        let source = ExploreSource::Url(FOLLOWINGS.into());
        self.explore_page(owner, &source, None, canceled)
            .map(followed)
    }

    pub fn set_curator_follow(
        &self,
        owner: i64,
        curator: i64,
        follow: bool,
        canceled: &AtomicBool,
    ) -> Result<(), ApiError> {
        let generation = self.home_owner(owner, canceled)?;
        let (method, params) = follow_request(curator, follow);
        let result = self.detail_request(owner, generation, method, params, canceled)?;
        playlist_manage::mutation_succeeded(&result)
    }
}

pub(super) fn follow_request(
    curator: i64,
    follow: bool,
) -> (&'static str, Vec<(&'static str, String)>) {
    let method = if follow {
        "audio.followCurator"
    } else {
        "audio.unfollowCurator"
    };
    (method, vec![("curator_id", curator.to_string())])
}
