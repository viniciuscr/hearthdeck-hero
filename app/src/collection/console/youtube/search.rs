//! The Search tab: all of YouTube, on the grid the catalogues have. What is typed and
//! picked is asked once the panel or the keyboard closes; what it found stays until the
//! next search, and is on this page alone until it is played.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;
use heronite_i18n::tr;
use heronite_watch::youtube::{self, Found, Length, Order, Query, Uploaded};

use super::super::filters::Item;
use crate::collection::CollectionView;
use crate::console::kit;
use crate::fork::watch::{sources, videos};
use crate::icons::Icon;

/// The rows beside the words, in the order they are drawn.
const ROWS: usize = 4;

#[derive(Default)]
pub(super) struct SearchUi {
    /// The page was on screen at the last draw.
    here: bool,
    /// The words of the pages not on screen: this one's, or the other tabs'.
    other: String,
    /// What is picked; its words are the console's while the page is on screen.
    picked: Query,
    found: Found,
    /// The videos no other page has.
    only: HashSet<String>,
    asking: bool,
    failed: Option<(Query, String)>,
}

impl CollectionView {
    /// The space was just opened: the page is as it was left.
    pub(super) fn video_search_opened(&mut self) {
        self.video_search_read();
        let ui = &mut self.console.youtube.search;
        ui.here = false;
        ui.other = ui.found.query.text.clone();
        ui.picked = ui.found.query.clone();
        ui.failed = None;
    }

    /// Before the library is read again: which of its videos are only a search's.
    pub(super) fn video_search_read(&mut self) {
        let found = youtube::found(&self.app_paths);
        self.console.youtube.search.only = youtube::only_found(&self.app_paths, &found);
        self.console.youtube.search.found = found;
    }

    pub(in crate::collection::console) fn on_video_search(&self) -> bool {
        self.is_youtube() && self.console.results.is_none() && self.console_tab_spec().1.source == videos::SEARCH
    }

    fn video_query(&self) -> Query {
        Query { text: self.console.search.trim().to_owned(), ..self.console.youtube.search.picked.clone() }
    }

    /// Asked at each draw: a new search starts when the person is done with the words
    /// and the filters.
    pub(super) fn video_search_tick(&mut self, cx: &mut Context<Self>) {
        let here = self.on_video_search();
        if here != self.console.youtube.search.here {
            // The other tabs' words narrow what they show, and are not a search here.
            self.console.youtube.search.here = here;
            std::mem::swap(&mut self.console.search, &mut self.console.youtube.search.other);
            cx.notify();
        }
        if !here || self.video_search_editing() || self.console.youtube.search.asking {
            return;
        }
        let query = self.video_query();
        let ui = &mut self.console.youtube.search;
        if query.text.is_empty() || query == ui.found.query || ui.failed.as_ref().is_some_and(|(failed, _)| *failed == query) {
            return;
        }
        (ui.asking, ui.failed) = (true, None);
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let (query, answer) = cx
                .background_spawn(async move {
                    let answer = youtube::search(&app, &query);
                    (query, answer)
                })
                .await;
            this.update(cx, |this, cx| {
                this.console.youtube.search.asking = false;
                if let Err(error) = answer {
                    log::warn!("youtube: the search failed: {error:#}");
                    this.console.youtube.search.failed = Some((query, format!("{error:#}")));
                }
                this.youtube_changed(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// L3: the same search again.
    pub(super) fn video_search_again(&mut self) {
        let ui = &mut self.console.youtube.search;
        ui.failed = None;
        ui.found.query = Query::default();
    }

    /// The panel or the keyboard is open.
    fn video_search_editing(&self) -> bool {
        self.console.filters.is_some() || self.console.overlay.is_some()
    }

    /// Whether what was found is what is asked for now.
    fn video_search_stands(&self) -> bool {
        let asked = self.video_query();
        !asked.text.is_empty() && (self.video_search_editing() || asked == self.console.youtube.search.found.query)
    }

    /// The videos of the page, in YouTube's order.
    pub(in crate::collection::console) fn videos_found(&self) -> Vec<Arc<CollectionGame>> {
        let Some(lib) = self.lib.as_ref().filter(|_| self.on_video_search() && self.video_search_stands()) else { return Vec::new() };
        let known: HashMap<&str, &Arc<CollectionGame>> = lib.games.iter().map(|game| (sources::id(game), game)).collect();
        self.console
            .youtube
            .search
            .found
            .videos
            .iter()
            .filter_map(|video| known.get(video.id.as_str()).map(|game| (*game).clone()))
            .collect()
    }

    /// Whether only the search knows the video: no other page shows it.
    pub(in crate::collection::console) fn only_video_found(&self, game: &CollectionGame) -> bool {
        self.console.youtube.search.only.contains(sources::id(game))
    }

    /// Whether the page is empty and A opens the keyboard.
    pub(super) fn video_search_waits(&self) -> bool {
        let tab = self.console_tab_spec().0;
        let on_chips = self.console.tab_navs.get(tab).is_some_and(|nav| nav.grid.toolbar.is_some());
        !on_chips && !self.console.youtube.search.asking && self.videos_found().is_empty()
    }

    pub(in crate::collection::console) fn render_no_videos_found(&self) -> AnyElement {
        let ui = &self.console.youtube.search;
        let asked = self.video_query();
        // Found, and not in the library the screens read yet.
        let landing = asked == ui.found.query && !ui.found.videos.is_empty();
        let (title, about): (&str, SharedString) = if asked.text.is_empty() {
            (tr!("Search all of YouTube"), tr!("Press A and type what you look for.").into())
        } else if let Some((_, error)) = ui.failed.as_ref().filter(|(failed, _)| *failed == asked) {
            (tr!("YouTube did not answer"), error.clone().into())
        } else if landing || asked != ui.found.query {
            (tr!("Searching YouTube\u{2026}"), SharedString::default())
        } else {
            (tr!("No videos found"), tr!("Try other words, or take a filter off.").into())
        };
        kit::empty(Icon::BrandYouTube, title, about).into_any_element()
    }

    pub(in crate::collection::console) fn video_search_items(&self) -> Vec<Item> {
        let rows = (0..ROWS).map(Item::Filter).filter(|item| self.video_search_row(*item).is_some());
        std::iter::once(Item::Search).chain(rows).collect()
    }

    /// A row of the page: its name, its values, and which one is on. `None` for any
    /// other row, and on any other page.
    pub(in crate::collection::console) fn video_search_row(&self, item: Item) -> Option<(SharedString, Vec<SharedString>, usize)> {
        let Item::Filter(row) = item else { return None };
        if !self.on_video_search() {
            return None;
        }
        let ui = &self.console.youtube.search;
        let at = |place: Option<usize>| place.unwrap_or(0);
        Some(match row {
            0 => {
                let names: [SharedString; 2] = Order::ALL.map(|order| match order {
                    Order::Relevance => tr!("Relevance").into(),
                    Order::Views => tr!("Most viewed").into(),
                });
                (tr!("Sort").into(), names.to_vec(), at(Order::ALL.iter().position(|order| *order == ui.picked.order)))
            }
            1 => {
                let names: [SharedString; 4] = Length::ALL.map(|length| match length {
                    Length::Any => tr!("Any length").into(),
                    Length::Short => tr!("Under 4 min").into(),
                    Length::Medium => tr!("4\u{2013}20 min").into(),
                    Length::Long => tr!("Over 20 min").into(),
                });
                (tr!("Length").into(), names.to_vec(), at(Length::ALL.iter().position(|length| *length == ui.picked.length)))
            }
            2 => {
                let names: [SharedString; 5] = Uploaded::ALL.map(|uploaded| match uploaded {
                    Uploaded::Any => tr!("Any time").into(),
                    Uploaded::Today => tr!("Today").into(),
                    Uploaded::Week => tr!("This week").into(),
                    Uploaded::Month => tr!("This month").into(),
                    Uploaded::Year => tr!("This year").into(),
                });
                (tr!("Uploaded").into(), names.to_vec(), at(Uploaded::ALL.iter().position(|uploaded| *uploaded == ui.picked.uploaded)))
            }
            _ => {
                let recent = &ui.found.recent;
                if recent.is_empty() {
                    return None;
                }
                let on = recent.iter().position(|text| text.eq_ignore_ascii_case(self.console.search.trim()));
                (tr!("Recent").into(), recent.iter().map(|text| text.clone().into()).collect(), at(on))
            }
        })
    }

    /// The value `index` of `item`. `false` for a row that is not this page's.
    pub(in crate::collection::console) fn video_search_pick(&mut self, item: Item, index: usize) -> bool {
        let Some((_, values, _)) = self.video_search_row(item) else { return false };
        let picked = &mut self.console.youtube.search.picked;
        match item {
            Item::Filter(0) => picked.order = Order::ALL.get(index).copied().unwrap_or_default(),
            Item::Filter(1) => picked.length = Length::ALL.get(index).copied().unwrap_or_default(),
            Item::Filter(2) => picked.uploaded = Uploaded::ALL.get(index).copied().unwrap_or_default(),
            _ => {
                if let Some(text) = values.get(index) {
                    self.console.search = text.to_string();
                }
            }
        }
        self.console_show_filtered();
        true
    }

    /// X on a chip: that row back to its first value, and the searches made forgotten.
    pub(in crate::collection::console) fn video_search_reset(&mut self, item: Item) -> bool {
        if item != Item::Filter(ROWS - 1) {
            return self.video_search_pick(item, 0);
        }
        if !self.on_video_search() {
            return false;
        }
        if let Err(error) = youtube::forget_recent(&self.app_paths) {
            log::warn!("youtube: {error:#}");
        }
        self.console.youtube.search.found.recent.clear();
        true
    }

    /// X in the panel: every filter of the page off.
    pub(in crate::collection::console) fn video_search_reset_all(&mut self) {
        if self.on_video_search() {
            self.console.youtube.search.picked = Query::default();
        }
    }
}
