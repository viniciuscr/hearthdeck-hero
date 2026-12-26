//! The Watch space's library: the **titles** the sources answered with, and the
//! Collection entry point that projects them into the synthetic `Library` the
//! existing screens read.
//!
//! `Titles` is the model (`docs/WATCH-TITLES.md` §3): one entry per title,
//! identified by kind and id, with the providers that play it and the rails that
//! brought it. `from_parts` is pure — the rails, the shelf and the placeholders
//! in, titles out — so the screen's contents can be tested without a network,
//! and `from_projection` reads a written library back (§5.1).
//!
//! Providers and catalogue sources emit titles; the shelf stores its own
//! snapshot, which `Title::of_shelf` adapts (§3.1). The projection in
//! `heronite-watch-state::collection` takes the titles and writes the records.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::Result;
use heronite_data::paths::AppPaths;
use heronite_data::{CollectionGame, DataPaths, Library};
use heronite_watch_core::catalog::{CatalogCtx, CatalogRequest, WatchCatalogSource};
use heronite_watch_core::collections::CollectionDescriptor;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::metadata::TitleRef;
use heronite_watch_core::provider::{Ctx, Rail, RailDescriptor};
use heronite_watch_core::title::{Art, ProviderId, RailMark, Title, TitleKey, Watched, IMPORTED_ADDON};
use heronite_watch_core::types::{MovieItem, MovieProgress};
use heronite_watch_state::catalog_cache::CatalogIds;
use heronite_watch_state::collection::{self, Fetched, Missed};
use heronite_watch_state::details as details_cache;
use heronite_watch_state::placeholders::Placeholder;
use heronite_watch_state::store::StoreCredentials;

use crate::personal::ShelfTitle;
use crate::registry;

/// Where the proxy keeps its synthetic library.
pub use collection::ROOT;

/// The titles a library holds, in the order the rails gave them.
///
/// Insertion-ordered on purpose: the rails' order is the grid's order, so a map
/// keyed by id would reorder the screen. The index only says where a title is.
#[derive(Debug, Default)]
pub struct Titles {
    items: Vec<Title>,
    index: HashMap<TitleKey, usize>,
}

/// What a library is built from.
pub struct Parts<'a> {
    /// The provider rails and the catalogue pages, in display order.
    pub rails: Vec<Rail>,
    /// The collection rails the person turned on: their mark, and the titles no
    /// other rail carried.
    pub collections: Vec<(String, Vec<Title>)>,
    /// The person's own shelf: what they kept, whatever the rails said.
    pub shelf: &'a [ShelfTitle],
    /// Titles an import brought that no rail lists.
    pub placeholders: &'a [Placeholder],
}

impl Titles {
    /// Builds the library from what the sources answered.
    ///
    /// The order is the one the screens draw: the provider rails, then the
    /// catalogue pages, then the shelf, then the placeholders, then whatever
    /// only a collection rail brought. Two observations of one title merge into
    /// one entry.
    pub fn from_parts(parts: Parts<'_>) -> Self {
        Self::from_parts_resolved(parts, None)
    }

    /// [`from_parts`](Self::from_parts), with the media provider that would
    /// resolve a stream for a kept title whose snapshot names none.
    ///
    /// The shelf stores the provider as *provenance*, and a list entry a tracker
    /// brought arrives bare (`import::list_item`); without this stamp such a
    /// title projects as an `imported` placeholder — grey and unplayable —
    /// although the stream provider has it. It is the same stamp a catalogue
    /// puts on every item it lists (`metadata::related_title`).
    ///
    /// A placeholder is stamped by the same rule. An import knows that no catalogue
    /// here **listed** the title, which says nothing about its streams: nobody has
    /// asked for them. Whether one exists is the stream probe's to say
    /// (`extra.watchStreams`), and only that greys a card.
    pub fn from_parts_resolved(parts: Parts<'_>, resolver: Option<&ProviderId>) -> Self {
        let mut titles = Self::default();
        for rail in parts.rails {
            for title in rail.items {
                titles.insert(title);
            }
        }
        for item in parts.shelf {
            titles.insert(shelf_title(item, resolver));
        }
        for placeholder in parts.placeholders {
            titles.insert(resolved(Title::of_item(&placeholder_item(placeholder)), resolver));
        }
        for (id, items) in parts.collections {
            let rail = RailMark::collection(&id);
            for title in items {
                titles.mark(&rail, title);
            }
        }
        titles
    }

    /// The library a projection root holds now — the read-back half of the
    /// round trip: one record gives one provider and one rail, and what no
    /// record carries is gone.
    pub fn from_projection(paths: &DataPaths) -> Result<Self> {
        let library = Library::load_with(paths, true)?;
        let mut titles = Self::default();
        for game in &library.games {
            titles.insert(title_of_game(game));
        }
        Ok(titles)
    }

    /// Fills each title's pictures, and the facts it lacks (year, length, genres),
    /// from the metadata sources' cached answer.
    ///
    /// A catalogue can list a title with no poster — TMDB has none yet for an
    /// unreleased show — and the writer then falls back to the addon host's
    /// id-derived URL, which does not exist for the ids that host does not know
    /// (a 307 to `live.metahub.space`, then a 404). The metadata sources usually
    /// know the picture, and a week of their answer is already on disk for every
    /// page that opened, so the card takes it: a poster the catalogue gave always
    /// wins, and only what is missing is filled (`Title::fill_art`).
    ///
    /// Cheap and local: one small file per title that was ever opened, none for
    /// the rest. The logo is not taken — a logo is the catalogue's decoration,
    /// and a metadata answer's own logo is an id-derived URL for the same host
    /// that has nothing for these titles.
    pub fn fold_cached_art(&mut self, app: &AppPaths) {
        let root = app.cache.join(details_cache::ROOT);
        let sources = crate::metadata::sources_key(app);
        let mut filled = 0;
        for title in &mut self.items {
            // A title no provider here can be asked for has no page that asked.
            let Some(provider) = title.providers.first() else { continue };
            let reference = TitleRef::new(provider.as_str(), title.key.id.as_str(), title.key.kind.as_str());
            let Some(cached) = details_cache::read(&root, &reference, &sources) else { continue };
            title.fill_facts(&cached.details);
            // The writer's id-derived poster is a guess, not a picture a source
            // gave: a cached answer replaces it. (A backdrop equal to it is the
            // same guess, read back through `art_background`'s fallback.)
            let guess = collection::imdb_poster(title.key.id.as_str());
            if title.art.poster == guess {
                title.art.poster = None;
            }
            if title.art.background == guess {
                title.art.background = None;
            }
            // A poster echoed from the addon host is the same guess (and 404s for
            // the ids it does not know): the card keeps asking its backdrop first.
            let poster = cached.details.poster.filter(|url| !collection::is_addon_picture(url));
            if title.fill_art(Art { poster, background: cached.details.background, logo: None }) {
                filled += 1;
            }
        }
        if filled > 0 {
            log::debug!("watch art: {filled} of {} titles took their pictures from the metadata cache ({sources})", self.items.len());
        }
    }

    /// The titles, in the order they arrived.
    pub fn titles(&self) -> &[Title] {
        &self.items
    }

    /// Folds this machine's own records into the titles.
    ///
    /// The projection carries what the provider answered; a mark made on the
    /// page, or a playback the provider has not been told about yet, lives in
    /// `movies.json` only. Without this fold a cover says "Not watched" under a
    /// page that says "Watched".
    pub fn fold_local_progress(&mut self, local: &crate::progress::LocalProgress) {
        if local.is_empty() {
            return;
        }
        for title in &mut self.items {
            if let Some(record) = local.of(title) {
                fold_watch(title, &record);
            }
        }
    }

    /// The titles, consuming the container.
    pub fn into_titles(self) -> Vec<Title> {
        self.items
    }

    pub fn get(&self, key: &TitleKey) -> Option<&Title> {
        self.index.get(key).map(|at| &self.items[*at])
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Adds a title, or folds it into the one already there.
    fn insert(&mut self, title: Title) {
        match self.index.get(&title.key) {
            Some(&at) => {
                // The index is keyed by this title's key, so the merge cannot
                // refuse it; a refusal would mean the index and the titles
                // disagree.
                if self.items[at].merge(title).is_some() {
                    log::error!("watch library: a title changed key under the index");
                }
            }
            None => {
                self.index.insert(title.key.clone(), self.items.len());
                self.items.push(title);
            }
        }
    }

    /// Marks a collection rail's title, adding it when no other rail has one.
    ///
    /// A collection rail outranks a catalogue page's own feed key — the first
    /// mark is the one the projection persists — but the feed stays behind it:
    /// the wire is the same, and the catalogue that listed the title is not
    /// lost. The first rail of the settings order names the title, so a second
    /// collection does not displace it.
    fn mark(&mut self, rail: &RailMark, title: Title) {
        match self.index.get(&title.key).copied() {
            Some(at) => {
                let held = &mut self.items[at];
                if !matches!(held.rails.first(), Some(RailMark::Collection(_))) {
                    held.rails.insert(0, rail.clone());
                }
            }
            None => {
                let mut title = title;
                title.rails.insert(0, rail.clone());
                self.index.insert(title.key.clone(), self.items.len());
                self.items.push(title);
            }
        }
    }
}

/// The title a projection record is: the read-back adapter.
///
/// `CollectionGame` is upstream's view shape, so this adapter lives here rather
/// than beside `Title`. It reads the keys the writer froze, including the
/// catalogue that listed the title (`extra.watchSource`), so a feed mark comes
/// back with its source.
pub fn title_of_game(game: &CollectionGame) -> Title {
    let extra = game.game.extra.as_ref();
    let field = |key: &str| extra.and_then(|extra| extra.get(key));
    // The same rule the writer's own decode uses: an imported record names no
    // provider, and a record from before the marker existed is imported iff its
    // runner is the owner's pseudo-provider.
    let imported = field("imported").and_then(serde_json::Value::as_bool).unwrap_or(game.runner == IMPORTED_ADDON);
    let item = MovieItem {
        id: field("watchId").and_then(serde_json::Value::as_str).unwrap_or(&game.app_name).to_owned(),
        kind: field("stremioType").and_then(serde_json::Value::as_str).unwrap_or("movie").to_owned(),
        name: game.title.clone(),
        year: game.release_date().map(str::to_owned),
        poster: game.game.art_cover.clone(),
        background: game.game.art_background.clone(),
        logo: game.game.art_logo.clone(),
        description: game.metadata.as_ref().and_then(|metadata| metadata.description.clone()),
        runtime: field(collection::RUNTIME_KEY).and_then(serde_json::Value::as_str).map(str::to_owned),
        released: field(collection::RELEASED_KEY).and_then(serde_json::Value::as_str).map(str::to_owned),
        genres: game.metadata.as_ref().map(|metadata| metadata.genres.clone()).unwrap_or_default(),
        top: field("stremioTop").and_then(serde_json::Value::as_bool).unwrap_or(false),
        catalog: field(collection::CATALOG_KEY).and_then(serde_json::Value::as_str).map(str::to_owned),
        catalogs: field(collection::CATALOGS_KEY)
            .and_then(serde_json::Value::as_array)
            .map(|marks| {
                marks
                    .iter()
                    .filter_map(|mark| {
                        Some(heronite_watch_core::types::WireMark {
                            source: mark.get("source").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned(),
                            catalog: mark.get("catalog").and_then(serde_json::Value::as_str)?.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        last_watched: game.last_played.clone(),
        minutes_played: game.playtime_minutes as f64,
        position_ms: field(collection::POSITION_KEY).and_then(serde_json::Value::as_u64).unwrap_or(0),
        duration_ms: field(collection::DURATION_KEY).and_then(serde_json::Value::as_u64).unwrap_or(0),
        finished: field(collection::FINISHED_KEY).and_then(serde_json::Value::as_bool).unwrap_or(false),
        video: field(collection::VIDEO_KEY).and_then(serde_json::Value::as_str).map(str::to_owned),
        provider: if imported { String::new() } else { game.runner.clone() },
        addon: if imported {
            IMPORTED_ADDON.to_owned()
        } else {
            field(collection::SOURCE_KEY).and_then(serde_json::Value::as_str).map(str::to_owned).unwrap_or_default()
        },
    };
    Title::of_item(&item)
}

/// Folds one local record into a title: the later observation wins, as
/// [`Title::merge`] decides between two providers' states. The minutes stay the
/// provider's (a mark made by hand says nothing about time spent); the position,
/// the length and the flag come from the record this machine wrote.
fn fold_watch(title: &mut Title, local: &MovieProgress) {
    let provider = title.watched.take();
    let here = local.last_seen();
    if provider.as_ref().and_then(|seen| seen.at).is_some_and(|at| at > here) {
        title.watched = provider;
        return;
    }
    let minutes = provider.as_ref().map_or(0.0, |seen| seen.minutes);
    title.watched = Some(Watched {
        // When it was watched, not when an import wrote it down.
        at: Some(here),
        minutes,
        position_ms: local.position_ms,
        duration_ms: local.duration_ms,
        finished: local.finished,
        video: local.video_id.clone(),
    });
}

/// A kept title as the library holds it.
///
/// A tracker's list entry names no provider (`import::list_item`): the shelf
/// stores the provider as provenance, not as a player. A title with an IMDb id
/// is playable by the build's stream provider all the same — the stamp a
/// catalogue puts on everything it lists — so keeping a title from a tracker's
/// watchlist makes it a title to play instead of a greyed placeholder. An id in
/// another provider's space needs that provider's own API, so it stays bare.
fn shelf_title(item: &ShelfTitle, resolver: Option<&ProviderId>) -> Title {
    resolved(Title::of_shelf(item), resolver)
}

/// A title no provider was named for, under the one that can be asked for its
/// streams: any title with an IMDb id.
fn resolved(mut title: Title, resolver: Option<&ProviderId>) -> Title {
    if title.providers.is_empty() && title.key.id.is_imdb() {
        if let Some(resolver) = resolver {
            title.providers.insert(resolver.clone());
        }
    }
    title
}

/// The item a placeholder is: a title an import knows and no rail listed.
fn placeholder_item(placeholder: &Placeholder) -> MovieItem {
    MovieItem {
        id: placeholder.imdb.clone(),
        kind: placeholder.kind.clone(),
        name: placeholder.title.clone(),
        year: placeholder.year.clone(),
        provider: String::new(),
        addon: IMPORTED_ADDON.to_owned(),
        ..MovieItem::default()
    }
}

/// How long a rails refresh stays good for.
///
/// A page landing reloads the library so the grid can show what was just
/// appended, and re-fetching every rail on each page is what made the grid
/// rebuild under the person scrolling (a live rail answers in another order
/// seconds later) — besides costing a request per page. Within this window
/// [`refresh_if_due`] does nothing; a rail turned on or off refreshes at once.
const REFRESH_AFTER: Duration = Duration::from_secs(120);

/// The same after a refresh some source did not answer: sooner, not at once.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The most a source's answer may weigh: a large account's library is several
/// megabytes, and the transport's default stops at one.
pub(crate) const ANSWER_BYTES: u64 = 32 << 20;

/// What the last refresh saw: when it ran and the rails it asked for.
struct Refreshed {
    at: Instant,
    good_for: Duration,
    rails: Vec<String>,
}

/// The last rails refresh of this process.
static LAST_REFRESH: Mutex<Option<Refreshed>> = Mutex::new(None);

/// One refresh at a time: two jobs asking at once must not both fetch every
/// rail (Simkl's calendar is 2.5 MB).
static REFRESHING: Mutex<()> = Mutex::new(());

/// The `movies.json` the projection last took the person's marks from, and its
/// modified time then (`None`: the file was missing).
static LAST_FOLD: Mutex<Option<(std::path::PathBuf, Option<std::time::SystemTime>)>> = Mutex::new(None);

/// The modified time of the person's record, which is what the fold into the
/// projection reads. `None` when the file is missing or its time cannot be read.
fn record_stamp(app: &AppPaths) -> Option<std::time::SystemTime> {
    std::fs::metadata(heronite_watch_state::store::movies_path(app)).and_then(|meta| meta.modified()).ok()
}

/// Whether the rails are due a refresh: never fetched, fetched long enough ago,
/// or the set the person turned on changed.
///
/// A mark is **not** a reason: it is local, and [`library`] folds it into the
/// projection without asking any source (`fold_marks`).
fn refresh_due(last: Option<&Refreshed>, rails: &[String]) -> bool {
    let Some(last) = last else { return true };
    last.at.elapsed() >= last.good_for || last.rails.as_slice() != rails
}

/// The movies Collection as the projection holds it now. **No network**: the
/// sources are asked by [`refresh_if_due`], which the app runs as a job of its
/// own and follows with a reload when it wrote.
///
/// A mark or a finished session (a change to `movies.json`) is folded into the
/// projection here first, so a cover never says "Not watched" under a page that
/// says "Watched" — without fetching every rail to get there.
pub fn library(app: &AppPaths, include_hidden: bool) -> Result<Library> {
    let root = app.cache.join(ROOT);
    if let Err(error) = fold_marks(app, &root) {
        log::warn!("watch projection: the person's marks could not be folded in: {error:#}");
    }
    Library::load_with(&DataPaths::at(root), include_hidden)
}

/// Folds this machine's records into `titles`, and says whether any changed.
pub(crate) fn fold_records(titles: &mut [Title], local: &crate::progress::LocalProgress) -> bool {
    let mut changed = false;
    for title in titles {
        if let Some(record) = local.of(title) {
            let before = title.watched.clone();
            fold_watch(title, &record);
            changed |= title.watched != before;
        }
    }
    changed
}

/// Folds `movies.json` into the stored titles when it changed since the last
/// fold. A projection not written yet is left alone: the first refresh writes it,
/// marks included.
fn fold_marks(app: &AppPaths, root: &std::path::Path) -> Result<()> {
    let seen = (heronite_watch_state::store::movies_path(app), record_stamp(app));
    let mut last = LAST_FOLD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if last.as_ref() == Some(&seen) {
        return Ok(());
    }
    let local = crate::progress::LocalProgress::read(app);
    let folded = collection::rewrite(root, |titles| {
        if local.is_empty() {
            return false;
        }
        fold_records(titles, &local)
    })?;
    if folded {
        log::debug!("watch projection: the person's marks were folded in without a refresh");
    }
    *last = Some(seen);
    Ok(())
}

/// Asks every source for its rails when they are due ([`REFRESH_AFTER`], or
/// the rails turned on changed) and writes the projection. `Ok(true)` when what
/// the screens read changed, so the caller reloads; `Ok(false)` when nothing was
/// due, the answer was the same, or another refresh was already running. A source
/// that fails keeps what it last said, and the others are read all the same.
///
/// Network work: never call it on the UI thread, and never from a library load.
pub fn refresh_if_due(app: &AppPaths) -> Result<bool> {
    let root = app.cache.join(ROOT);
    // The collection rails this build has and the person turned on. The refresh
    // keeps a rail's titles while its source cannot answer, and drops the ones a
    // rail no longer holds — or a rail that is now off — with the rail.
    let rails = crate::collections::enabled(app);
    let ids: Vec<String> = rails.iter().map(|(_, rail)| rail.id.clone()).collect();
    let due = refresh_due(LAST_REFRESH.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref(), &ids);
    if !due {
        return Ok(false);
    }
    let _running = match REFRESHING.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            log::debug!("movies provider: a refresh is already running");
            return Ok(false);
        }
    };
    let http = UreqTransport::with_limits(Duration::from_secs(20), ANSWER_BYTES);
    // The marks the fetch folds in are read inside it: a mark landing while the
    // rails are asked is folded by the next load (`fold_marks`).
    let at = Instant::now();
    let mut missed = Missed::default();
    let changed = refresh_projection(app, &root, &ids, || {
        let fetched = items(&http, app, &rails);
        missed = fetched.missed;
        fetched
    })?;
    let good_for = if missed == Missed::default() { REFRESH_AFTER } else { RETRY_AFTER };
    *LAST_REFRESH.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Refreshed { at, good_for, rails: ids });
    Ok(changed)
}

/// Writes the metadata source's pictures for one title into the projection now.
///
/// A page has just described `title` and cached the answer; this puts its
/// poster and backdrop where the card reads them, so the card draws a real
/// picture on the next load instead of the addon host's id-derived guess (a 404
/// for a title that host does not know). `false` when nothing was cached for the
/// title, the answer has no art, or the projection already had it; `true` when
/// the projection was written.
///
/// Called from a background task: it reads and may rewrite the projection.
pub fn adopt_cached_art(app: &AppPaths, title: &TitleRef) -> Result<bool> {
    let Some(provider) = ProviderId::new(&title.provider) else { return Ok(false) };
    let root = app.cache.join(details_cache::ROOT);
    let sources = crate::metadata::sources_key(app);
    let Some(cached) = details_cache::read(&root, title, &sources) else { return Ok(false) };
    let art = Art { poster: cached.details.poster, background: cached.details.background, logo: None };
    if art.poster.is_none() && art.background.is_none() {
        return Ok(false);
    }
    let key = TitleKey::of_source(&title.kind, &title.id, &provider);
    let root = app.cache.join(collection::ROOT);
    let written = collection::adopt_art(&root, &key, art)?;
    if written {
        log::info!("watch art: {} ({}: {}) took its pictures from the metadata source", title.id, title.kind, title.provider);
    }
    Ok(written)
}

/// Writes what `fetch` brought. A title only a catalogue page lists is in no answer:
/// its mark comes from this machine's records, like everybody else's.
fn refresh_projection(app: &AppPaths, root: &std::path::Path, rails: &[String], fetch: impl FnOnce() -> Fetched) -> Result<bool> {
    collection::refresh_with(
        root,
        rails,
        || Ok(fetch()),
        |titles| {
            fold_records(titles, &crate::progress::LocalProgress::read(app));
        },
    )
}

/// Every provider's rails, in registry order. One that fails is left out and said
/// so (`Missed`): what it last answered stays, and the others are not held back.
///
/// The library is built by the one model the tests exercise (`Titles`), then
/// projected into the records the screens still read. The shelf and the
/// placeholders travel beside the rails, not as rails of their own.
fn items(http: &dyn Transport, app: &AppPaths, collections: &[(String, CollectionDescriptor)]) -> Fetched {
    let credentials = StoreCredentials::new(app);
    let ctx = Ctx { http, credentials: &credentials };
    let mut rails = Vec::new();
    let mut missed = Missed::default();
    for provider in registry::providers() {
        match provider.browse(&ctx) {
            Ok(found) => rails.extend(found),
            Err(error) => {
                log::warn!("watch library: {} could not be asked, keeping what it last said: {error:#}", provider.name());
                missed.media = true;
            }
        }
    }
    // Browsing rails come from the catalogue sources the person turned on, not
    // from a media provider: a source that is off contributes nothing, to the
    // home or to the tabs.
    let ids = CatalogIds::at(app);
    let catalog_ctx = CatalogCtx { http, credentials: &credentials, cache: Some(&ids) };
    let enabled = heronite_watch_state::settings::read(app).catalog_sources;
    let (listed, unasked) = catalog_rails(&heronite_watch_catalogs::enabled(&enabled), &catalog_ctx);
    rails.extend(listed);
    missed.catalogs = unasked;
    // The person's own shelf: a title they kept opens like any other, even on a
    // refresh where no rail carried it.
    let shelf = crate::personal::read(app);
    let mut kept = shelf.watchlist;
    kept.extend(shelf.favourites);
    // Titles an import brought that no rail lists: titles like any other, whose
    // streams are asked for when their page opens.
    let imported = heronite_watch_state::placeholders::read(app);
    // The collection rails the person turned on: their mark, and the titles they
    // brought that nothing else did. What they did not bring leaves with them.
    let (collections, answered) = collection_rails(http, app, collections);
    // The media provider that would resolve a stream for a kept title whose
    // snapshot names none (a tracker's watchlist entry arrives bare). The same
    // provider a catalogue stamps on everything it lists.
    let resolver = registry::providers().first().map(|provider| ProviderId::declared(provider.id()));
    let mut titles =
        Titles::from_parts_resolved(Parts { rails, collections, shelf: &kept, placeholders: &imported.items }, resolver.as_ref());
    // Art the catalogue could not give: a source's cached answer usually knows
    // the picture (TMDB has no poster yet for an unreleased show, Simkl does).
    titles.fold_cached_art(app);
    titles.fold_local_progress(&crate::progress::LocalProgress::read(app));
    Fetched { titles: titles.into_titles(), answered, missed }
}

/// One rail per enabled collection, in the person's order, and the ids of the
/// rails that answered — an empty page is an answer, a source that could not be
/// asked (no key, an outage) is not.
///
/// A rule is a catalogue page asked of the source that declared it, so one rail
/// costs what a tab page costs; a source that cannot answer costs that rail and
/// nothing else.
fn collection_rails(
    http: &dyn Transport,
    app: &AppPaths,
    collections: &[(String, CollectionDescriptor)],
) -> (Vec<(String, Vec<Title>)>, Vec<String>) {
    let mut rails = Vec::new();
    let mut answered = Vec::new();
    for (source, descriptor) in collections {
        match crate::collections::rail_with(http, app, source, descriptor) {
            Ok(titles) => {
                answered.push(descriptor.id.clone());
                if !titles.is_empty() {
                    rails.push((descriptor.id.clone(), titles));
                }
            }
            // The reason goes to the log only: a transport URL can carry a
            // debrid key.
            Err(error) => log::warn!("watch collection {}: {error:#}", descriptor.id),
        }
    }
    (rails, answered)
}

/// One rail per enabled source and kind, from that source's first catalogue of
/// the kind, every title marked as a Top item so the home shelves can pick them;
/// and whether any of them could not be asked.
fn catalog_rails(sources: &[&dyn WatchCatalogSource], ctx: &CatalogCtx<'_>) -> (Vec<Rail>, bool) {
    let mut rails = Vec::new();
    let mut missed = false;
    for source in sources {
        let catalogs = match source.catalogs(ctx) {
            Ok(catalogs) => catalogs,
            // One source failing (no key, an outage) must not empty the home.
            Err(error) => {
                log::warn!("watch catalogs {}: {error:#}", source.descriptor().id);
                missed = true;
                continue;
            }
        };
        for kind in ["movie", "series"] {
            let Some(descriptor) = catalogs.iter().find(|catalog| catalog.kind == kind) else { continue };
            let request = CatalogRequest { catalog: descriptor.id.clone(), ..CatalogRequest::first(kind) };
            match source.catalog(ctx, &request) {
                Ok(page) if !page.items.is_empty() => {
                    let items = page.items.into_iter().map(|mut title| {
                        title.top = true;
                        title
                    });
                    rails.push(Rail { catalog: RailDescriptor { id: "top", kind }, items: items.collect() });
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!("watch catalogs {}: {error:#}", source.descriptor().id);
                    missed = true;
                }
            }
        }
    }
    (rails, missed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::catalog::{CatalogDescriptor, CatalogPage, CatalogSourceDescriptor};
    use heronite_watch_core::title::ProviderId;

    fn provider() -> ProviderId {
        ProviderId::declared("stremio")
    }

    /// A title a source answers with: one provider, no rail.
    fn title(id: &str, top: bool) -> Title {
        let mut title = Title::new(TitleKey::of_source("movie", id, &provider()), id).plays(provider());
        title.top = top;
        title
    }

    fn placeholder(imdb: &str) -> Placeholder {
        Placeholder {
            imdb: imdb.into(),
            kind: "movie".into(),
            title: "Imported Film".into(),
            year: Some("2020".into()),
            provider: "simkl".into(),
            first_seen: None,
        }
    }

    /// A list entry a tracker brought: no provider, which is what the import
    /// writes (`import::list_item` keeps provenance, and there is none).
    fn tracker_item(id: &str, kind: &str) -> ShelfTitle {
        ShelfTitle { id: id.into(), kind: kind.into(), name: id.into(), ..ShelfTitle::default() }
    }

    struct NoNet;

    impl Transport for NoNet {
        fn get(&self, _: &url::Url) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn post_json(&self, _: &url::Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
    }

    struct NoCredentials;

    impl heronite_watch_core::provider::Credentials for NoCredentials {
        fn get(&self, _: &str) -> Result<Option<heronite_watch_core::provider::Secret>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &heronite_watch_core::provider::Secret) -> Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    /// A catalogue source of the test's own, offering one film.
    struct Stub;

    const STUB: CatalogSourceDescriptor = CatalogSourceDescriptor { id: "stub", name: "Stub" };

    impl WatchCatalogSource for Stub {
        fn descriptor(&self) -> &CatalogSourceDescriptor {
            &STUB
        }
        fn catalogs(&self, _: &CatalogCtx<'_>) -> Result<Vec<CatalogDescriptor>> {
            Ok(vec![CatalogDescriptor {
                id: "shelf".into(),
                name: "Shelf".into(),
                kind: "movie".into(),
                sorts: Vec::new(),
                filters: Vec::new(),
                search: false,
                paging: true,
            }])
        }
        fn catalog(&self, _: &CatalogCtx<'_>, _: &CatalogRequest) -> Result<CatalogPage> {
            Ok(CatalogPage { items: vec![title("tt1", false)], more: false, consumed: 1 })
        }
    }

    #[test]
    fn an_enabled_source_supplies_the_browsing_rail() {
        let http = NoNet;
        let credentials = NoCredentials;
        let ctx = CatalogCtx { http: &http, credentials: &credentials, cache: None };
        let (rails, missed) = catalog_rails(&[&Stub], &ctx);
        assert!(!missed);
        assert_eq!(rails.len(), 1, "one rail, for the kind it offers");
        assert_eq!((rails[0].catalog.id, rails[0].catalog.kind), ("top", "movie"));
        assert!(rails[0].items.iter().all(|title| title.top), "a browsing rail's items are Top items");
    }

    #[test]
    fn a_source_that_is_off_contributes_no_rail() {
        let http = NoNet;
        let credentials = NoCredentials;
        let ctx = CatalogCtx { http: &http, credentials: &credentials, cache: None };
        assert!(catalog_rails(&[], &ctx).0.is_empty(), "nothing enabled, nothing to browse");
    }

    fn rail(id: &'static str, items: Vec<Title>) -> Rail {
        Rail { catalog: RailDescriptor { id, kind: "movie" }, items }
    }

    #[test]
    fn a_mark_made_here_reaches_the_title_the_screens_read() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        // A title the provider never counted, marked watched on its page: the
        // record lives in `movies.json`, and without the fold the cover would
        // still say it was never watched.
        let mut titles = Titles::from_parts(Parts {
            rails: vec![rail("top", vec![title("tt1", false)])],
            collections: Vec::new(),
            shelf: &[],
            placeholders: &[],
        });
        use crate::progress::{Mark, MarkTarget};
        let mark =
            Mark { provider: "stremio", id: "tt1", imdb: Some("tt1"), kind: "movie", name: "tt1", year: None, target: MarkTarget::Movie };
        assert!(crate::progress::set_watched(&app, &mark, true).is_ok());

        titles.fold_local_progress(&crate::progress::LocalProgress::read(&app));

        let seen = titles.get(&TitleKey::of_source("movie", "tt1", &provider())).and_then(|title| title.watched.as_ref());
        let seen = seen.expect("the mark reaches the title");
        assert_eq!(seen.state(), heronite_watch_core::progress::WatchedState::Watched);
        assert_eq!(seen.minutes, 0.0, "a mark by hand says nothing about time spent");
    }

    fn shelf_item(id: &str) -> ShelfTitle {
        ShelfTitle { id: id.into(), kind: "movie".into(), name: id.into(), provider: "stremio".into(), ..ShelfTitle::default() }
    }

    #[test]
    fn a_kept_title_rides_after_the_rails_and_before_the_placeholders() {
        let shelf = vec![shelf_item("tt3")];
        let placeholders = vec![placeholder("tt9")];
        let titles = Titles::from_parts(Parts {
            rails: vec![rail("top", vec![title("tt1", true)])],
            collections: Vec::new(),
            shelf: &shelf,
            placeholders: &placeholders,
        });
        let ids: Vec<&str> = titles.titles().iter().map(|title| title.key.id.as_str()).collect();
        assert_eq!(ids, ["tt1", "tt3", "tt9"], "the rails, then the shelf, then what nothing here plays");
    }

    #[test]
    fn a_collection_mark_keeps_the_feed_behind_it() {
        let mut listed = title("tt1", true);
        listed.rails = vec![RailMark::feed("tmdb", "movie:tmdb:top:Popular")];
        let titles = Titles::from_parts(Parts {
            rails: vec![rail("top", vec![listed])],
            collections: vec![("tmdb:top-rated:movie".to_owned(), vec![title("tt1", false)])],
            shelf: &[],
            placeholders: &[],
        });
        let held = &titles.titles()[0];
        assert_eq!(
            held.rails.first(),
            Some(&RailMark::collection("tmdb:top-rated:movie")),
            "the collection outranks the feed key: it is what the wire carries"
        );
        assert_eq!(
            held.rails.get(1),
            Some(&RailMark::feed("tmdb", "movie:tmdb:top:Popular")),
            "and the catalogue that listed it is not destroyed in memory"
        );
        assert_eq!(held.rails.first().map(RailMark::as_wire).as_deref(), Some("collection:tmdb:top-rated:movie"));
    }

    #[test]
    fn a_collection_rail_adds_a_title_no_other_rail_brought() {
        let title = title("tt4", false);
        let titles = Titles::from_parts(Parts {
            rails: Vec::new(),
            collections: vec![("tmdb:top-rated:movie".to_owned(), vec![title])],
            shelf: &[],
            placeholders: &[],
        });
        assert_eq!(titles.len(), 1);
        assert_eq!(titles.titles()[0].rails.first(), Some(&RailMark::collection("tmdb:top-rated:movie")));
    }

    #[test]
    fn the_first_collection_of_the_settings_order_names_a_title() {
        let mut series = title("tt1", false);
        series.key.kind = heronite_watch_core::title::TitleKind::Series;
        let titles = Titles::from_parts(Parts {
            rails: Vec::new(),
            collections: vec![
                ("tmdb:popular:movie".to_owned(), vec![title("tt1", false)]),
                ("tmdb:top-rated:movie".to_owned(), vec![series]),
            ],
            shelf: &[],
            placeholders: &[],
        });
        let marks: Vec<(&str, &str, Option<String>)> = titles
            .titles()
            .iter()
            .map(|title| (title.key.id.as_str(), title.key.kind.as_str(), title.rails.first().map(RailMark::as_wire)))
            .collect();
        assert_eq!(
            marks,
            [
                ("tt1", "movie", Some("collection:tmdb:popular:movie".to_owned())),
                ("tt1", "series", Some("collection:tmdb:top-rated:movie".to_owned())),
            ],
            "a title in two rails keeps the first, and the same id in another kind is another title"
        );
    }

    #[test]
    fn a_collection_whose_source_cannot_answer_costs_that_rail_only() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        // Turned on, but the credential store holds no TMDB key: the rule cannot
        // be resolved, and that is a log line rather than a broken library.
        let settings =
            heronite_watch_state::settings::Settings { home_rails: vec!["tmdb:top-rated:movie".to_owned()], ..Default::default() };
        heronite_watch_state::settings::write(&app, &settings).unwrap();
        let (rails, answered) = collection_rails(&NoNet, &app, &crate::collections::enabled(&app));
        assert!(rails.is_empty() && answered.is_empty(), "a keyless source is skipped, not fatal");
    }

    #[test]
    fn two_rails_carrying_one_title_keep_both_the_providers_and_the_placement() {
        let mut first = title("tt1", false);
        first.rails = vec![RailMark::feed("tmdb", "movie:top:Popular")];
        let mut second = title("tt1", true);
        second.providers.insert(ProviderId::declared("youtube"));
        let titles = Titles::from_parts(Parts {
            rails: vec![rail("continue-watching", vec![first]), rail("top", vec![second])],
            collections: Vec::new(),
            shelf: &[],
            placeholders: &[],
        });
        let held = &titles.titles()[0];
        assert_eq!(titles.len(), 1, "one title, not two");
        assert_eq!(held.providers.len(), 2, "the second observation's provider is not lost");
        assert!(held.top, "a Top placement is kept from any observation");
    }

    #[test]
    fn the_library_keeps_the_order_the_availability_and_the_first_mark() {
        let mut listed = title("tt1", true);
        listed.rails = vec![RailMark::feed("tmdb", "movie:top:Popular")];
        let placeholders = vec![placeholder("tt9")];
        let rails = vec![rail("top", vec![listed, title("tt2", true)]), rail("personal", vec![title("tt3", false)])];
        let collections = vec![("tmdb:top-rated:movie".to_owned(), vec![title("tt1", false), title("tt4", false)])];

        let titles = Titles::from_parts(Parts { rails, collections, shelf: &[], placeholders: &placeholders });

        let rows: Vec<(&str, bool, Option<String>)> = titles
            .titles()
            .iter()
            .map(|title| (title.key.id.as_str(), title.available(), title.rails.first().map(RailMark::as_wire)))
            .collect();
        assert_eq!(
            rows,
            [
                ("tt1", true, Some("collection:tmdb:top-rated:movie".to_owned())),
                ("tt2", true, None),
                ("tt3", true, None),
                ("tt9", false, None),
                ("tt4", true, Some("collection:tmdb:top-rated:movie".to_owned())),
            ],
            "the rails' order, then the placeholders, then what only a collection brought"
        );
    }

    #[test]
    fn two_rails_carrying_one_title_give_one_title() {
        let mut first = title("tt1", true);
        first.rails = vec![RailMark::feed("tmdb", "movie:top:Popular")];
        let mut second = title("tt1", true);
        second.providers.insert(ProviderId::declared("youtube"));
        second.rails = vec![RailMark::feed("cinemeta", "movie:new")];

        let titles = Titles::from_parts(Parts {
            rails: vec![rail("top", vec![first]), rail("new", vec![second])],
            collections: Vec::new(),
            shelf: &[],
            placeholders: &[],
        });

        assert_eq!(titles.len(), 1, "one title, not two");
        let title = &titles.titles()[0];
        assert_eq!(title.providers.len(), 2, "both providers play it");
        assert_eq!(title.rails.len(), 2, "both rails are remembered");
        assert_eq!(title.rails[0], RailMark::feed("tmdb", "movie:top:Popular"), "the first rail still names it");
    }

    #[test]
    fn a_kept_title_the_rails_did_not_carry_is_still_a_title() {
        let shelf = vec![shelf_item("tt3")];
        let titles = Titles::from_parts(Parts { rails: Vec::new(), collections: Vec::new(), shelf: &shelf, placeholders: &[] });
        assert_eq!(titles.len(), 1);
        assert!(titles.titles()[0].available(), "the snapshot names the provider that played it");
    }

    #[test]
    fn a_placeholder_is_a_title_nothing_here_plays() {
        let placeholders = vec![placeholder("tt9")];
        let titles = Titles::from_parts(Parts { rails: Vec::new(), collections: Vec::new(), shelf: &[], placeholders: &placeholders });
        assert_eq!(titles.len(), 1);
        assert!(!titles.titles()[0].available(), "a title a provider knows and no source here plays");
        assert_eq!(titles.titles()[0].key.id.as_str(), "tt9");
        assert_eq!(titles.titles()[0].release.as_deref(), Some("2020"));
    }

    #[test]
    fn a_kept_title_a_tracker_listed_is_played_by_the_builds_provider() {
        // Simkl's watchlist arrives bare: the shelf keeps provenance, and there
        // is none. Kept as written it projected as an `imported` placeholder —
        // grey and unplayable — although the stream provider has the show. That
        // is the "Stranger Things has no stream" report.
        let shelf = vec![tracker_item("tt4574334", "series")];
        let titles = Titles::from_parts_resolved(
            Parts { rails: Vec::new(), collections: Vec::new(), shelf: &shelf, placeholders: &[] },
            Some(&provider()),
        );
        let held = &titles.titles()[0];
        assert!(held.available(), "a kept title is a title to play");
        assert!(held.played_by(&provider()), "under the provider that would resolve its stream");

        // Nor does an import's placeholder say that nothing plays it: no catalogue
        // listed it, and nobody asked for its streams.
        let placeholders = vec![placeholder("tt9")];
        let titles = Titles::from_parts_resolved(
            Parts { rails: Vec::new(), collections: Vec::new(), shelf: &[], placeholders: &placeholders },
            Some(&provider()),
        );
        assert!(titles.titles()[0].played_by(&provider()), "an imported title is a title to play");

        // An id in another provider's space needs that provider's own API: this
        // build's stream provider cannot ask for it.
        let shelf = vec![tracker_item("kitsu:42", "series")];
        let titles = Titles::from_parts_resolved(
            Parts { rails: Vec::new(), collections: Vec::new(), shelf: &shelf, placeholders: &[] },
            Some(&provider()),
        );
        assert!(!titles.titles()[0].available(), "a foreign id stays bare");
    }

    #[test]
    fn a_kept_titles_projection_names_the_provider_that_plays_it() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = vec![tracker_item("tt4574334", "series")];
        let titles = Titles::from_parts_resolved(
            Parts { rails: Vec::new(), collections: Vec::new(), shelf: &shelf, placeholders: &[] },
            Some(&provider()),
        );
        heronite_watch_state::collection::write_root(dir.path(), titles.titles()).unwrap();

        let library = Library::load_with(&DataPaths::at(dir.path().to_path_buf()), true).unwrap();
        let game = &library.games[0];
        assert_eq!(game.runner, "stremio", "the record names the provider that can play it");
        assert!(game.installed, "not a placeholder: the tiles do not grey it");
        let extra = game.game.extra.as_ref().expect("the record carries its Watch fields");
        assert_eq!(extra.get("imported").and_then(serde_json::Value::as_bool), Some(false));
    }

    #[test]
    fn a_card_takes_the_metadata_sources_picture_when_the_catalogue_has_none() {
        // An unreleased show: the catalogue lists it with no poster, so the
        // writer would guess the addon host's id-derived URL (a 404). The
        // metadata source knows the picture — the page cached it — and the card
        // takes it. A poster the catalogue gave always wins.
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let mut settings = crate::settings::read(&app);
        settings.metadata_sources = vec!["cinemeta".to_owned()];
        crate::settings::write(&app, &settings).unwrap();

        let bare = title("tt33270279", true);
        let mut owned = title("tt1", true);
        owned.art.poster = Some("https://img/own-poster.jpg".into());
        let bare_key = bare.key.clone();
        let owned_key = owned.key.clone();
        let mut titles = Titles::from_parts(Parts {
            rails: vec![rail("new", vec![bare, owned])],
            collections: Vec::new(),
            shelf: &[],
            placeholders: &[],
        });

        // What a page caches for each of the two, in the sources' key.
        let cache_root = app.cache.join(details_cache::ROOT);
        let sources = crate::metadata::sources_key(&app);
        let poster = "https://wsrv.nl/?url=https://simkl.in/posters/19/1936_m.webp&q=90";
        for key in [&bare_key, &owned_key] {
            let reference = TitleRef::new("stremio", key.id.as_str(), key.kind.as_str());
            let details = heronite_watch_core::metadata::TitleDetails {
                poster: Some(poster.into()),
                genres: vec!["Drama".into()],
                ..Default::default()
            };
            details_cache::write(&cache_root, &reference, &sources, &details, chrono::Utc::now()).unwrap();
        }

        titles.fold_cached_art(&app);
        assert_eq!(titles.get(&bare_key).and_then(|title| title.art.poster.as_deref()), Some(poster), "the empty card takes it");
        assert_eq!(titles.get(&bare_key).unwrap().genres, ["Drama"], "and the genres its provider does not name");
        assert_eq!(
            titles.get(&owned_key).and_then(|title| title.art.poster.as_deref()),
            Some("https://img/own-poster.jpg"),
            "a poster the catalogue gave is kept"
        );
    }

    #[test]
    fn a_poster_the_answer_echoed_from_the_addon_host_is_not_taken() {
        // Cinemeta's answer names `live.metahub.space/poster/small/{id}/img`,
        // which is the writer's own guess: folding it would put a 404 in front of
        // the card's real backdrop.
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let mut settings = crate::settings::read(&app);
        settings.metadata_sources = vec!["cinemeta".to_owned()];
        crate::settings::write(&app, &settings).unwrap();

        let listed = title("tt42027157", true);
        let key = listed.key.clone();
        let mut titles =
            Titles::from_parts(Parts { rails: vec![rail("new", vec![listed])], collections: Vec::new(), shelf: &[], placeholders: &[] });
        let reference = TitleRef::new("stremio", key.id.as_str(), key.kind.as_str());
        let details = heronite_watch_core::metadata::TitleDetails {
            poster: Some("https://live.metahub.space/poster/small/tt42027157/img".into()),
            ..Default::default()
        };
        details_cache::write(
            &app.cache.join(details_cache::ROOT),
            &reference,
            &crate::metadata::sources_key(&app),
            &details,
            chrono::Utc::now(),
        )
        .unwrap();

        titles.fold_cached_art(&app);
        assert_eq!(
            titles.get(&key).and_then(|title| title.art.poster.as_deref()),
            None,
            "the addon host's guess is not the source's picture"
        );
    }

    #[test]
    fn a_page_reload_does_not_refetch_the_rails_but_a_new_rail_does() {
        let rails = vec!["tmdb:top-rated:movie".to_owned()];
        assert!(refresh_due(None, &rails), "the first refresh fetches");
        let just_now = Refreshed { at: Instant::now(), good_for: REFRESH_AFTER, rails: rails.clone() };
        assert!(!refresh_due(Some(&just_now), &rails), "inside the window nothing is fetched");
        let stale =
            Refreshed { at: Instant::now() - REFRESH_AFTER - Duration::from_secs(1), good_for: REFRESH_AFTER, rails: rails.clone() };
        assert!(refresh_due(Some(&stale), &rails), "the window passes");
        assert!(refresh_due(Some(&just_now), &["other:rail".to_owned()]), "turning a rail on refreshes at once");
    }

    #[test]
    fn the_production_path_plays_what_only_an_import_knows() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        // Catalogue sources are off by default and Stremio has no account here,
        // so the only title is the one an import brought.
        heronite_watch_state::placeholders::upsert(&app, placeholder("tt9")).unwrap();

        let fetched = items(&NoNet, &app, &[]);
        assert_eq!(fetched.titles.len(), 1, "the placeholder is the library");
        assert!(fetched.titles[0].available(), "and its streams can be asked for");
        heronite_watch_state::collection::write_root(dir.path(), &fetched.titles).unwrap();
        let library = Library::load_with(&DataPaths::at(dir.path().to_path_buf()), true).unwrap();
        assert!(library.games[0].installed, "so nothing greys it");
        assert_eq!(library.games[0].runner, "stremio", "and it stands with every other title");
    }

    #[test]
    fn the_production_path_plays_a_watchlist_entry_a_tracker_brought() {
        // What Simkl's pull writes for a watchlisted show it could not place in
        // the library: a bare snapshot, no provider. The production path must
        // stamp the stream provider that resolves its IMDb id — this is the
        // "Stranger Things has no stream" report.
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let mut personal = heronite_watch_core::personal::PersonalLibrary::default();
        personal.add_watchlist(&tracker_item("tt4574334", "series"));
        heronite_watch_state::personal::write(&app, &personal).unwrap();

        let fetched = items(&NoNet, &app, &[]);
        let held = fetched.titles.iter().find(|title| title.key.id.as_str() == "tt4574334").expect("the kept show is a title");
        assert!(held.available(), "kept, so its stream can be asked for");
        assert_eq!(held.key.id.space, heronite_watch_core::title::IdSpace::Imdb, "and by its IMDb id");
    }

    #[test]
    fn an_old_history_does_not_hide_what_the_account_saw_since() {
        let day = |day: u32| format!("2026-12-{day:02}T20:00:00Z").parse::<chrono::DateTime<chrono::Utc>>().unwrap();
        // The import ran on the 22nd and brought an episode watched on the 1st.
        let mut record = MovieProgress { provider: "stremio".into(), id: "tt1".into(), updated_at: day(22), ..Default::default() };
        let episode = heronite_watch_core::types::EpisodeProgress {
            finished: true,
            origin: heronite_watch_core::types::Origin::Imported,
            updated_at: day(22),
            remote_updated_at: Some(day(1)),
            ..Default::default()
        };
        record.episodes.insert("tt1:1:1".into(), episode);
        let mut show = title("tt1", true);
        let seen = Watched {
            at: Some(day(20)),
            position_ms: 600_000,
            duration_ms: 1_200_000,
            video: Some("tt1:1:2".into()),
            ..Default::default()
        };
        show.watched = Some(seen.clone());
        fold_watch(&mut show, &record);
        assert_eq!(show.watched, Some(seen), "the phone's episode of the 20th is the later one");

        show.watched = None;
        fold_watch(&mut show, &record);
        assert_eq!(show.watched.and_then(|seen| seen.at), Some(day(1)), "dated when it was watched, not imported");
    }

    #[test]
    fn a_placeholder_projects_as_unavailable_and_the_writer_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let placeholders = vec![placeholder("tt9")];
        let titles = Titles::from_parts(Parts { rails: Vec::new(), collections: Vec::new(), shelf: &[], placeholders: &placeholders });
        heronite_watch_state::collection::write_root(dir.path(), titles.titles()).unwrap();
        let library = Library::load_with(&DataPaths::at(dir.path().to_path_buf()), true).unwrap();
        let game = &library.games[0];
        assert!(!game.installed, "nothing here can play it, so the tiles grey it");
        assert_eq!(game.runner, "imported", "not a provider's record");
        assert_eq!(game.game.extra.as_ref().and_then(|extra| extra.get("imported")).and_then(serde_json::Value::as_bool), Some(true));
    }

    #[test]
    fn a_title_comes_back_from_the_projection_with_its_catalogue_and_its_state() {
        let dir = tempfile::tempdir().unwrap();
        let mut item = MovieItem {
            id: "tt1".into(),
            kind: "movie".into(),
            name: "A Film".into(),
            provider: "stremio".into(),
            addon: "tmdb".into(),
            top: true,
            catalog: Some("movie:top:Popular".into()),
            description: Some("A plot".into()),
            genres: vec!["Drama".into()],
            last_watched: Some("2026-11-12T20:00:00Z".into()),
            minutes_played: 42.0,
            ..MovieItem::default()
        };
        item.year = Some("2026".into());
        heronite_watch_state::collection::write_root(dir.path(), &[Title::of_item(&item)]).unwrap();

        let titles = Titles::from_projection(&DataPaths::at(dir.path().to_path_buf())).unwrap();
        assert_eq!(titles.len(), 1);
        let title = &titles.titles()[0];
        assert_eq!(title.key, TitleKey::of_item(&item));
        assert_eq!(title.name, item.name);
        assert_eq!(title.description.as_deref(), Some("A plot"));
        assert_eq!(title.genres, ["Drama"]);
        assert!(title.available());
        assert_eq!(title.providers.len(), 1, "one record carries one provider");
        assert_eq!(title.rails.len(), 1, "one record carries one mark");
        assert_eq!(
            title.rails[0],
            RailMark::feed("tmdb", "movie:top:Popular"),
            "the catalogue that listed it travels in the record's watchSource"
        );
        let stamp = chrono::DateTime::parse_from_rfc3339("2026-11-12T20:00:00Z").expect("an rfc3339 instant");
        assert_eq!(title.watched.as_ref().and_then(|seen| seen.at), Some(stamp.with_timezone(&chrono::Utc)));
        assert_eq!(title.watched.as_ref().map(|seen| seen.minutes), Some(42.0));
    }

    #[test]
    fn a_stream_probe_marks_the_record_and_the_writer_reads_it_back() {
        use heronite_watch_state::streams;
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        // The projection root lives under the cache; a probe is kept beside it.
        let root = app.cache.join(heronite_watch_state::collection::ROOT);
        std::fs::create_dir_all(&root).unwrap();
        streams::note(&app, "stremio", "movie", "tt1", 0).unwrap();
        let item = MovieItem {
            id: "tt1".into(),
            kind: "movie".into(),
            name: "A Film".into(),
            provider: "stremio".into(),
            addon: "cinemeta".into(),
            catalog: Some("movie:cinemeta:top:Popular".into()),
            ..MovieItem::default()
        };
        heronite_watch_state::collection::write_root(&root, &[Title::of_item(&item)]).unwrap();

        let library = Library::load_with(&DataPaths::at(root.clone()), true).unwrap();
        let extra = library.games[0].game.extra.as_ref().expect("the record's extra");
        assert_eq!(extra[heronite_watch_state::collection::SOURCE_KEY], "cinemeta", "where it was listed");
        assert_eq!(extra[heronite_watch_state::collection::STREAMS_KEY], false, "asked, and no stream answered");
        assert!(library.games[0].installed, "the record is still playable in principle; the probe is a separate fact");
    }

    #[test]
    fn a_mark_reaches_the_projection_without_a_refresh() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let root = app.cache.join(ROOT);
        std::fs::create_dir_all(&root).unwrap();
        let item =
            MovieItem { id: "tt1".into(), kind: "movie".into(), name: "A Film".into(), provider: "stremio".into(), ..MovieItem::default() };
        heronite_watch_state::collection::write_root(&root, &[Title::of_item(&item)]).unwrap();
        let finished = || heronite_watch_state::collection::titles(&root)[0].watched.as_ref().is_some_and(|watched| watched.finished);
        library(&app, true).unwrap();
        assert!(!finished(), "nothing marked yet");

        let mark = crate::progress::Mark {
            provider: "stremio",
            id: "tt1",
            imdb: Some("tt1"),
            kind: "movie",
            name: "A Film",
            year: None,
            target: crate::progress::MarkTarget::Movie,
        };
        crate::progress::set_watched(&app, &mark, true).unwrap();
        library(&app, true).unwrap();
        assert!(finished(), "the load folds the mark in: no source was asked");

        // The record's modified time has a coarse grain on some file systems.
        std::thread::sleep(Duration::from_millis(20));
        crate::progress::set_watched(&app, &mark, false).unwrap();
        library(&app, true).unwrap();
        assert!(!finished(), "and takes it away again");
    }

    #[test]
    fn the_projections_two_readers_agree() {
        let dir = tempfile::tempdir().unwrap();
        let at = chrono::DateTime::parse_from_rfc3339("2026-11-12T20:00:00Z").expect("an rfc3339 instant").with_timezone(&chrono::Utc);
        let mut listed = title("tt1", true);
        listed.rails = vec![RailMark::feed("tmdb", "movie:top:Popular")];
        listed.released = Some("2026-11-14".into());
        listed.runtime = Some("173 min".into());
        listed.watched = Some(heronite_watch_core::title::Watched {
            at: Some(at),
            minutes: 42.0,
            position_ms: 2_271_644,
            duration_ms: 6_628_768,
            finished: false,
            video: Some("tt1:1:2".into()),
        });
        let placeholders = vec![placeholder("tt9")];
        let titles = Titles::from_parts(Parts {
            rails: vec![rail("top", vec![listed])],
            collections: Vec::new(),
            shelf: &[],
            placeholders: &placeholders,
        });
        heronite_watch_state::collection::write_root(dir.path(), titles.titles()).unwrap();

        let raw = heronite_watch_state::collection::titles(dir.path());
        let loaded = Titles::from_projection(&DataPaths::at(dir.path().to_path_buf())).unwrap();

        let view = |titles: &[Title]| -> Vec<String> {
            titles
                .iter()
                .map(|title| {
                    format!(
                        "{}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                        title.key.id.as_str(),
                        title.available(),
                        title.providers.len(),
                        title.rails.len(),
                        title.rails.first().map(RailMark::as_wire),
                        title.name,
                        title.release,
                        title.released,
                        title.runtime,
                        title.description,
                        title.genres,
                        title.art,
                        title.watched,
                    )
                })
                .collect()
        };
        assert_eq!(view(&raw), view(loaded.titles()), "the raw decode and the loaded-library decode must agree");
        assert!(!raw[1].available(), "and the placeholder is one, whichever reader");
    }

    #[test]
    fn a_provider_out_of_reach_does_not_stop_the_others() {
        struct Down;
        impl Transport for Down {
            fn get(&self, _: &url::Url) -> Result<Vec<u8>> {
                anyhow::bail!("no network")
            }
            fn post_json(&self, _: &url::Url, _: &serde_json::Value) -> Result<Vec<u8>> {
                anyhow::bail!("no network")
            }
        }
        use heronite_watch_core::provider::{Credentials, Secret};
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        StoreCredentials::new(&app).set("stremio", &Secret::new(serde_json::json!({"authKey": "k"}))).unwrap();
        crate::personal::toggle_watchlist(&app, &tracker_item("tt1", "movie")).unwrap();
        let fetched = items(&Down, &app, &[]);
        assert!(fetched.missed.media, "said, so what the account last answered is kept");
        assert_eq!(fetched.titles.len(), 1, "the shelf is here all the same");
    }

    #[test]
    fn a_refresh_keeps_the_mark_of_a_title_only_a_page_lists() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let record = MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            finished: true,
            updated_at: chrono::Utc::now(),
            ..MovieProgress::default()
        };
        heronite_watch_state::store::update_movies(&app, |movies| {
            movies.progress.push(record);
            Ok(())
        })
        .unwrap();
        let mut page = title("tt1", true);
        page.rails = vec![RailMark::feed("cinemeta", "movie:cinemeta:top:Popular")];
        let root = app.cache.join(ROOT);
        collection::write_root(&root, &[page]).unwrap();
        refresh_projection(&app, &root, &[], Fetched::default).unwrap();
        assert!(collection::titles(&root)[0].watched.as_ref().is_some_and(|seen| seen.finished));
        assert!(!refresh_projection(&app, &root, &[], Fetched::default).unwrap(), "and the next one changes nothing");
    }
}
