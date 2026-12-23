//! The Movies and Series tabs as provider catalogs.
//!
//! Those tabs are not a filter over the rails: they ask the provider for the
//! next page of one of its catalogs (with the order and filters it declares) and
//! merge it into the Watch library, which is then reloaded, so cards, covers,
//! details and streams keep working exactly as they do for the rails.
//!
//! What a tab shows is the current feed's own ids — not every title the library
//! holds — so the rails never leak into a catalog and a search shows the
//! search's titles alone. A feed carries a generation: a page asked for before
//! the feed was replaced is dropped when it lands, so a slow answer cannot
//! repaint a tab the person has already changed.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use heronite_data::CollectionGame;
use heronite_i18n::tr;
use heronite_watch::catalog::{CatalogDescriptor, CatalogFilter, CatalogRequest, CatalogSort};

use super::CollectionView;
use crate::fork::watch::sources;

/// How many rows from the end the next page is asked for.
const PREFETCH_ROWS: usize = 2;
/// How long to wait after a failed page (a broken request must not spin the
/// grid: a fetch per frame is what made the screen blink).
const RETRY: Duration = Duration::from_secs(20);
/// How long a landed page waits before the library reloads, so pages that land
/// together (both tabs, a prefetch, a collection rail) cost one reload, not one
/// each. Short enough that a page still reads as arriving at once.
const RELOAD_SETTLE: Duration = Duration::from_millis(250);
/// Pages that brought nothing new before the feed gives up (a provider that
/// ignores `skip` would otherwise be asked for ever).
const EMPTY_PAGES: u8 = 2;
/// The catalog a tab shows before the list of them has arrived.
const DEFAULT_CATALOG: &str = "top";

/// Bumped when the person turns catalog sources on or off (Settings → Watch →
/// Catalogs): the tabs then fetch the list again instead of keeping the one
/// they cached.
static CATALOG_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Says the enabled sources changed.
pub(crate) fn catalogs_changed() {
    CATALOG_EPOCH.fetch_add(1, Ordering::SeqCst);
}

fn catalogs_epoch() -> u64 {
    CATALOG_EPOCH.load(Ordering::SeqCst)
}

/// The feed a tab source browses, when the tab is one of the catalog ones.
pub(super) fn feed_kind(source: &str) -> Option<&'static str> {
    match source {
        "type:movie" => Some("movie"),
        "type:series" => Some("series"),
        // Anime is a feed, not a kind of title: its series and films keep
        // their own kind (docs/WATCH-ANIME.md, D1).
        "type:anime" => Some("anime"),
        _ => None,
    }
}

/// One tab's catalog feed.
#[derive(Default)]
struct Feed {
    /// One per feed the tab has asked for: a page from an older generation is
    /// stale and dropped.
    generation: u64,
    /// The ids this feed shows: the tab lists these and nothing else.
    ids: BTreeSet<String>,
    /// A page has been asked for.
    requested: bool,
    /// Items already fetched (the provider's `skip`).
    skip: u32,
    /// A page is in flight.
    loading: bool,
    /// The provider has no more pages.
    done: bool,
    /// The catalog source the tab browses (a catalog belongs to one source).
    source: String,
    /// The catalog the tab shows.
    catalog: String,
    sort: CatalogSort,
    /// The chosen filters as `filter id → value`.
    filters: Vec<(String, String)>,
    /// The search the tab shows, once one is in.
    shown_query: Option<String>,
    /// The query being looked up, while it is in flight.
    looking_up: Option<String>,
    /// When a failed page may be tried again.
    retry_at: Option<Instant>,
    /// Pages in a row that brought nothing new.
    empty_pages: u8,
    /// The search that could not be asked: tried again at [`Self::retry_at`], not
    /// on the next frame.
    failed_query: Option<String>,
    /// The last page failed, and the person was told: an evening offline is one
    /// notice, not one every retry.
    failing: bool,
    /// How many times [`Self::ids`] changed.
    shown: u64,
}

impl Feed {
    /// Whether a page asked for in `generation` still belongs to this feed.
    fn accepts(&self, generation: u64) -> bool {
        self.generation == generation
    }

    /// Shows `ids`, instead of what the feed had or after it.
    fn show(&mut self, ids: impl IntoIterator<Item = String>, instead: bool) {
        if instead {
            self.ids.clear();
        }
        self.ids.extend(ids);
        self.shown += 1;
    }

    /// Whether `query` was just asked for in vain.
    fn waits_to_search(&self, query: &str, now: Instant) -> bool {
        self.failed_query.as_deref() == Some(query) && self.retry_at.is_some_and(|at| now < at)
    }

    /// A page could not be had. Whether the person should hear about it: once, and
    /// only when the tab has nothing kept to draw.
    fn failed(&mut self, now: Instant) -> bool {
        let first = self.skip == 0;
        self.failed_query = self.looking_up.take();
        self.retry_at = Some(now + RETRY);
        // Every layout asks for a first page still missing.
        self.requested &= !first;
        let told = std::mem::replace(&mut self.failing, true);
        !told && !(first && !self.ids.is_empty())
    }

    /// A new feed of the same tab: what was fetched belongs to the previous
    /// catalog, order, filter or search.
    fn reset(&mut self, generation: u64) {
        self.generation = generation;
        self.ids.clear();
        self.requested = false;
        self.skip = 0;
        self.done = false;
        self.empty_pages = 0;
        self.retry_at = None;
        self.failed_query = None;
        self.failing = false;
        self.shown += 1;
    }
}

/// The two feeds, and what the provider declared.
#[derive(Default)]
pub(super) struct WatchCatalog {
    feeds: HashMap<&'static str, Feed>,
    /// What the enabled sources declare, fetched once when a tab needs it:
    /// `(source id, catalog)`.
    declared: Option<Vec<(String, CatalogDescriptor)>>,
    /// The epoch `declared` was fetched in.
    declared_epoch: u64,
    loading_declared: bool,
    /// A source could not say what it declares: when to ask again.
    declared_retry: Option<Instant>,
    /// Whether the settings name any catalog source at all: the difference
    /// between "nothing is turned on" and "what is on has nothing for this tab".
    sources_on: bool,
    /// A reload is already waiting out [`RELOAD_SETTLE`]: a page that lands now
    /// rides on it.
    reload_pending: bool,
}

impl WatchCatalog {
    /// Whether a title belongs in the tab: only the feed's own items, and none
    /// before its first page — a catalog tab never shows the rails' titles and
    /// then replaces them.
    pub(super) fn visible(&self, kind: &str, id: &str) -> bool {
        self.feeds.get(kind).is_some_and(|feed| feed.ids.contains(id))
    }

    /// Grows whenever a tab's titles change: the console's lists are kept until the
    /// library or this does.
    pub(super) fn revision(&self) -> u64 {
        self.feeds.values().map(|feed| feed.shown).sum()
    }

    /// Whether a page is in flight (the grid says so at its end).
    pub(super) fn loading(&self, kind: &str) -> bool {
        self.feeds.get(kind).is_some_and(|feed| feed.loading)
    }
}

/// Where a filter's row stands, and how many steps it has: a **required** filter
/// is one of its values and nothing else (its first value is where an unset feed
/// already stands), an optional one has "All" before them.
pub(crate) fn filter_steps(filter: &CatalogFilter, chosen: Option<&str>) -> (usize, usize) {
    let position = chosen.and_then(|chosen| filter.values.iter().position(|value| value == chosen));
    match (filter.required, position) {
        (true, position) => (position.unwrap_or(0), filter.values.len().max(1)),
        (false, position) => (position.map_or(0, |index| index + 1), filter.values.len() + 1),
    }
}

/// The value a step of the row lands on: `None` is "no choice", which only an
/// optional filter can be.
pub(crate) fn filter_at(filter: &CatalogFilter, step: usize) -> Option<&str> {
    let index = if filter.required { Some(step) } else { step.checked_sub(1) };
    index.and_then(|index| filter.values.get(index)).map(String::as_str)
}

/// The filters a request carries: what the person chose, plus the first value of
/// every required filter still missing. A catalog that cannot be asked without
/// one (Cinemeta's `year`, TMDB's `adult`) is asked for its first, and the panel
/// then shows the choice the request already makes instead of "All".
fn with_required(descriptor: &CatalogDescriptor, mut filters: Vec<(String, String)>) -> Vec<(String, String)> {
    for filter in &descriptor.filters {
        if filter.required && !filters.iter().any(|(id, _)| *id == filter.id) {
            if let Some(value) = filter.values.first() {
                filters.push((filter.id.clone(), value.clone()));
            }
        }
    }
    filters
}

/// The titles of a tab's kind already in the library whose name holds `query`: what
/// a search shows before, or without, the sources' answer.
fn local_matches(games: &[Arc<CollectionGame>], kind: &str, query: &str) -> Vec<String> {
    let query = query.to_lowercase();
    games
        .iter()
        .filter(|game| game.title.to_lowercase().contains(&query))
        .filter(|game| {
            let anime = heronite_watch::types::AnimeIds::of_id(sources::id(game)).is_some();
            if kind == "anime" {
                anime
            } else {
                !anime && sources::kind(game) == kind
            }
        })
        .map(|game| sources::id(game).to_owned())
        .collect()
}

impl CollectionView {
    /// Reloads the library once the pages landing now have all landed.
    ///
    /// Every page (and every card that adopts its art) rewrites the projection; reloading after each one rebuilt the
    /// whole library many times a second while a tab filled. The first page
    /// starts the wait and later ones ride on it; a load already running still
    /// folds a reload asked during it into one (`reload_again`).
    pub(super) fn watch_reload_soon(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.watch.catalog.reload_pending, true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RELOAD_SETTLE).await;
            this.update(cx, |this, cx| {
                this.watch.catalog.reload_pending = false;
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    /// What the enabled sources declare for a tab's kind, in their order; empty
    /// until the list has been fetched.
    pub(super) fn watch_catalogs_of(&self, kind: &str) -> Vec<(String, CatalogDescriptor)> {
        self.watch.catalog.declared.clone().unwrap_or_default().into_iter().filter(|(_, catalog)| catalog.kind == kind).collect()
    }

    /// The source the tab browses: the one it chose, else the first enabled.
    /// Empty until a source's catalogs have arrived.
    pub(super) fn watch_feed_source(&self, kind: &str) -> String {
        match self.watch.catalog.feeds.get(kind).map(|feed| feed.source.clone()).filter(|source| !source.is_empty()) {
            Some(source) => source,
            None => self.watch_catalogs_of(kind).first().map(|(source, _)| source.clone()).unwrap_or_default(),
        }
    }

    /// The catalog the tab shows now: that source's first one by default, and when the
    /// one it was opened on is no longer declared.
    pub(super) fn watch_feed_catalog(&self, kind: &str) -> String {
        let source = self.watch_feed_source(kind);
        let mut declared: Vec<String> =
            self.watch_catalogs_of(kind).into_iter().filter(|(id, _)| *id == source).map(|(_, catalog)| catalog.id).collect();
        let chosen = self.watch.catalog.feeds.get(kind).map(|feed| feed.catalog.clone()).filter(|catalog| !catalog.is_empty());
        match chosen {
            Some(chosen) if declared.is_empty() || declared.contains(&chosen) => chosen,
            _ if declared.is_empty() => DEFAULT_CATALOG.to_owned(),
            _ => declared.swap_remove(0),
        }
    }

    /// The source and descriptor the tab is browsing now, with the sorts and
    /// filters that source declares.
    pub(super) fn watch_descriptor(&self, kind: &str) -> Option<(String, CatalogDescriptor)> {
        let (source, catalog) = (self.watch_feed_source(kind), self.watch_feed_catalog(kind));
        self.watch_catalogs_of(kind).into_iter().find(|(id, descriptor)| *id == source && descriptor.id == catalog)
    }

    /// What Settings calls a source (`cinemeta` → Cinemeta).
    pub(super) fn watch_source_name(&self, source: &str) -> String {
        heronite_watch::catalog::sources()
            .iter()
            .find(|candidate| candidate.descriptor().id == source)
            .map(|candidate| candidate.descriptor().name.to_owned())
            .unwrap_or_else(|| source.to_owned())
    }

    /// The order the tab shows now.
    pub(super) fn watch_feed_sort(&self, kind: &str) -> CatalogSort {
        self.watch.catalog.feeds.get(kind).map_or(CatalogSort::Popular, |feed| feed.sort)
    }

    /// The filters the tab shows now.
    pub(super) fn watch_feed_filters(&self, kind: &str) -> Vec<(String, String)> {
        self.watch.catalog.feeds.get(kind).map(|feed| feed.filters.clone()).unwrap_or_default()
    }

    /// Reads what the sources declared last time, then asks them: the tabs open on
    /// the first and never wait for the second. A source that could not be asked is
    /// asked again.
    pub(super) fn watch_catalogs_ensure(&mut self, cx: &mut Context<Self>) {
        // Turning a source on or off leaves the cached list stale: its chips and
        // its feeds go with it.
        let epoch = catalogs_epoch();
        if self.watch.catalog.declared_epoch != epoch {
            self.watch.catalog.declared_epoch = epoch;
            self.watch.catalog.declared = None;
            self.watch.catalog.loading_declared = false;
            self.watch.catalog.declared_retry = None;
            // A page in flight belongs to a feed that is gone now: bump each
            // feed's generation in place rather than dropping it, so the page
            // that lands is refused instead of painted into a new feed.
            for feed in self.watch.catalog.feeds.values_mut() {
                let generation = feed.generation + 1;
                feed.reset(generation);
            }
        }
        let wait = self.watch.catalog.declared_retry.map_or(self.watch.catalog.declared.is_some(), |at| Instant::now() < at);
        if wait || self.watch.catalog.loading_declared {
            return;
        }
        self.watch.catalog.loading_declared = true;
        let app = self.app_paths.clone();
        let open = self.watch.catalog.declared.is_some();
        cx.spawn(async move |this, cx| {
            // An older answer must not win over the newer one: the sources may
            // change while this list is being fetched.
            let current = move |this: &Self| this.watch.catalog.declared_epoch == epoch;
            if !open {
                let app = app.clone();
                let (kept, on) = cx
                    .background_spawn(async move {
                        let ids = heronite_watch::settings::read(&app).catalog_sources;
                        (heronite_watch::catalog::declared_kept(&app, &ids), !ids.is_empty())
                    })
                    .await;
                this.update(cx, |this, cx| {
                    if current(this) && !kept.is_empty() {
                        this.watch.catalog.declared = Some(kept);
                        this.watch.catalog.sources_on = on;
                        cx.notify();
                    }
                })
                .ok();
            }
            let (declared, on) = cx
                .background_spawn(async move {
                    let ids = heronite_watch::settings::read(&app).catalog_sources;
                    (heronite_watch::catalog::declared(&app, &ids), !ids.is_empty())
                })
                .await;
            this.update(cx, |this, cx| {
                if !current(this) {
                    log::debug!("watch catalogs: a stale list was dropped");
                    return;
                }
                this.watch.catalog.loading_declared = false;
                log::info!("watch catalogs: {} declared", declared.catalogs.len());
                this.watch.catalog.declared_retry = declared.missed.then(|| Instant::now() + RETRY);
                if declared.missed {
                    Self::watch_look_again(cx);
                }
                this.watch.catalog.declared = Some(declared.catalogs);
                this.watch.catalog.sources_on = on;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Draws once more when a retry is due: the tabs ask while they are drawn, and
    /// a screen nobody touches draws nothing.
    fn watch_look_again(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY + Duration::from_millis(100)).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Shows another catalog, order or set of filters: the tab starts again at
    /// the first page and the previous feed's pages leave the library.
    pub(super) fn watch_feed_select(
        &mut self,
        kind: &'static str,
        source: String,
        catalog: String,
        sort: CatalogSort,
        filters: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let feed = self.watch.catalog.feeds.entry(kind).or_default();
        if feed.requested && feed.source == source && feed.catalog == catalog && feed.sort == sort && feed.filters == filters {
            return;
        }
        feed.source = source;
        feed.catalog = catalog;
        feed.sort = sort;
        feed.filters = filters;
        feed.shown_query = None;
        feed.looking_up = None;
        let generation = feed.generation + 1;
        feed.reset(generation);
        self.watch_feed_fetch(kind, cx);
    }

    /// Keeps the tab's catalogue coming: the first page when there is none, and
    /// the next one when the grid's last visible row is near the end of what is
    /// loaded. Called from the grid's render, so it must be a no-op unless a
    /// page is genuinely due.
    pub(super) fn watch_feed_advance(&mut self, kind: &'static str, visible_end: usize, rows: usize, cx: &mut Context<Self>) {
        // Nothing to browse by until the enabled sources have answered: a feed
        // must never ask a source the person turned off.
        self.watch_catalogs_ensure(cx);
        if self.watch.catalog.declared.is_none() || self.watch_catalogs_of(kind).is_empty() {
            return;
        }
        let feed = self.watch.catalog.feeds.entry(kind).or_default();
        if feed.done || feed.loading || feed.looking_up.is_some() {
            return;
        }
        if feed.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        if !feed.requested || visible_end + PREFETCH_ROWS >= rows.saturating_sub(1) {
            self.watch_feed_fetch(kind, cx);
        }
    }

    /// Asks for a catalogue tab's first page, whatever layout draws it: the
    /// grid pages itself, but a Series X or Cinema tab of `type:movie` would
    /// otherwise draw nothing. It never asks for a second page — scrolling is
    /// the grid's business.
    pub(super) fn watch_feed_start(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        self.watch_catalogs_ensure(cx);
        if self.watch.catalog.declared.is_none() || self.watch_catalogs_of(kind).is_empty() {
            return;
        }
        let feed = self.watch.catalog.feeds.entry(kind).or_default();
        if feed.requested || feed.loading || feed.done || feed.looking_up.is_some() {
            return;
        }
        if feed.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        self.watch_feed_fetch(kind, cx);
    }

    /// The search the tab shows, or the catalog again when the box is empty.
    pub(super) fn watch_feed_search(&mut self, kind: &'static str, query: String, cx: &mut Context<Self>) {
        let feed = self.watch.catalog.feeds.entry(kind).or_default();
        if feed.loading
            || feed.looking_up.as_deref() == Some(query.as_str())
            || (feed.shown_query.as_deref() == Some(query.as_str()) && feed.requested)
            || feed.waits_to_search(&query, Instant::now())
        {
            return;
        }
        // A new search starts on what is here; the answer takes its place. The same
        // one again, after a failure, keeps what it shows.
        if feed.failed_query.as_deref() != Some(query.as_str()) {
            let generation = feed.generation + 1;
            feed.reset(generation);
            let here = self.lib.as_ref().map(|lib| local_matches(&lib.games, kind, &query)).unwrap_or_default();
            feed.show(here, true);
        }
        feed.shown_query = None;
        feed.looking_up = Some(query);
        self.watch_feed_fetch(kind, cx);
    }

    /// The tab's search box was cleared: the catalog shows again.
    pub(super) fn watch_feed_clear_search(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let Some(feed) = self.watch.catalog.feeds.get_mut(kind) else { return };
        if feed.loading || (feed.shown_query.is_none() && feed.looking_up.is_none() && feed.failed_query.is_none()) {
            return;
        }
        feed.shown_query = None;
        feed.looking_up = None;
        let generation = feed.generation + 1;
        feed.reset(generation);
        self.watch_feed_fetch(kind, cx);
    }

    /// What a catalog tab says when it has nothing to show: the sources are
    /// still being read, none is turned on, none of those on has a catalog for
    /// this tab (Simkl lists series only), a source answered nothing, or the feed
    /// is empty — never the rails' titles.
    pub(super) fn watch_catalog_empty(&self, kind: &str) -> gpui_kit::AnyElement {
        let icon = crate::icons::Icon::GridView;
        if self.watch.catalog.declared.is_none() {
            return crate::console::kit::empty(icon, tr!("Loading titles…"), tr!("Asking the catalog sources you turned on."))
                .into_any_element();
        }
        if self.watch_catalogs_of(kind).is_empty() {
            // "Nothing is on" and "what is on has nothing here" are different
            // answers, and only the first is a reason to open Settings. The flag
            // comes with the declared list: a render must not read the file.
            if !self.watch.catalog.sources_on {
                return crate::console::kit::empty(
                    icon,
                    tr!("No catalog providers are on"),
                    tr!("Turn one on in Settings → Watch → Sources (Catalogs)."),
                )
                .into_any_element();
            }
            return crate::console::kit::empty(
                icon,
                tr!("Nothing to browse here"),
                tr!("The catalog sources you turned on have nothing for this tab, or could not be read."),
            )
            .into_any_element();
        }
        if self.watch_feed_loading(kind) {
            return crate::console::kit::empty(icon, tr!("Loading titles…"), tr!("The first page is on its way.")).into_any_element();
        }
        crate::console::kit::empty(icon, tr!("Nothing here yet"), tr!("Pick another catalog above, or search.")).into_any_element()
    }

    /// Whether the tab is waiting for a page (the grid says so under it).
    pub(super) fn watch_feed_loading(&self, kind: &str) -> bool {
        self.watch.catalog.loading(kind)
    }

    /// Fetches the next page of the tab's feed. The first page of a feed
    /// replaces that kind's pages; later ones are merged, so scrolling deeper
    /// keeps what is already there.
    fn watch_feed_fetch(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if self.watch.catalog.feeds.get(kind).is_some_and(|feed| feed.loading) {
            return;
        }
        // A feed asked for before the declared list arrived still knows whose it
        // is: the first source, its first catalog. Nothing to browse by is no
        // fetch at all — and never a latch left on.
        let declared = self.watch_catalogs_of(kind);
        let Some((first_source, first_catalog)) = declared.first() else {
            return;
        };
        let feed = self.watch.catalog.feeds.entry(kind).or_default();
        feed.requested = true;
        feed.loading = true;
        let generation = feed.generation;
        let first = feed.skip == 0;
        if feed.source.is_empty() {
            feed.source.clone_from(first_source);
            if feed.catalog.is_empty() {
                feed.catalog.clone_from(&first_catalog.id);
            }
        }
        let source = feed.source.clone();
        if let Some((_, descriptor)) = declared.iter().find(|(id, catalog)| *id == feed.source && catalog.id == feed.catalog) {
            feed.filters = with_required(descriptor, feed.filters.clone());
        }
        let request = CatalogRequest {
            kind: kind.to_owned(),
            catalog: feed.catalog.clone(),
            skip: feed.skip,
            search: feed.looking_up.clone(),
            sort: feed.sort,
            filters: feed.filters.clone(),
            // A tab browses a catalogue anybody can browse; the account's own
            // suggestions are a rail, not a feed.
        };
        let app = self.app_paths.clone();
        // The titles this feed left in the library are drawn while its first page
        // is asked for, and for as long as it cannot be had.
        let kept = (first && request.search.is_none() && feed.ids.is_empty()).then(|| (app.clone(), source.clone(), request.clone()));
        cx.spawn(async move |this, cx| {
            if let Some((app, source, request)) = kept {
                let kept = cx.background_spawn(async move { heronite_watch::catalog::kept_feed(&app, &source, &request) }).await;
                this.update(cx, |this, cx| {
                    let feed = this.watch.catalog.feeds.entry(kind).or_default();
                    if feed.accepts(generation) && !kept.is_empty() {
                        feed.show(kept, true);
                        cx.notify();
                    }
                })
                .ok();
            }
            let result = cx
                .background_spawn(async move {
                    // The facade builds the catalog's own transport: a page can be
                    // a whole CDN file, and the app's default one would cut it.
                    // A search is added beside the catalogue's page, which is what
                    // the tab goes back to, offline too.
                    if first && request.search.is_none() {
                        heronite_watch::catalog::replace(&app, &source, &request)
                    } else {
                        heronite_watch::catalog::more(&app, &source, &request)
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                let feed = this.watch.catalog.feeds.entry(kind).or_default();
                if !feed.accepts(generation) {
                    // The person changed catalog, order, filter or search while
                    // this page was in flight: it belongs to a feed that is gone.
                    // The latch is released here, or the tab would wait for ever.
                    feed.loading = false;
                    log::debug!("watch catalog {kind}: a stale page was dropped");
                    return;
                }
                feed.loading = false;
                feed.retry_at = None;
                match result {
                    Ok((page, added)) => {
                        feed.failing = false;
                        feed.failed_query = None;
                        let items = page.items;
                        let mut done = !page.more;
                        feed.show(items.iter().map(|item| item.key.id.as_str().to_owned()), first);
                        if let Some(query) = feed.looking_up.take() {
                            // A search is one page: Cinemeta does not paginate it.
                            done = true;
                            feed.skip = feed.skip.saturating_add(page.consumed);
                            feed.shown_query = Some(query);
                            feed.empty_pages = 0;
                        } else {
                            feed.skip = feed.skip.saturating_add(page.consumed);
                            feed.empty_pages = if added == 0 && !items.is_empty() { feed.empty_pages.saturating_add(1) } else { 0 };
                        }
                        // A page that brings nothing new twice stops the feed: it
                        // would otherwise be asked for again as soon as it lands.
                        feed.done = done || feed.empty_pages >= EMPTY_PAGES;
                        log::info!("watch catalog {kind}: {} items, {added} new", items.len());
                        if added > 0 {
                            // The library the screens read now holds the page.
                            this.watch_reload_soon(cx);
                        }
                    }
                    Err(error) => {
                        let say = feed.failed(Instant::now());
                        log::warn!("watch catalog {kind}: {error:#}");
                        Self::watch_look_again(cx);
                        if say {
                            this.watch_notify(tr!("Could not load more titles: {error}", error = format!("{error:#}")), true, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_required_filter_has_no_empty_step() {
        let required =
            CatalogFilter { id: "adult".into(), label: "adult".into(), values: vec!["hide".into(), "show".into()], required: true };
        assert_eq!(filter_steps(&required, None), (0, 2), "no `All`: the row starts on its first value");
        assert_eq!(filter_steps(&required, Some("show")), (1, 2));
        assert_eq!(filter_at(&required, 0).map(str::to_owned), Some("hide".to_owned()));
        assert_eq!(filter_at(&required, 1).map(str::to_owned), Some("show".to_owned()));
        assert_eq!(filter_at(&required, 2), None, "a required row never lands on no choice");

        let optional = CatalogFilter { id: "genre".into(), label: "genre".into(), values: vec!["Action".into()], required: false };
        assert_eq!(filter_steps(&optional, None), (0, 2), "All, then the value");
        assert_eq!(filter_steps(&optional, Some("Action")), (1, 2));
        assert_eq!(filter_at(&optional, 0), None, "an optional row's first step is All");
        assert_eq!(filter_at(&optional, 1).map(str::to_owned), Some("Action".to_owned()));
    }

    #[test]
    fn a_required_filter_is_filled_from_its_first_value() {
        let descriptor = CatalogDescriptor {
            id: "discover".into(),
            name: "TMDB".into(),
            kind: "movie".into(),
            sorts: vec![CatalogSort::Popular],
            filters: vec![
                CatalogFilter { id: "adult".into(), label: "adult".into(), values: vec!["hide".into(), "show".into()], required: true },
                CatalogFilter { id: "genre".into(), label: "genre".into(), values: vec!["Action".into()], required: false },
            ],
            search: true,
            paging: true,
        };
        assert_eq!(
            with_required(&descriptor, Vec::new()),
            [("adult".to_owned(), "hide".to_owned())],
            "a catalog that cannot be asked without a choice gets its first, and Hide is the safe one"
        );
        let chosen = vec![("adult".to_owned(), "show".to_owned())];
        assert_eq!(with_required(&descriptor, chosen.clone()), chosen, "a choice is kept as it is");
    }

    #[test]
    fn only_the_movies_and_series_tabs_are_catalogs() {
        assert_eq!(feed_kind("type:movie"), Some("movie"));
        assert_eq!(feed_kind("type:series"), Some("series"));
        assert_eq!(feed_kind("type:anime"), Some("anime"));
        assert_eq!(feed_kind("all"), None);
        assert_eq!(feed_kind("genre:Action"), None);
    }

    #[test]
    fn a_tab_shows_only_its_feed() {
        let mut catalog = WatchCatalog::default();
        assert!(!catalog.visible("movie", "tt1"), "before its first page, a catalog tab is empty");
        let feed = catalog.feeds.entry("movie").or_default();
        feed.requested = true;
        feed.ids.insert("tt0133093".to_owned());
        assert!(catalog.visible("movie", "tt0133093"));
        assert!(!catalog.visible("movie", "tt0234215"), "a title the feed did not send is not in the tab");
        assert!(!catalog.visible("series", "tt0234215"), "the other tab has its own feed");
    }

    #[test]
    fn resetting_a_feed_forgets_its_pages_and_its_ids() {
        let mut feed = Feed { catalog: "top".into(), sort: CatalogSort::Popular, ..Feed::default() };
        feed.ids.insert("tt1".to_owned());
        feed.skip = 100;
        feed.requested = true;
        feed.done = true;
        feed.reset(7);
        assert_eq!(feed.generation, 7);
        assert!(feed.ids.is_empty() && !feed.requested && feed.skip == 0 && !feed.done);
    }

    #[test]
    fn a_page_from_a_feed_the_person_left_is_not_accepted() {
        let mut feed = Feed::default();
        feed.reset(3);
        assert!(feed.accepts(3), "the current feed's page lands");
        assert!(!feed.accepts(2), "a page from before the change does not");
    }

    #[test]
    fn a_feed_reports_its_page_in_flight() {
        let mut catalog = WatchCatalog::default();
        assert!(!catalog.loading("movie"));
        catalog.feeds.entry("movie").or_default().loading = true;
        assert!(catalog.loading("movie"));
        assert!(!catalog.loading("series"));
    }

    #[test]
    fn a_search_that_failed_is_not_asked_again_on_the_next_frame() {
        let now = Instant::now();
        let mut feed = Feed { looking_up: Some("dune".into()), ..Feed::default() };
        assert!(feed.failed(now), "said once");
        assert!(feed.waits_to_search("dune", now));
        assert!(!feed.waits_to_search("dune 2", now), "another search is asked at once");
        assert!(!feed.waits_to_search("dune", now + RETRY), "and this one when its wait is over");
        feed.looking_up = Some("dune".into());
        assert!(!feed.failed(now + RETRY), "still offline: nothing new to say");
    }

    #[test]
    fn a_tab_drawn_from_what_is_kept_does_not_complain() {
        let mut feed = Feed::default();
        feed.show(["tt1".to_owned()], true);
        assert!(!feed.failed(Instant::now()), "its titles are on the screen");
    }

    #[test]
    fn a_change_of_titles_is_noticed_without_a_new_library() {
        let mut catalog = WatchCatalog::default();
        let before = catalog.revision();
        catalog.feeds.entry("movie").or_default().show(["tt1".to_owned()], true);
        let shown = catalog.revision();
        assert_ne!(before, shown, "a search that finds only what the library has");
        catalog.feeds.entry("movie").or_default().reset(1);
        assert_ne!(shown, catalog.revision());
    }
}
