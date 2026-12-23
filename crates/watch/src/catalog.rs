//! Browsing a catalog a page at a time, into the Watch library.
//!
//! The Movies and Series tabs are not a filter over the rails: they ask the
//! catalog source for the next page of a catalog (`top`, a genre, a search) and
//! it into the same projection the rest of the screens read, so cards, details,
//! streams and progress keep working unchanged. Everything here is blocking:
//! the app calls it from a background task.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use heronite_data::paths::AppPaths;

use heronite_watch_animeids::list::{self, AnimeSet};
use heronite_watch_core::catalog::CatalogCtx;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::metadata::ShowPart;
use heronite_watch_state::collection;
use heronite_watch_state::store::StoreCredentials;

pub use heronite_watch_core::catalog::{
    CatalogDescriptor, CatalogFilter, CatalogPage, CatalogRequest, CatalogSort, CatalogSourceDescriptor, WatchCatalogSource, TYPE_FILTER,
};

/// How much of a catalog answer the transport keeps. A page can be one whole CDN
/// file — Simkl's airing calendar is ~2.5 MB of JSON for a month of shows — where
/// the default megabyte is for manifests and detail records.
const CATALOG_BYTES: u64 = 8 << 20;
/// A CDN file of that size deserves longer than a manifest does.
const CATALOG_TIMEOUT: Duration = Duration::from_secs(30);

/// How much of the anime list the transport keeps: the mapping file is ~6 MB
/// and grows with every season, so it gets room of its own rather than raising
/// every catalogue answer's cap.
const ANIME_LIST_BYTES: u64 = 32 << 20;
/// Its timeout: one download a day, on whatever line the box has.
const ANIME_LIST_TIMEOUT: Duration = Duration::from_secs(90);

/// The transport a catalog is read with: the app's own, with room for a whole
/// list file.
fn catalog_transport() -> UreqTransport {
    UreqTransport::with_limits(CATALOG_TIMEOUT, CATALOG_BYTES)
}

/// The catalog sources this build has, and which of them the person turned on.
pub fn sources() -> &'static [&'static dyn WatchCatalogSource] {
    heronite_watch_catalogs::sources()
}

/// The sources the settings turn on, in the order they are listed.
pub fn enabled(ids: &[String]) -> Vec<&'static dyn WatchCatalogSource> {
    heronite_watch_catalogs::enabled(ids)
}

/// The catalogs a source offers the tabs: its own manifest decides, so the
/// screens render what it declares instead of assuming Cinemeta's.
pub fn catalogs(app: &AppPaths, provider: &str) -> Result<Vec<CatalogDescriptor>> {
    let http = catalog_transport();
    catalogs_with(&http, app, provider)
}

/// What the enabled sources declare, in their order: `(source id, catalog)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Declared {
    pub catalogs: Vec<(String, CatalogDescriptor)>,
    /// A source could not be asked. What it declared last time is in `catalogs`,
    /// when there was a last time.
    pub missed: bool,
}

/// Where the last lists are kept, beside the catalogue's other cache.
fn declared_path(app: &AppPaths) -> PathBuf {
    app.cache.join(heronite_watch_state::catalog_cache::ROOT).join("declared.json")
}

type DeclaredFile = std::collections::BTreeMap<String, Vec<CatalogDescriptor>>;

/// What the enabled sources declared last time. No network: a tab opens on this and
/// asks behind it.
pub fn declared_kept(app: &AppPaths, ids: &[String]) -> Vec<(String, CatalogDescriptor)> {
    let file: DeclaredFile = heronite_data::json_store::read(&declared_path(app)).unwrap_or_default();
    listed(&file, ids)
}

fn listed(file: &DeclaredFile, ids: &[String]) -> Vec<(String, CatalogDescriptor)> {
    ids.iter().flat_map(|id| file.get(id).into_iter().flatten().map(move |catalog| (id.clone(), catalog.clone()))).collect()
}

/// Asks the enabled sources what they declare, and keeps it.
pub fn declared(app: &AppPaths, ids: &[String]) -> Declared {
    declared_by(app, ids, &|id| catalogs(app, id))
}

fn declared_by(app: &AppPaths, ids: &[String], ask: &dyn Fn(&str) -> Result<Vec<CatalogDescriptor>>) -> Declared {
    let mut file: DeclaredFile = heronite_data::json_store::read(&declared_path(app)).unwrap_or_default();
    let before = file.clone();
    let mut missed = false;
    let ids: Vec<String> = enabled(ids).iter().map(|source| source.descriptor().id.to_owned()).collect();
    for id in &ids {
        match ask(id) {
            Ok(catalogs) => _ = file.insert(id.clone(), catalogs),
            // One source failing (a missing key, an outage) must not take the
            // others' catalogs away, nor its own from last time.
            Err(error) => {
                log::warn!("watch catalogs {id}: {error:#}");
                missed = true;
            }
        }
    }
    if file != before {
        if let Err(error) = heronite_data::json_store::write(&declared_path(app), &file) {
            log::warn!("watch catalogs: keeping what the sources declare: {error:#}");
        }
    }
    Declared { catalogs: listed(&file, &ids), missed }
}

/// The ids a feed's pages left in the library, from this run or an earlier one. No
/// network: what a tab draws while its first page is asked for.
pub fn kept_feed(app: &AppPaths, source: &str, request: &CatalogRequest) -> Vec<String> {
    use heronite_watch_core::title::RailMark;
    let key = feed_key(source, request);
    let listed = |mark: &RailMark| matches!(mark, RailMark::Feed { catalog, .. } if *catalog == key);
    let titles = collection::titles(&app.cache.join(collection::ROOT));
    titles.into_iter().filter(|title| title.rails.iter().any(listed)).map(|title| title.key.id.as_str().to_owned()).collect()
}

/// [`catalogs`] with an injected transport, for tests.
pub fn catalogs_with(http: &dyn Transport, app: &AppPaths, source: &str) -> Result<Vec<CatalogDescriptor>> {
    let credentials = StoreCredentials::new(app);
    let ids = heronite_watch_state::catalog_cache::CatalogIds::at(app);
    let ctx = CatalogCtx { http, credentials: &credentials, cache: Some(&ids) };
    source_of(source)?.catalogs(&ctx)
}

/// The catalog source with `id`, or a fault naming it.
fn source_of(id: &str) -> Result<&'static dyn WatchCatalogSource> {
    heronite_watch_catalogs::find(id).ok_or_else(|| anyhow!("Unknown catalog source: {id}"))
}

/// The key a page's items carry: the kind, the source, the catalog, the order
/// and the filters that produced them. The kind leads because the projection
/// replaces a whole kind's pages by prefix; the source follows because two
/// sources may name a catalog alike.
pub fn feed_key(source: &str, request: &CatalogRequest) -> String {
    let mut key = format!("{}:{source}:{}:{:?}", request.kind, request.catalog.trim(), request.sort);
    for (id, value) in &request.filters {
        key.push_str(&format!(";{id}={value}"));
    }
    // A search's titles are not the catalogue's: kept under its key, they would be
    // what the tab opens on next time.
    if let Some(query) = &request.search {
        key.push_str(&format!(";search={query}"));
    }
    key
}

/// One page of a catalog, from the provider that owns it.
pub fn page(app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<CatalogPage> {
    let http = catalog_transport();
    let list = UreqTransport::with_limits(ANIME_LIST_TIMEOUT, ANIME_LIST_BYTES);
    page_reading(&http, &list, app, source, request)
}

/// [`page`] with an injected transport, for tests.
///
/// Movies and Series leave out what the anime list names (Settings → Watch →
/// Hide anime), so the filter sits here, where every page of those kinds is
/// made, and not in a screen.
pub fn page_with(http: &dyn Transport, app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<CatalogPage> {
    page_reading(http, http, app, source, request)
}

/// [`page_with`], the anime list read through `list`.
fn page_reading(http: &dyn Transport, list: &dyn Transport, app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<CatalogPage> {
    let settings = heronite_watch_state::settings::read(app);
    let hide =
        matches!(request.kind.as_str(), "movie" | "series") && settings.hide_anime && anime_tab_has_a_source(&settings.catalog_sources);
    let anime = request.kind == ANIME_KIND;
    // What the feed's earlier pages hold: a show they list is not listed again
    // for another of its seasons.
    let mut before: Option<Vec<String>> = None;
    page_sifted(http, app, source, request, &mut |page| {
        let Some(set) = (hide || anime).then(|| anime_set(list, app)).flatten() else { return false };
        if anime {
            one_key_per_anime(page, &set);
            let before = before.get_or_insert_with(|| if request.skip > 0 { kept_feed(app, source, request) } else { Vec::new() });
            one_card_per_show(page, &set, before);
        } else {
            page.items.retain(|title| !(title.key.id.is_imdb() && set.contains_imdb(&title.key.id.id)));
        }
        true
    })
}

/// Lists a show once, by the season that comes first in the feed: the others are
/// a switch on its page. The order chose that season (the one trending, the one
/// airing), so it is kept rather than traded for the first.
fn one_card_per_show(page: &mut CatalogPage, set: &AnimeSet, before: &[String]) {
    // Which of its seasons stands for a show, by the show's first entry.
    let mut shown: std::collections::HashMap<u64, String> = std::collections::HashMap::new();
    for id in before {
        if let Some(first) = set.show_of(id).first() {
            shown.entry(first.anilist).or_insert_with(|| id.clone());
        }
    }
    page.items.retain(|title| {
        let id = title.key.id.as_str();
        let Some(first) = set.show_of(id).first() else { return true };
        // One an earlier page already lists stays: it is that card again.
        before.iter().any(|kept| kept == id) || shown.entry(first.anilist).or_insert_with(|| id.to_owned()) == id
    });
}

/// The seasons of the show the anime `id` is one of, itself included, and its own
/// AniList id; both empty for one that stands alone, or while no list is kept.
/// `None` when the kept list is from a build that did not read the shows. Asks
/// nothing of the network: the Anime tab is what downloads the list.
pub(crate) fn show_of(app: &AppPaths, id: &str) -> Option<(Option<u64>, Vec<ShowPart>)> {
    let dir = anime_dir(app);
    // Not waited for: a download holds the memory, and the file is beside it.
    let known = ANIME.try_lock().ok().and_then(|memo| memo.as_ref().filter(|(at, ..)| *at == dir).and_then(|(_, set, _)| set.clone()));
    let set = known.or_else(|| match list::load(&dir) {
        Ok(kept) => kept.map(|(set, _)| Arc::new(set)),
        Err(error) => {
            log::warn!("anime id cache: {error:#}");
            None
        }
    });
    let Some(set) = set else { return Some(Default::default()) };
    set.knows_shows().then(|| (set.own_anilist(id), set.show_of(id).to_vec()))
}

/// The feed kind the Anime tab reads.
const ANIME_KIND: &str = "anime";

/// Keys every anime the list maps by its AniList id (`kitsu:12` → `anilist:21`),
/// whichever catalogue listed it. Progress, the shelf and the Continue rail are
/// keyed by a title's id, so the same show opened from the Kitsu catalogue and
/// from AniList's must be one id, or it is two records. AniList's id is the one
/// kept because AniList's catalogue, the Simkl anime calendar and the import
/// already key by it, and the Anime Kitsu metadata answers it with the same
/// `kitsu:ID:EP` episodes the streams are asked by. A title the list does not
/// map keeps its own id.
fn one_key_per_anime(page: &mut CatalogPage, set: &AnimeSet) {
    for title in &mut page.items {
        if let Some(anilist) = set.anilist_of(&title.key.id.id) {
            title.key.id.id = format!("anilist:{anilist}");
        }
    }
}

/// Whether one of the enabled catalogue sources browses anime: anime leaves
/// Movies and Series only once the Anime tab can show it (docs/WATCH-ANIME.md,
/// A5). A source counts by what it declares, never by its id.
fn anime_tab_has_a_source(enabled: &[String]) -> bool {
    enabled.iter().any(|id| ANIME_SOURCES.contains(&id.as_str()))
}

/// The catalogue sources whose catalogs are of kind `anime`. Asking each for
/// its catalogs costs a request, which a page must not; the registry test below
/// keeps this list honest.
const ANIME_SOURCES: &[&str] = &["kitsu", "anilist"];

/// How many more pages a page the filter emptied may cost: an empty page is the
/// end of a feed, so the next is asked for, a few times at most. Past that the
/// empty page goes back saying `more`, and the feed's own paging carries on.
const REFILLS: usize = 3;

/// [`page_with`] with the anime set supplied by `anime` (not asked at all when
/// the page is not filtered).
fn page_sifted(
    http: &dyn Transport,
    app: &AppPaths,
    source: &str,
    request: &CatalogRequest,
    sift: &mut dyn FnMut(&mut CatalogPage) -> bool,
) -> Result<CatalogPage> {
    let mut page = source_page(http, app, source, request)?;
    let start = request.skip;
    let mut request = request.clone();
    for refill in 0..=REFILLS {
        if !sift(&mut page) {
            break;
        }
        // `consumed` keeps counting what was dropped: the feed pages by it.
        if !page.items.is_empty() || !page.more || page.consumed == 0 || refill == REFILLS {
            break;
        }
        // `page.consumed` is the running total since the caller's skip, so the
        // next read starts that far past the caller's own, not past the last read.
        request.skip = start + page.consumed;
        let next = source_page(http, app, source, &request)?;
        page = CatalogPage { items: next.items, more: next.more, consumed: page.consumed + next.consumed };
    }
    Ok(page)
}

/// One page as the source made it, its items marked with their feed.
fn source_page(http: &dyn Transport, app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<CatalogPage> {
    let credentials = StoreCredentials::new(app);
    let ids = heronite_watch_state::catalog_cache::CatalogIds::at(app);
    let ctx = CatalogCtx { http, credentials: &credentials, cache: Some(&ids) };
    let mut page = source_of(source)?.catalog(&ctx, request)?;
    let key = feed_key(source, request);
    for title in &mut page.items {
        title.rails = vec![heronite_watch_core::title::RailMark::feed(source, &key)];
    }
    Ok(page)
}

/// How long the anime list is trusted, on disk and in memory.
const ANIME_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a failed read of it is not repeated: with the list down, every page
/// would otherwise pay for a request that fails.
const ANIME_RETRY: Duration = Duration::from_secs(10 * 60);

/// What the process last learned about the list, and where it was kept.
/// Shared, not cloned: the set holds thousands of ids and every page asks.
type Memo = Option<(PathBuf, Option<Arc<AnimeSet>>, Instant)>;
static ANIME: Mutex<Memo> = Mutex::new(None);

/// Where the list is kept: next to the catalogue's other cache, regenerable.
fn anime_dir(app: &AppPaths) -> PathBuf {
    app.cache.join(heronite_watch_state::catalog_cache::ROOT).join("anime")
}

/// The anime set, read at most once a day per process. `None` (and a warning)
/// when no list can be had: the catalogue is shown whole rather than failing
/// because a mapping file is down.
pub(crate) fn anime_set(http: &dyn Transport, app: &AppPaths) -> Option<Arc<AnimeSet>> {
    anime_set_in(&ANIME, http, &anime_dir(app))
}

/// The list as it is kept here, whatever its age: no request, so any lookup of a
/// record may ask. `None` until something downloaded it.
pub(crate) fn kept_anime_set(app: &AppPaths) -> Option<Arc<AnimeSet>> {
    static KEPT: Mutex<Option<(PathBuf, std::time::SystemTime, Arc<AnimeSet>)>> = Mutex::new(None);
    let dir = anime_dir(app);
    let at = std::fs::metadata(dir.join(list::FILE)).and_then(|meta| meta.modified()).ok()?;
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, _, set)) = kept.as_ref().filter(|(path, stamp, _)| *path == dir && *stamp == at) {
        return Some(set.clone());
    }
    let set = Arc::new(list::load(&dir).ok().flatten()?.0);
    *kept = Some((dir, at, set.clone()));
    Some(set)
}

fn anime_set_in(memo: &Mutex<Memo>, http: &dyn Transport, dir: &Path) -> Option<Arc<AnimeSet>> {
    let mut memo = memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((at, set, since)) = memo.as_ref() {
        let fresh = if set.is_some() { ANIME_MAX_AGE } else { ANIME_RETRY };
        if at == dir && since.elapsed() < fresh {
            return set.clone();
        }
    }
    let set = match list::refresh(http, dir, ANIME_MAX_AGE) {
        Ok(set) => Some(Arc::new(set)),
        Err(error) => {
            log::warn!("anime list unavailable, Movies and Series keep every title: {error:#}");
            None
        }
    };
    *memo = Some((dir.to_owned(), set.clone(), Instant::now()));
    set
}

/// Where a kept title says it came from when the card names no source: Simkl's
/// two lists on a film's page. An AniList card carries `anilist` of its own.
pub const RELATED_SOURCE: &str = "simkl";
/// The key a title opened from those lists wears: not a catalogue's, not the
/// page's scratch feed — a title the person chose, which nothing replaces.
pub const OPENED_CATALOG: &str = "opened";
/// The key those titles wear. It is deliberately **not** a catalogue's
/// (`{kind}:…`): a catalogue page's replacement removes the feeds of its own
/// kind, and these are not one of them.
pub const RELATED_CATALOG: &str = "related";

/// The mark's prefix: one feed per page, so a page's rails replace the last
/// page's rather than piling up (`related:{imdb}`).
pub fn related_prefix() -> String {
    format!("{RELATED_CATALOG}:")
}

/// Keeps a page's rail titles in the Watch library, so each has a key the
/// console's own tiles can draw and open — and **replaces** the set the previous
/// page kept, so the library holds one page's recommendations at a time.
///
/// The mark is not decoration: the library's refresh keeps a title because *a
/// rail* named it (`heronite_watch_state::collection::refresh` drops a title no
/// mark names, since "no mark" means "what the sources answered just now"), and a
/// catalogue page's replacement removes the feed keys of its own kind. A title
/// kept here therefore wears `related:{page}` under the source that gave it
/// (`simkl` for the film lists, `anilist` for an anime's rails) — which is also
/// what its card says it came from — and survives both, while the next page's
/// keep takes it away.
pub fn keep_related(app: &AppPaths, page: &str, related: Vec<heronite_watch_core::metadata::Related>) -> Result<usize> {
    use heronite_watch_core::title::RailMark;

    let catalog = format!("{RELATED_CATALOG}:{page}");
    let mut marked: Vec<_> =
        related.iter().map(|card| crate::metadata::related_title(card).listed(RailMark::feed(card_source(card), &catalog))).collect();
    crate::library::fold_records(&mut marked, &crate::progress::LocalProgress::read(app));
    let root = app.cache.join(collection::ROOT);
    // The page being looked at is never taken away, even when it is itself one of
    // the last page's recommendations: that is the title on screen.
    let added = collection::replace_scoped(&root, &related_prefix(), Some(page), &marked)?;
    // Where they went, and what the write cost: the one line a bug report about
    // "the rails are empty" needs.
    log::info!("watch rails: {added} of {} titles kept for {page} under {catalog} (projection {})", marked.len(), root.display());
    Ok(added)
}

/// What a rail card's tile says it came from: the metadata source that gave it
/// (`simkl`, `anilist`), or Simkl for an answer from before the field existed.
fn card_source(card: &heronite_watch_core::metadata::Related) -> &str {
    card.source.as_deref().map(str::trim).filter(|source| !source.is_empty()).unwrap_or(RELATED_SOURCE)
}

/// The ids the projection holds, **whatever the screens show**: a title the person
/// hid is still kept, so a page's rails must not count it as missing — they would
/// ask for it again on every render and never be satisfied.
pub fn kept_ids(app: &AppPaths) -> std::collections::HashSet<String> {
    heronite_watch_state::collection::titles(&app.cache.join(heronite_watch_state::collection::ROOT))
        .into_iter()
        .map(|title| title.key.id.as_str().to_owned())
        .collect()
}

/// A title the person opened from a page's rails: it stops being scratch. Its
/// mark becomes `{source}/opened`, which no replacement owns — not the page's
/// feed (the next page takes that away) and not a catalogue's (a tab's
/// replacement removes its own kind). Opening a recommendation is how it joins
/// the library, so nothing the person actually opened disappears under them.
pub fn adopt_related(app: &AppPaths, card: &heronite_watch_core::metadata::Related) -> Result<bool> {
    use heronite_watch_core::title::RailMark;

    let title = crate::metadata::related_title(card);
    let root = app.cache.join(collection::ROOT);
    let adopted = collection::adopt(&root, &title, RailMark::feed(card_source(card), OPENED_CATALOG))?;
    log::info!(
        "watch rails: {} ({}) adopted as an opened title ({})",
        title.name,
        title.key.id.as_str(),
        if adopted { "written" } else { "already" }
    );
    Ok(adopted)
}

/// [`more_with`] with the transport a catalog needs: a page may be a whole CDN
/// file, which the app's default transport would cut short. The screens use
/// this; only a test injects its own.
pub fn more(app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<(CatalogPage, usize)> {
    more_with(&catalog_transport(), app, source, request)
}

/// Fetches the next page of `request` and merges it into the Watch library.
/// Returns the page (its ids are what a search shows) and how many items were
/// new; an empty page means the catalog has no more.
pub fn more_with(http: &dyn Transport, app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<(CatalogPage, usize)> {
    let mut page = page_with(http, app, source, request)?;
    // What was watched is known before the page is drawn, not at the next change.
    crate::library::fold_records(&mut page.items, &crate::progress::LocalProgress::read(app));
    let root = app.cache.join(collection::ROOT);
    let added = collection::append(&root, &page.items)?;
    Ok((page, added))
}

/// [`replace_with`] with the transport a catalog needs (see [`more`]).
pub fn replace(app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<(CatalogPage, usize)> {
    replace_with(&catalog_transport(), app, source, request)
}

/// The first page of a feed, replacing whatever the previous catalog, order or
/// filter had put in the library for that kind. Returns the page and how many
/// items are new.
pub fn replace_with(http: &dyn Transport, app: &AppPaths, source: &str, request: &CatalogRequest) -> Result<(CatalogPage, usize)> {
    let mut page = page_with(http, app, source, request)?;
    // What was watched is known before the page is drawn, not at the next change.
    crate::library::fold_records(&mut page.items, &crate::progress::LocalProgress::read(app));
    let root = app.cache.join(collection::ROOT);
    let added = collection::replace(&root, &request.kind, &page.items)?;
    Ok((page, added))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use heronite_data::{DataPaths, Library};
    use serde_json::Value;
    use url::Url;

    /// Answers every catalog request with `metas`.
    struct Fake {
        seen: Mutex<Vec<String>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            // A different catalog answers with a different title, so a replaced
            // feed is visible in the projection.
            let body: &[u8] = if url.path().contains("imdbRating") {
                br#"{"metas":[{"id":"tt9999999","type":"movie","name":"Best Rated"}]}"#
            } else {
                br#"{"metas":[{"id":"tt0133093","type":"movie","name":"The Matrix"},{"id":"tt0234215","type":"movie","name":"Reloaded"}]}"#
            };
            Ok(body.to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(b"{}".to_vec())
        }
    }

    impl Fake {
        /// What the catalogue was asked, without the anime list's download.
        fn catalog_requests(&self) -> Vec<String> {
            self.seen.lock().unwrap().iter().filter(|url| !url.contains("anime-list")).cloned().collect()
        }
    }

    /// Answers with no items: the catalog's end.
    struct Empty;

    impl Transport for Empty {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            Ok(br#"{"metas":[]}"#.to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(b"{}".to_vec())
        }
    }

    fn app(root: &std::path::Path) -> AppPaths {
        AppPaths { config: root.join("config"), cache: root.join("cache") }
    }

    /// The paths of a person whose Anime tab has a source: what makes Movies
    /// and Series leave anime out.
    fn anime_on(root: &std::path::Path) -> AppPaths {
        let app = app(root);
        let settings = heronite_watch_state::settings::Settings { catalog_sources: vec!["kitsu".into()], ..Default::default() };
        heronite_watch_state::settings::write(&app, &settings).unwrap();
        app
    }

    #[test]
    fn a_page_asks_the_path_extras_and_marks_its_items() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let request = CatalogRequest {
            kind: "movie".into(),
            catalog: "top".into(),
            skip: 100,
            search: None,
            sort: CatalogSort::Popular,
            filters: vec![("genre".into(), "Sci-Fi".into())],
        };
        let page = page_with(&fake, &app(dir.path()), "cinemeta", &request).unwrap();
        assert_eq!(page.items.len(), 2);
        assert!(page.more, "a full page says another may follow");
        let stremio = heronite_watch_core::title::ProviderId::declared("stremio");
        assert!(
            page.items.iter().all(|title| !title.rails.is_empty()) && page.items.iter().all(|title| title.played_by(&stremio)),
            "a page's items carry their feed and name who plays them"
        );
        let seen = fake.catalog_requests();
        assert_eq!(seen, ["https://v3-cinemeta.strem.io/catalog/movie/top/skip=100&genre=Sci-Fi.json"]);
    }

    #[test]
    fn the_order_and_the_filters_reach_the_provider_as_path_extras() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let mut request = CatalogRequest::first("movie");
        request.sort = CatalogSort::Rating;
        request.filters = vec![("genre".into(), "Sci-Fi".into())];
        page_with(&fake, &app(dir.path()), "cinemeta", &request).unwrap();
        let seen = fake.catalog_requests();
        assert_eq!(seen, ["https://v3-cinemeta.strem.io/catalog/movie/imdbRating/genre=Sci-Fi.json"], "the order picks the catalog");
    }

    /// A catalogue whose first page is all anime and whose second is not, and
    /// the anime list naming the first page's two films.
    struct Mixed {
        asked: Mutex<Vec<String>>,
        list_down: bool,
    }

    impl Transport for Mixed {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.asked.lock().unwrap().push(url.as_str().to_owned());
            if url.as_str().contains("anime-list") {
                if self.list_down {
                    return Err(anyhow!("offline"));
                }
                return Ok(br#"{"1":{"imdb_id":"tt0000001,tt0000002","mal_id":1},"2":{"mal_id":2}}"#.to_vec());
            }
            let body: &[u8] = if url.path().contains("skip=2") {
                br#"{"metas":[{"id":"tt0133093","type":"movie","name":"The Matrix"}]}"#
            } else {
                br#"{"metas":[{"id":"tt0000001","type":"movie","name":"Anime A"},{"id":"tt0000002","type":"movie","name":"Anime B"}]}"#
            };
            Ok(body.to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(b"{}".to_vec())
        }
    }

    fn mixed(list_down: bool) -> Mixed {
        Mixed { asked: Mutex::new(Vec::new()), list_down }
    }

    fn ids(page: &CatalogPage) -> Vec<&str> {
        page.items.iter().map(|title| title.key.id.id.as_str()).collect()
    }

    #[test]
    fn an_anime_is_keyed_by_its_anilist_id_whichever_catalogue_listed_it() {
        use heronite_watch_core::title::{ProviderId, Title, TitleKey};
        let set = AnimeSet::parse(br#"[{"anilist_id":21,"kitsu_id":12,"mal_id":21}]"#).unwrap();
        let stremio = ProviderId::declared("stremio");
        let title = |id: &str| Title::new(TitleKey::of_source("series", id, &stremio), id);
        let mut page = CatalogPage {
            items: vec![title("kitsu:12"), title("mal:21"), title("anilist:21"), title("kitsu:999")],
            more: false,
            consumed: 4,
        };
        one_key_per_anime(&mut page, &set);
        assert_eq!(ids(&page), ["anilist:21", "anilist:21", "anilist:21", "kitsu:999"], "one show, one id; an unmapped one keeps its own");
        assert_eq!(page.items[0].key.kind, TitleKey::of_source("series", "x", &stremio).kind, "the kind is untouched");
    }

    #[test]
    fn movies_and_series_drop_the_titles_the_anime_list_names() {
        let dir = tempfile::tempdir().unwrap();
        let http = mixed(false);
        let mut request = CatalogRequest::first("movie");
        request.skip = 2;
        let page = page_with(&http, &anime_on(dir.path()), "cinemeta", &request).unwrap();
        assert_eq!(ids(&page), ["tt0133093"], "this page had no anime and keeps its film");

        let page = page_with(&http, &anime_on(dir.path()), "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert_eq!(ids(&page), ["tt0133093"], "a page the filter emptied is refilled from the next");
        assert_eq!(page.consumed, 3, "the dropped titles still count: the feed pages by what the source moved through");
    }

    #[test]
    fn the_switch_off_keeps_every_title_and_asks_no_list() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        heronite_watch_state::settings::write(&app, &heronite_watch_state::settings::Settings { hide_anime: false, ..Default::default() })
            .unwrap();
        let http = mixed(false);
        let page = page_with(&http, &app, "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert_eq!(ids(&page), ["tt0000001", "tt0000002"]);
        assert!(http.asked.lock().unwrap().iter().all(|url| !url.contains("anime-list")), "no download for a page that is not filtered");
    }

    #[test]
    fn a_list_that_is_down_never_fails_the_catalogue() {
        let dir = tempfile::tempdir().unwrap();
        let page = page_with(&mixed(true), &app(dir.path()), "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert_eq!(ids(&page), ["tt0000001", "tt0000002"], "shown whole, not failed");
    }

    #[test]
    fn a_page_whose_titles_all_go_still_says_more_when_the_refills_run_out() {
        // Every page is anime: past the refills the empty page goes back.
        #[derive(Default)]
        struct Always(Mutex<Vec<String>>);
        impl Transport for Always {
            fn get(&self, url: &Url) -> Result<Vec<u8>> {
                if url.as_str().contains("/catalog/") {
                    self.0.lock().unwrap().push(url.path().to_owned());
                }
                Ok(if url.as_str().contains("anime-list") {
                    br#"{"1":{"imdb_id":"tt0000001"}}"#.to_vec()
                } else {
                    br#"{"metas":[{"id":"tt0000001","type":"movie","name":"Anime A"}]}"#.to_vec()
                })
            }
            fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
                Ok(b"{}".to_vec())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let http = Always::default();
        let page = page_with(&http, &anime_on(dir.path()), "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert!(page.items.is_empty() && page.more, "the source said more: the feed goes on");
        assert_eq!(page.consumed as usize, REFILLS + 1);
        // Each read starts where the last ended: one title a page, so 0, 1, 2, 3.
        let asked = http.0.lock().unwrap().clone();
        assert_eq!(asked.len(), REFILLS + 1);
        for (index, path) in asked.iter().enumerate().skip(1) {
            assert!(path.contains(&format!("skip={index}")), "read {index} asked {path}");
        }
    }

    #[test]
    fn the_list_is_read_once_per_process_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let memo = Mutex::new(None);
        let http = mixed(false);
        assert!(anime_set_in(&memo, &http, dir.path()).unwrap().contains_imdb("tt0000001"));
        anime_set_in(&memo, &http, dir.path()).unwrap();
        assert_eq!(http.asked.lock().unwrap().len(), 1, "the second is the memory's");

        let down = mixed(true);
        let other = tempfile::tempdir().unwrap();
        assert!(anime_set_in(&memo, &down, other.path()).is_none());
        anime_set_in(&memo, &down, other.path());
        assert_eq!(down.asked.lock().unwrap().len(), 1, "a failure is not retried on every page");
    }

    #[test]
    fn anime_stays_in_movies_and_series_until_the_anime_tab_has_a_source() {
        let dir = tempfile::tempdir().unwrap();
        let http = mixed(false);
        let page = page_with(&http, &app(dir.path()), "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert_eq!(ids(&page), ["tt0000001", "tt0000002"], "nowhere else to find them yet");
        assert!(http.asked.lock().unwrap().iter().all(|url| !url.contains("anime-list")), "no list asked for");
        assert!(anime_tab_has_a_source(&["tmdb".into(), "anilist".into()]));
        assert!(!anime_tab_has_a_source(&["tmdb".into(), "cinemeta".into()]));
    }

    #[test]
    fn the_anime_sources_are_the_ones_that_declare_anime() {
        for id in ANIME_SOURCES {
            if let Some(source) = heronite_watch_catalogs::find(id) {
                assert_eq!(source.descriptor().id, *id);
            }
        }
        assert!(heronite_watch_catalogs::find("kitsu").is_some(), "the Kitsu source is registered");
    }

    #[test]
    fn an_empty_page_says_there_is_no_more() {
        let dir = tempfile::tempdir().unwrap();
        let page = page_with(&Empty, &app(dir.path()), "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert!(page.items.is_empty() && !page.more, "an empty page ends the feed");
    }

    #[test]
    fn the_facade_lists_the_sources_and_only_the_ones_the_settings_name() {
        let ids: Vec<&str> = sources().iter().map(|source| source.descriptor().id).collect();
        assert_eq!(
            ids,
            ["cinemeta", "tmdb", "simkl", "kitsu", "anilist"],
            "the catalogue Watch ships with, then TMDB, Simkl and the anime ones"
        );

        let on = enabled(&["tmdb".to_owned(), "gone".to_owned(), "cinemeta".to_owned()]);
        assert_eq!(on.iter().map(|source| source.descriptor().id).collect::<Vec<_>>(), ["tmdb", "cinemeta"]);
        assert!(enabled(&[]).is_empty(), "nothing on means nothing to browse by");
    }

    #[test]
    fn keeping_a_pages_rails_again_leaves_the_same_titles() {
        use heronite_watch_core::metadata::Related;

        let related = |id: &str| Related { id: id.into(), kind: "movie".into(), name: id.into(), ..Related::default() };
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let titles = |app: &AppPaths| heronite_watch_state::collection::titles(&app.cache.join(collection::ROOT));
        let rails = || vec![related("tt400"), related("tt401")];

        assert_eq!(keep_related(&app, "tt4", rails()).unwrap(), 2);
        // The app keeps the **whole** set every time, because a keep replaces the
        // page's scoped feed: handing it only the titles it thought missing deleted
        // the rest, and the next reload asked for them again — a loop, not a
        // refresh. This is that rule, held (the count is what was written, not
        // what was missing: the feed is replaced, then written again).
        keep_related(&app, "tt4", rails()).unwrap();
        let ids: Vec<String> = titles(&app).iter().map(|title| title.key.id.as_str().to_owned()).collect();
        assert_eq!(ids, ["tt400", "tt401"], "the page's rails survive being kept again");
    }

    #[test]
    fn a_pages_rails_are_kept_under_the_page_and_replace_the_last_pages() {
        use heronite_watch_core::metadata::Related;

        let related = |id: &str| Related { id: id.into(), kind: "movie".into(), name: id.into(), ..Related::default() };
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let root = app.cache.join(collection::ROOT);
        let titles = |app: &AppPaths| heronite_watch_state::collection::titles(&app.cache.join(collection::ROOT));

        let kept = keep_related(&app, "tt1", vec![related("tt200"), related("tt201")]).unwrap();
        assert_eq!(kept, 2);
        let marks: Vec<String> = titles(&app)
            .iter()
            .map(|title| title.rails.first().map(heronite_watch_core::title::RailMark::as_wire).unwrap_or_default())
            .collect();
        assert_eq!(marks, ["related:tt1", "related:tt1"], "one feed per page, under the rail's source");

        // Another page's keep takes them away: the library holds one page at a time.
        keep_related(&app, "tt2", vec![related("tt300")]).unwrap();
        let ids: Vec<String> = titles(&app).iter().map(|title| title.key.id.as_str().to_owned()).collect();
        assert_eq!(ids, ["tt300"], "the previous page's rails are replaced, not piled up");
        assert!(root.exists(), "the projection is what was written");

        // The page's tiles draw by library key, so the kept titles must come back
        // as games from the same load the screens do — this is the line that was
        // missing when the rails could only ever say "Loading titles…".
        let loaded = heronite_data::Library::load_with(&heronite_data::DataPaths::at(root.clone()), false).expect("the projection loads");
        let kept = loaded
            .games
            .iter()
            .filter_map(|game| game.game.extra.as_ref()?.get("watchId")?.as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        assert_eq!(kept, ["tt300"], "the kept title is a game the page can draw and open: {kept:?}");
    }

    #[test]
    fn an_anime_rails_card_keeps_its_anilist_id_and_source() {
        use heronite_watch_core::metadata::Related;

        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let root = app.cache.join(collection::ROOT);
        let card = Related {
            id: "anilist:21".into(),
            kind: "series".into(),
            name: "ONE PIECE".into(),
            source: Some("anilist".into()),
            ..Related::default()
        };
        assert_eq!(keep_related(&app, "anilist:16498", vec![card.clone()]).unwrap(), 1);
        let titles = heronite_watch_state::collection::titles(&root);
        assert_eq!(titles[0].key.id.as_str(), "anilist:21");
        assert_eq!(
            titles[0].rails.as_slice(),
            [heronite_watch_core::title::RailMark::feed("anilist", "related:anilist:16498")],
            "the card's origin reads AniList, not Simkl"
        );
        // The card opens by its own id, which is the id the anime tab keys by.
        assert!(adopt_related(&app, &card).unwrap());
        let adopted = heronite_watch_state::collection::titles(&root);
        assert_eq!(adopted[0].rails.as_slice(), [heronite_watch_core::title::RailMark::feed("anilist", "opened")]);
    }

    #[test]
    fn an_unknown_source_is_a_fault_that_names_it() {
        let dir = tempfile::tempdir().unwrap();
        let error =
            page_with(&Fake { seen: Mutex::new(Vec::new()) }, &app(dir.path()), "nope", &CatalogRequest::first("movie")).unwrap_err();
        assert!(format!("{error:#}").contains("Unknown catalog source: nope"), "{error:#}");
    }

    #[test]
    fn a_feed_key_names_the_catalog_the_order_and_the_filters() {
        let base = CatalogRequest::first("movie");
        let mut by_rating = base.clone();
        by_rating.sort = CatalogSort::Rating;
        let mut filtered = base.clone();
        filtered.filters = vec![("genre".into(), "Sci-Fi".into())];
        let mut later = base.clone();
        later.skip = 150;

        assert_eq!(feed_key("cinemeta", &base), feed_key("cinemeta", &base), "the same request is the same feed");
        assert_ne!(feed_key("cinemeta", &base), feed_key("cinemeta", &by_rating));
        assert_ne!(feed_key("cinemeta", &base), feed_key("cinemeta", &filtered));
        assert_ne!(feed_key("cinemeta", &base), feed_key("tmdb", &base), "another source is another feed");
        assert_eq!(feed_key("cinemeta", &base), feed_key("cinemeta", &later), "the page is not part of the feed");
    }

    #[test]
    fn the_first_page_of_another_order_replaces_the_previous_feed() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let root = app.cache.join(collection::ROOT);

        let (page, _) = more_with(&fake, &app, "cinemeta", &CatalogRequest::first("movie")).unwrap();
        assert_eq!(page.items.len(), 2);
        // A rails item (no feed) has to survive the replacement.
        let provider = heronite_watch_core::title::ProviderId::declared("stremio");
        let rail_film = heronite_watch_core::title::Title::new(
            heronite_watch_core::title::TitleKey::of_source("movie", "tt0000001", &provider),
            "Rail Film",
        )
        .plays(provider);
        collection::append(&root, &[rail_film]).unwrap();

        let mut rated = CatalogRequest::first("movie");
        rated.sort = CatalogSort::Rating;
        let (page, added) = replace_with(&fake, &app, "cinemeta", &rated).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(added, 1);

        let library = Library::load_with(&DataPaths::at(root), true).unwrap();
        let titles: Vec<&str> = library.games.iter().map(|game| game.title.as_str()).collect();
        assert!(titles.contains(&"Rail Film"), "the rails stay: {titles:?}");
        assert!(titles.contains(&"Best Rated"), "the new feed's page is there: {titles:?}");
        assert!(!titles.contains(&"The Matrix"), "the previous feed's page is gone: {titles:?}");
    }

    #[test]
    fn a_page_is_merged_into_the_library_and_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let request = CatalogRequest::first("movie");
        let (page, added) = more_with(&fake, &app, "cinemeta", &request).unwrap();
        assert_eq!(page.items.len(), 2, "the page is what the tab shows");
        assert_eq!(added, 2, "and it is merged into the library");
        let library = Library::load_with(&DataPaths::at(app.cache.join(collection::ROOT)), true).unwrap();
        assert_eq!(library.games.len(), 2);
        assert!(library.games.iter().any(|game| game.title == "The Matrix"));

        // The same page again adds nothing.
        let (page, added) = more_with(&fake, &app, "cinemeta", &request).unwrap();
        assert_eq!(page.items.len(), 2);
        assert_eq!(added, 0);
    }

    #[test]
    fn a_source_out_of_reach_keeps_the_catalogs_it_declared() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let ids = ["cinemeta".to_owned(), "tmdb".to_owned()];
        let one = |id: &str| CatalogDescriptor {
            id: format!("{id}-top"),
            name: "Top".into(),
            kind: "movie".into(),
            sorts: Vec::new(),
            filters: Vec::new(),
            search: true,
            paging: true,
        };
        assert!(declared_kept(&app, &ids).is_empty(), "nothing was ever asked");
        let first = declared_by(&app, &ids, &|id| Ok(vec![one(id)]));
        assert!(!first.missed && first.catalogs.len() == 2);
        let offline = declared_by(&app, &ids, &|_| anyhow::bail!("no network"));
        assert!(offline.missed, "asked again later");
        assert_eq!(offline.catalogs, first.catalogs, "and the tabs still open");
        assert_eq!(declared_kept(&app, &ids[1..]), [("tmdb".to_owned(), one("tmdb"))], "a source that is off is not listed");
    }

    #[test]
    fn a_feed_is_found_again_in_the_library_and_a_search_is_not_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let feed = CatalogRequest { catalog: "top".into(), ..CatalogRequest::first("movie") };
        let search = CatalogRequest { search: Some("matrix".into()), ..feed.clone() };
        let page = |id: &str, request: &CatalogRequest| {
            let related =
                heronite_watch_core::metadata::Related { id: id.into(), kind: "movie".into(), name: id.into(), ..Default::default() };
            crate::metadata::related_title(&related)
                .listed(heronite_watch_core::title::RailMark::feed("cinemeta", &feed_key("cinemeta", request)))
        };
        collection::append(&app.cache.join(collection::ROOT), &[page("tt1", &feed), page("tt2", &search)]).unwrap();
        assert_eq!(kept_feed(&app, "cinemeta", &feed), ["tt1"]);
        assert!(kept_feed(&app, "tmdb", &feed).is_empty(), "another source's feed is another feed");
    }

    #[test]
    fn a_show_is_listed_once_by_the_season_the_feed_puts_first() {
        use heronite_watch_core::title::{ProviderId, Title, TitleKey};
        let set = AnimeSet::parse(
            br#"[{"type":"TV","anilist_id":1,"tvdb_id":7,"season":{"tvdb":1}},{"type":"TV","anilist_id":2,"tvdb_id":7,"season":{"tvdb":2}}]"#,
        )
        .unwrap();
        let listed = |ids: &[&str], before: &[&str]| {
            let stremio = ProviderId::declared("stremio");
            let items = ids.iter().map(|id| Title::new(TitleKey::of_source("series", id, &stremio), id)).collect();
            let mut page = CatalogPage { items, more: true, consumed: 3 };
            let before: Vec<String> = before.iter().map(|id| (*id).to_owned()).collect();
            one_card_per_show(&mut page, &set, &before);
            page.items.iter().map(|title| title.key.id.as_str().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(listed(&["anilist:2", "anilist:9", "anilist:1"], &[]), ["anilist:2", "anilist:9"]);
        assert_eq!(listed(&["anilist:1", "anilist:9"], &["anilist:2"]), ["anilist:9"], "an earlier page has the show");
        assert_eq!(listed(&["anilist:2"], &["anilist:2"]), ["anilist:2"], "the same card again is not another season");
    }
}
