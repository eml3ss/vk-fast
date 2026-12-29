//! The three tabs of the sidebar. A search takes the place of the tab it was
//! made in: the tab stays the open one, and keeps its search while another
//! tab is open. A click on it while its search shows leads back to its page.
use super::*;

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Home,
    Explore,
    Library,
}

impl Tab {
    /// The tab whose own page this is.
    pub(super) fn of(page: &MusicPage) -> Option<Self> {
        match page {
            MusicPage::Home => Some(Self::Home),
            MusicPage::Explore(None) => Some(Self::Explore),
            MusicPage::Library => Some(Self::Library),
            _ => None,
        }
    }

    fn page(self) -> MusicPage {
        match self {
            Self::Home => MusicPage::Home,
            Self::Explore => MusicPage::Explore(None),
            Self::Library => MusicPage::Library,
        }
    }
}

/// Which tab the open search is in, and what each tab was left with.
#[derive(Default)]
pub(super) struct SearchTabs {
    pub(super) open: Tab,
    queries: [Option<String>; 3],
}

impl SearchTabs {
    pub(super) fn query(&self, tab: Tab) -> Option<&str> {
        self.queries[tab as usize].as_deref()
    }

    pub(super) fn keep(&mut self, tab: Tab, query: Option<String>) {
        self.queries[tab as usize] = query;
    }
}

impl MusicApp {
    /// The tab marked in the sidebar. An artist, album or playlist is marked
    /// by its own row there instead, if it has one.
    pub(super) fn open_tab(&self) -> Option<Tab> {
        match &self.page {
            MusicPage::Search(_) => Some(self.search_tabs.open),
            MusicPage::Playlist(_)
            | MusicPage::Album(_)
            | MusicPage::Artist(_)
            | MusicPage::LocalFiles => None,
            // Home and My music lead to pages of the catalog too.
            MusicPage::Explore(Some(_)) => Some(
                self.back_history
                    .iter()
                    .rev()
                    .find(|location| !matches!(location.page, MusicPage::Explore(Some(_))))
                    .and_then(|location| match location.page {
                        MusicPage::Search(_) => location.tab,
                        MusicPage::Home | MusicPage::Library => Tab::of(&location.page),
                        _ => None,
                    })
                    .unwrap_or(Tab::Explore),
            ),
            page => Some(Tab::of(page).unwrap_or(Tab::Home)),
        }
    }

    /// The tab a search made on the open page belongs to: the marked one, or
    /// the last one an artist, album or playlist was reached through.
    pub(super) fn tab_to_search_in(&self) -> Tab {
        self.open_tab()
            .or_else(|| {
                let past = self.back_history.iter().rev();
                past.filter(|location| !location.settings)
                    .find_map(|location| location.tab.or_else(|| Tab::of(&location.page)))
            })
            .unwrap_or_default()
    }

    /// A tab was clicked: the search it was left with, or its own page. The
    /// latter also when that search is what it shows.
    pub(super) fn show_tab(&mut self, ctx: &egui::Context, tab: Tab) {
        let searching = !self.settings_open
            && matches!(self.page, MusicPage::Search(_))
            && self.search_tabs.open == tab;
        let query = self.search_tabs.query(tab).map(str::to_owned);
        match query.filter(|_| !searching) {
            Some(query) => self.open_search_in(ctx, tab, query),
            None if tab == Tab::Home => self.open_home(ctx),
            None => self.navigate_music(ctx, tab.page()),
        }
    }

    pub(super) fn open_search_in(&mut self, ctx: &egui::Context, tab: Tab, query: String) {
        self.navigate(
            ctx,
            NavigationLocation {
                page: MusicPage::Search(query),
                tab: Some(tab),
                settings: false,
                section: self.settings_section,
                filter: String::new(),
            },
        );
    }

    /// The page just opened is what its tab is left with.
    pub(super) fn remember_tab(&mut self, tab: Option<Tab>) {
        if self.settings_open {
            return;
        }
        if let MusicPage::Search(query) = &self.page {
            let tab = tab.unwrap_or_default();
            self.search_tabs.open = tab;
            self.search_tabs.keep(tab, Some(query.clone()));
        } else if let Some(tab) = Tab::of(&self.page) {
            self.search_tabs.keep(tab, None);
            // The field had the search of another page.
            if !self.search.input.is_empty()
                && self.search.input.trim() == self.search.results_query
            {
                self.search.input.clear();
                self.search.edit();
                self.search.stale_hints.clear();
            }
        }
    }
}
