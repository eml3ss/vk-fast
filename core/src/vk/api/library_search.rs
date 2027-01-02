//! Search in My music done by VK, so that the list need not be downloaded.

use super::*;

/// What VK's own search screen of My music asks for.
const OWNED_TRACKS: &str = "search_owned_audios";

/// Where the found tracks go on.
#[derive(Clone, PartialEq, Eq)]
pub struct LibraryMore {
    source: ExploreSource,
    from: Option<String>,
}

#[derive(Clone, Default)]
pub struct LibraryFound {
    pub tracks: Vec<Track>,
    pub next: Option<LibraryMore>,
}

/// The account's own tracks in `blocks` of `source`, which goes on from
/// `next`; VK may put the rest of its music beside them.
fn owned(
    blocks: Vec<ExploreBlock>,
    source: ExploreSource,
    next: Option<String>,
    owner: i64,
) -> (LibraryFound, bool) {
    let mut found = LibraryFound::default();
    let mut others = false;
    let mut all = None;
    for block in blocks {
        let ExploreItems::Tracks(tracks) = block.items else {
            continue;
        };
        let before = found.tracks.len();
        for track in tracks {
            if track.owner_id == owner {
                found.tracks.push(track);
            } else {
                others = true;
            }
        }
        if found.tracks.len() > before {
            all = all.or(block.all);
        }
    }
    found.next = match next {
        Some(from) if !others => Some(LibraryMore {
            source,
            from: Some(from),
        }),
        _ => all.map(|all| LibraryMore {
            source: all.source,
            from: None,
        }),
    };
    (found, others)
}

impl ApiClient {
    /// The tracks of My music that VK finds for `query`, or what goes on
    /// after `more`.
    pub fn search_library(
        &self,
        owner: i64,
        query: &str,
        more: Option<&LibraryMore>,
        canceled: &AtomicBool,
    ) -> Result<LibraryFound, ApiError> {
        self.search_library_with(
            owner,
            query,
            more,
            canceled,
            |generation, method, params| {
                self.detail_request(owner, generation, method, params, canceled)
            },
        )
    }

    fn search_library_with(
        &self,
        owner: i64,
        query: &str,
        more: Option<&LibraryMore>,
        canceled: &AtomicBool,
        request: impl Fn(u64, &'static str, Vec<(&'static str, String)>) -> Result<Value, ApiError>,
    ) -> Result<LibraryFound, ApiError> {
        if let Some(more) = more {
            let from = more.from.as_deref();
            let page = self.explore_page_with(owner, &more.source, from, canceled, request)?;
            return Ok(owned(page.blocks, page.source, page.next, owner).0);
        }
        let generation = self.home_owner(owner, canceled)?;
        let query = search::search_query(query)?;
        let params = vec![
            ("query", query.to_owned()),
            ("need_blocks", "1".into()),
            ("requested_section_id", OWNED_TRACKS.into()),
        ];
        let value = request(generation, "catalog.getAudioSearch", params)?;
        let sections = value
            .pointer("/catalog/sections")
            .and_then(Value::as_array)
            .ok_or(ApiError::Format)?;
        let default = value["catalog"]["default_section"].as_str();
        let opened = sections
            .iter()
            .find(|section| default.is_some() && section["id"].as_str() == default)
            .or_else(|| sections.first())
            .ok_or(ApiError::Format)?
            .clone();
        let id = catalog_token(opened.get("id")).ok_or(ApiError::Format)?;
        let source = ExploreSource::Section(id);
        let (found, others) = if let Some(blocks) = opened["blocks"].as_array() {
            let (blocks, streams) = explore::parse_blocks(&value, blocks.iter());
            self.commit_home_streams(owner, generation, streams, canceled)?;
            owned(
                blocks,
                source,
                catalog_token(opened.get("next_from")),
                owner,
            )
        } else {
            let page = self.explore_page_with(owner, &source, None, canceled, request)?;
            return Ok(owned(page.blocks, page.source, page.next, owner).0);
        };
        // Only the rest of VK's music, or own tracks in a place not known:
        // that is not "nothing found", and must not be told as such.
        let unread = value["audios"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|track| number(&track["owner_id"]) == Some(owner));
        if found.tracks.is_empty() && (others || unread) {
            return Err(ApiError::Format);
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests;
