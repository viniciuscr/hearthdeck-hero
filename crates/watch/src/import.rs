//! Applying a pull to the local records.
//!
//! The local files stay the truth: an import writes into them **with provenance**,
//! never un-finishes a record, never touches an `unwatched` marker, never races the
//! outbox, and never overwrites a position the person set here since the last pull.
//! The provider's snapshot is saved last, and only if every write landed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};

use heronite_data::paths::AppPaths;
use heronite_watch_anilist::AnilistPull;
use heronite_watch_animeids::list::AnimeSet;
use heronite_watch_core::http::{http_status, Transport, UreqTransport};
use heronite_watch_core::personal::ShelfTitle;
use heronite_watch_core::personal::{ListDecision, Membership, PersonalLibrary, FAVOURITES, WATCHLIST};
use heronite_watch_core::provider::Ctx;
use heronite_watch_core::pull::{ListAnswer, Pulled, RemoteMembership, RemotePosition, RemoteWatch, WatchSync};
use heronite_watch_core::sync_rules::{reconcile, Action, Local, Remote, Seen};
use heronite_watch_core::tracker::{AnimeIds, Delivery, ListChange, TrackedTitle, TrackedView, TrackedWatch};
use heronite_watch_core::types::{EpisodeProgress, MovieProgress, Origin, StandingFact};
use heronite_watch_mal::MalPull;
use heronite_watch_simkl::pull::SimklPull;
use heronite_watch_state::import as cursor;
use heronite_watch_state::placeholders::{self, Placeholder};
use heronite_watch_state::sessions::{self, WatchSession};
use heronite_watch_state::store;
use heronite_watch_state::store::StoreCredentials;
use heronite_watch_state::tracking;

use crate::identity::{self, canon, slot, Slot};
use crate::trackers;
use crate::turn::Kind;

/// How long after a delivery our own write is still "not news".
const ECHO: chrono::Duration = chrono::Duration::minutes(5);

/// What the current pull asks for. Bumped when a pull's shape changes, so a cursor
/// written by an older build is refetched as a baseline: a snapshot sends only
/// deltas, and the rows a previous build skipped would never arrive otherwise.
///
/// 2: list membership is only trusted whole. The pull before this one read a
/// delta as if it were the list, so a cursor it wrote remembers nothing reliable
/// about the lists — and the local lists may have been emptied by it. A baseline
/// asks for the whole listing, which restores what the person kept.
///
/// 3: titles held under another status are remembered ([`ELSEWHERE`]), and rows
/// earlier pulls dropped (the anime ids of a row with an IMDb id, the episodes of a
/// completed show, everything after one bad row) are asked for again.
///
/// 4: a film nothing here plays became a placeholder and no record of being
/// watched, a watch kept no length, and an anime was kept by whichever id the
/// service gave: the whole history is read once more, which mends all three.
///
/// 5: where each service files a series (watching, completed, on hold, dropped) is
/// kept: an update names only what moved, so the rest is asked for once.
///
/// 6: an episode's own length, where the show's broadcast slot was kept.
pub const CURSOR_SCHEMA: u32 = 6;

/// Beside the lists in a cursor's `list_ids`: every id of the titles the provider
/// holds as watching, watched, on hold or dropped. "Plan to watch" sent for one
/// would move it back, and a delta names each only once, so it is remembered.
const ELSEWHERE: &str = "elsewhere";

/// Also there: the list changes the provider refused for good (`+watchlist:tt1`),
/// or each would be asked again on every tick.
const REFUSED: &str = "refused";

/// What one import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub watched: usize,
    pub positions: usize,
    /// Provider items this build cannot use (no IMDb id, a show-level fact).
    pub skipped: usize,
    /// Titles the provider knows and the library does not: they arrive as greyed
    /// placeholders, and the count is here so a screen can say how many.
    pub no_local: usize,
    /// Things left alone on purpose: unwatched markers, finished records, a
    /// pending push, our own echo, a local position newer than the pull.
    pub blocked: usize,
    /// Watches the history did not have: what the other trackers are owed.
    pub learned: usize,
    /// The change query said nothing moved: no pull, no writes.
    pub unchanged: bool,
    /// List membership applied here: added, removed, and what a local change
    /// still owes the providers (`lists_push`, the send side).
    pub lists_added: usize,
    pub lists_removed: usize,
    pub lists_push: usize,
    /// What a tracker took during this run. A change that was not taken stays owed
    /// and is derived again by the next tick, so there is no second outbox.
    pub lists_delivered: usize,
    /// The list changes this pull derived and still owes: delivered by [`run`].
    #[doc(hidden)]
    pub pushes: Vec<ListChange>,
}

impl Report {
    /// Whether the import put anything into the files.
    pub fn wrote(&self) -> bool {
        self.watched + self.positions > 0
    }
}

/// How often an automatic pull runs while the app is open. One change-query
/// request when nothing moved, so a day costs at most 96 — inside the free plan's
/// 500 and leaving room for writes.
pub const INTERVAL: chrono::Duration = chrono::Duration::minutes(15);

/// Waits after consecutive failures, in minutes.
const BACKOFF_MINUTES: [i64; 4] = [1, 5, 30, 60];

/// The pullers this build ships, in registry order.
pub fn providers() -> &'static [&'static dyn WatchSync] {
    static SIMKL: SimklPull = SimklPull;
    static ANILIST: AnilistPull = AnilistPull;
    static MAL: MalPull = MalPull;
    // Simkl stays first: `run_simkl` is `providers()[0]`. The anime pulls are
    // listed always and run only when the person turned them on (`enabled`) and
    // are signed in: a pull without a session says so and nothing is read.
    static ALL: [&'static dyn WatchSync; 3] = [&SIMKL, &ANILIST, &MAL];
    &ALL
}

/// Runs one import for Simkl with the app's own transport and credentials.
pub fn run_simkl(app: &AppPaths) -> Result<Report> {
    run(app, providers()[0], true)
}

/// [`run_simkl`] for any provider, with the app's own transport and credentials.
/// `pressed`: a person asked, not the timer.
pub fn run(app: &AppPaths, sync: &dyn WatchSync, pressed: bool) -> Result<Report> {
    // The baseline may carry episode rows: a larger ceiling than the 1 MiB default.
    let http = UreqTransport::with_limits(Duration::from_secs(60), 64 << 20);
    let credentials = StoreCredentials::new(app);
    let ctx = Ctx { http: &http, credentials: &credentials };
    let mut report = match run_with(app, sync, &ctx) {
        // A stored token can be refused before its stamp says it ran out (a
        // session revoked elsewhere, a clock out of step). Replace it once, then
        // ask again instead of failing with a 401 nobody can explain.
        Err(error) if http_status(&error) == Some(401) => {
            if !sync.reauthenticate(&ctx).with_context(|| format!("{}: replacing the refused session", sync.id()))? {
                return Err(error);
            }
            log::info!("{}: the session was refused; refreshed it and asking once more", sync.id());
            run_with(app, sync, &ctx)?
        }
        result => result?,
    };
    // One service's news is the others' too.
    if report.learned > 0 {
        trackers::share(app, sync.id());
    }
    // The list changes the reconciliation derived, delivered here rather than in
    // an outbox: a failure stays owed (the ledger still says `in`/`out`) and the
    // next tick derives it again.
    let tracker = sync.id();
    let owed = std::mem::take(&mut report.pushes);
    let asked = owed.len();
    let told = trackers::deliver_lists(app, tracker, owed, pressed);
    if told.len() < asked {
        log::info!("{tracker}: {} list changes stay owed", asked - told.len());
    }
    let mut refused: Vec<String> = Vec::new();
    for (change, delivery) in told {
        match delivery {
            Delivery::Delivered => report.lists_delivered += 1,
            Delivery::Retry { reason, .. } => log::warn!("{tracker} list change: {reason}"),
            Delivery::Unmatched(reason) => {
                log::info!("{tracker} list change: {reason}");
                refused.extend(names(&change.title, &Bridge::default()).iter().map(|name| refusal(&change.list, change.member, name)));
            }
        }
    }
    if !refused.is_empty() {
        cursor::update(app, tracker, |cursor| {
            cursor.list_ids.entry(REFUSED.to_owned()).or_default().extend(refused);
            Ok(())
        })?;
    }
    Ok(report)
}

/// Whether a provider's next automatic pull is due.
pub fn due(cursor: &cursor::Cursor, now: DateTime<Utc>) -> bool {
    cursor.next_at.is_none_or(|at| at <= now)
}

/// How long to wait after `attempts` consecutive failures.
pub fn backoff(attempts: u32) -> chrono::Duration {
    let index = usize::try_from(attempts.saturating_sub(1)).unwrap_or(usize::MAX).min(BACKOFF_MINUTES.len() - 1);
    chrono::Duration::minutes(BACKOFF_MINUTES[index])
}

/// The schedule and the row's sentence, after one attempt.
pub fn record_result(cursor: &mut cursor::Cursor, result: &Result<Report>, now: DateTime<Utc>) {
    match result {
        Ok(report) => {
            cursor.attempts = 0;
            cursor.next_at = Some(now + INTERVAL);
            cursor.last = Some(cursor::LastImport {
                at: now,
                watched: report.watched,
                positions: report.positions,
                unchanged: report.unchanged,
                skipped: report.skipped,
                placeholders: report.no_local,
                error: None,
            });
        }
        Err(error) => {
            cursor.attempts = cursor.attempts.saturating_add(1);
            cursor.next_at = Some(now + backoff(cursor.attempts));
            cursor.last = Some(cursor::LastImport {
                at: now,
                watched: 0,
                positions: 0,
                unchanged: false,
                skipped: 0,
                placeholders: 0,
                error: Some(format!("{error:#}")),
            });
        }
    }
}

/// How a puller is called on a screen.
pub fn name(id: &str) -> &'static str {
    providers().iter().find(|sync| sync.id() == id).map(|sync| sync.name()).unwrap_or("Provider")
}

/// The pullers the person turned on.
pub fn enabled(app: &AppPaths) -> Vec<&'static str> {
    let ids = heronite_watch_state::settings::read(app).import_providers;
    providers().iter().filter(|sync| ids.iter().any(|id| id == sync.id())).map(|sync| sync.id()).collect()
}

/// Turns one provider's automatic pull on or off.
pub fn set_enabled(app: &AppPaths, provider: &str, on: bool) -> Result<()> {
    if on {
        // On means "bring what happened", not "resume where a previous pull
        // stopped": the whole history is fetched once, then the schedule keeps its
        // deltas. It is also the fix for anything a past pull got wrong.
        cursor::reset_baseline(app, provider)?;
    }
    heronite_watch_state::settings::update(app, |settings| {
        settings.import_providers.retain(|id| id != provider);
        if on {
            settings.import_providers.push(provider.to_owned());
        }
    })?;
    log::info!("{provider}: import {} (the next pull fetches the whole history)", if on { "on" } else { "off" });
    Ok(())
}

/// What the last pull did, for the settings row.
pub fn status(app: &AppPaths, provider: &str) -> Option<cursor::LastImport> {
    cursor::read(app, provider).last
}

/// Every enabled provider whose pull is due, run once. Called from the app on a
/// timer, on opening Watch, and after a playback: never from a background service.
pub fn tick(app: &AppPaths) -> Vec<(&'static str, Result<Report>)> {
    take_turn(app, Kind::Import)
}

/// The pull a **local change** asks for — the person pressed a shelf flag, so a
/// configured tracker is owed the decision just written to the ledger.
///
/// The schedule is ignored: the change is news now, not in fifteen minutes. The
/// pull is the same one the timer runs — it derives what is owed from the ledger
/// and delivers it, so there is still no second outbox. A burst of presses costs
/// two pulls at most: the one running, and one waiting that reads them all.
pub fn tick_now(app: &AppPaths) -> Vec<(&'static str, Result<Report>)> {
    take_turn(app, Kind::Press)
}

/// Runs the due pulls once no other sync runs; nothing when one of the same kind
/// already waits, because it will read what this one came for.
fn take_turn(app: &AppPaths, kind: Kind) -> Vec<(&'static str, Result<Report>)> {
    let Some(_turn) = crate::turn::take(app, kind) else {
        log::debug!("import: a pull is already waiting; this one rides with it");
        return Vec::new();
    };
    run_tick_with(app, providers(), matches!(kind, Kind::Press))
}

/// The pullers it is given, so the schedule is testable without the network.
/// `force` skips the schedule, nothing else.
fn run_tick_with(app: &AppPaths, sources: &[&dyn WatchSync], force: bool) -> Vec<(&'static str, Result<Report>)> {
    let enabled = heronite_watch_state::settings::read(app).import_providers;
    let mut ran = Vec::new();
    for sync in sources {
        if !enabled.iter().any(|id| id == sync.id()) {
            continue;
        }
        let stored = cursor::read(app, sync.id());
        if !force && !due(&stored, Utc::now()) {
            // A tick that decides not to ask says so: "no logs" must never be the
            // same trace as "the schedule was silent about skipping".
            match stored.next_at {
                Some(at) => log::info!("{}: not due yet, next pull at {}", sync.id(), at.to_rfc3339()),
                None => log::info!("{}: not due yet", sync.id()),
            }
            continue;
        }
        log::info!("{}: pulling now", sync.id());
        let result = run(app, *sync, force);
        if let Err(error) = &result {
            log::warn!("{}: the pull failed: {error:#}", sync.id());
        }
        let now = Utc::now();
        // The schedule is kept even when the pull failed: a failure is a schedule
        // fact, not a reason to hammer the provider.
        let _ = cursor::update(app, sync.id(), |cursor| {
            record_result(cursor, &result, now);
            Ok(())
        });
        ran.push((sync.id(), result));
    }
    ran
}

/// [`run_simkl`] with an injected provider and transport, for tests.
pub fn run_with(app: &AppPaths, sync: &dyn WatchSync, ctx: &Ctx<'_>) -> Result<Report> {
    let provider = sync.id();
    let stored = cursor::read(app, provider);
    let now = sync.snapshot(ctx)?;
    let stale = stored.schema < CURSOR_SCHEMA;
    if stale && !stored.snapshot.is_null() {
        log::info!("{provider}: the saved cursor predates this build's pull; fetching the whole history once");
    }
    let mut since = (!stale && !stored.snapshot.is_null()).then(|| stored.snapshot.clone());
    // The shelf entry left with the press, and the cursor keeps ids only: the
    // provider's own row is what names the title to take off its list.
    if since.is_some() && owes_removal(app, provider, &stored.list_ids) {
        log::info!("{provider}: a title taken off a list here is still on it there; asking for the whole lists");
        since = None;
    }

    match since.as_ref() {
        Some(stamp) => {
            log::info!("{provider}: pulling changes since {}", stamp.get("all").and_then(|all| all.as_str()).unwrap_or("the last pull"))
        }
        None => log::info!("{provider}: pulling the whole history (a baseline)"),
    }

    if let Some(since) = since.as_ref() {
        if sync.unchanged(since, &now) {
            log::info!("{provider}: nothing moved since the last pull; not fetching anything");
            // The cheap path: one request, and the pull did not even run. What
            // moved **here** is still owed there: an answer about nothing.
            let (report, seen) = apply_with(app, provider, &Pulled::default(), stored.last_pull_at, &stored.list_ids, None)?;
            cursor::update(app, provider, |cursor| {
                cursor.list_ids = seen;
                cursor.last_pull_at = Some(Utc::now());
                Ok(())
            })?;
            return Ok(Report { unchanged: true, ..report });
        }
    }

    let pulled = sync.pull(ctx, since.as_ref(), &now)?;
    let (report, seen) = apply_with(app, provider, &pulled, stored.last_pull_at, &stored.list_ids, Some(ctx.http))?;
    log::info!(
        "{provider} pull: {} watched, {} positions, {} skipped, {} added to a list, {} removed, {} list changes to send",
        report.watched,
        report.positions,
        report.skipped,
        report.lists_added,
        report.lists_removed,
        report.lists_push
    );
    // Last, and only now: a failed apply leaves the cursor where it was, so the
    // next run asks for the same window again.
    cursor::update(app, provider, |cursor| {
        cursor.schema = CURSOR_SCHEMA;
        cursor.snapshot = now;
        // What the lists hold *now*: the base the next removal is found against.
        cursor.list_ids = seen;
        cursor.last_pull_at = Some(Utc::now());
        Ok(())
    })?;
    Ok(report)
}

/// Whether the person took something off a list that this provider still holds.
fn owes_removal(app: &AppPaths, provider: &str, last_seen: &BTreeMap<String, Vec<String>>) -> bool {
    let library = heronite_watch_state::personal::read(app);
    let refused = last_seen.get(REFUSED).cloned().unwrap_or_default();
    [WATCHLIST, FAVOURITES].into_iter().filter(|kind| !(anime_only(provider) && *kind == FAVOURITES)).any(|kind| {
        last_seen
            .get(kind)
            .into_iter()
            .flatten()
            .any(|id| library.local_membership(kind, id) == Some(Membership::Out) && !refused.contains(&refusal(kind, false, id)))
    })
}

/// How a refused list change is remembered.
fn refusal(kind: &str, member: bool, name: &str) -> String {
    format!("{}{kind}:{name}", if member { '+' } else { '-' })
}

/// Every id a title goes by, completed with what the import has learned.
fn names(title: &TrackedTitle, bridge: &Bridge) -> Vec<String> {
    let anime = title.anime.iter().flat_map(|ids| Bridge::spaces(&bridge.enrich(ids)));
    title.imdb.iter().cloned().chain(anime).collect()
}

/// [`names`] of a title known by its local key alone.
fn names_of_key(key: &str, bridge: &Bridge) -> Vec<String> {
    let mut all = vec![key.to_owned()];
    all.extend(AnimeIds::of_id(key).iter().flat_map(|ids| Bridge::spaces(&bridge.enrich(ids))));
    all
}

/// The provider was just told this title is not watched: it no longer counts as
/// held under another status there.
pub(crate) fn no_longer_elsewhere(app: &AppPaths, provider: &str, title: &TrackedTitle) {
    let gone = names(title, &Bridge::default());
    let held = |cursor: &cursor::Cursor| cursor.list_ids.get(ELSEWHERE).is_some_and(|ids| ids.iter().any(|id| gone.contains(id)));
    if !held(&cursor::read(app, provider)) {
        return;
    }
    let kept = cursor::update(app, provider, |cursor| {
        if let Some(ids) = cursor.list_ids.get_mut(ELSEWHERE) {
            ids.retain(|id| !gone.contains(id));
        }
        Ok(())
    });
    if let Err(error) = kept {
        log::warn!("{provider}: {error:#}");
    }
}

/// [`apply_with`] without a network: what a test of the merge rules needs.
#[cfg(test)]
fn apply(
    app: &AppPaths,
    provider: &str,
    pulled: &Pulled,
    last_pull_at: Option<DateTime<Utc>>,
    last_seen: &BTreeMap<String, Vec<String>>,
) -> Result<(Report, BTreeMap<String, Vec<String>>)> {
    apply_with(app, provider, pulled, last_pull_at, last_seen, None)
}

/// Writes what the pull brought into `movies.json` and `watch-personal.json`,
/// with provenance, and says what each list holds now. `http` is only used to
/// ask ARM which anime a row is when no local one shares an id with it.
fn apply_with(
    app: &AppPaths,
    provider: &str,
    pulled: &Pulled,
    last_pull_at: Option<DateTime<Utc>>,
    last_seen: &BTreeMap<String, Vec<String>>,
    http: Option<&dyn Transport>,
) -> Result<(Report, BTreeMap<String, Vec<String>>)> {
    let now = Utc::now();
    let bridge = Bridge::prepare(app, pulled, http);
    let mut report = Report { skipped: pulled.skipped, ..Report::default() };

    // The guards read the outbox, which is a different file: settled before the
    // movies lock is taken, and read once.
    let outbox = tracking::read(app);
    let mut watches: Vec<&RemoteWatch> = Vec::new();
    for watch in &pulled.watches {
        // "Watched" passes even while a push for the title waits: a delta names it
        // once, and it only ever confirms or completes what is here. Not when the
        // waiting push is the person saying it is *not* watched, nor when it is our
        // own "watched" coming back.
        if answered_here(&outbox, &watch.title, &watch.view) {
            report.blocked += 1;
        } else {
            watches.push(watch);
        }
    }
    let mut positions: Vec<&RemotePosition> = Vec::new();
    for position in &pulled.positions {
        if blocked(&outbox, &position.title, &position.view) {
            report.blocked += 1;
        } else {
            positions.push(position);
        }
    }
    let (added, removed, pushes, seen) = apply_lists(app, provider, pulled, last_seen, now, &bridge)?;
    report.lists_added = added;
    report.lists_removed = removed;
    report.lists_push = pushes.len();
    report.pushes = pushes;

    if watches.is_empty() && positions.is_empty() && pulled.standings.is_empty() {
        return Ok((report, seen));
    }

    let mut watched = 0usize;
    let mut placed = 0usize;
    let mut held = 0usize;
    // Titles the library does not have, and titles it just gained: written after
    // the movies lock is released (a different file).
    let mut missing: Vec<(String, String, String, Option<String>)> = Vec::new();
    let mut present: Vec<(String, String)> = Vec::new();
    // A pull is a playback this machine missed. Each watched title also becomes a
    // session, so the recap and anything else reading sessions sees it like a watch
    // made here.
    let mut notes = Notes::new(provider);

    store::update_movies(app, |movies| {
        // What is settled here under any id: an anime the media provider played by
        // its IMDb id is not news under its AniList one.
        let settled = crate::progress::settled(movies, bridge.set.as_deref());
        for watch in &watches {
            let local = |ids: &AnimeIds| local_match(&bridge, ids, movies.progress.iter().map(|r| r.id.as_str()));
            let Some((key, view)) = watch_key(&watch.title, &watch.view, &bridge, local) else { continue };
            let imdb = key.as_str();
            let anime = is_anime_key(imdb);
            let (kind, view) = view_of(&view);
            if anime && find(movies, imdb).is_none() {
                match settled.get(&canon(bridge.set.as_deref(), imdb, slot(&view))) {
                    Some(true) => {
                        notes.note(watch, imdb, &view, now);
                        held += 1;
                        continue;
                    }
                    Some(false) => {
                        held += 1;
                        continue;
                    }
                    None => {}
                }
            }
            let Some(record) = find(movies, imdb) else {
                // The library does not have this title, but the watch is still a
                // fact: a placeholder draws the title, and an episode record is what
                // makes its episodes read as watched when the page opens. Without
                // it a whole imported series was invisible.
                //
                // An anime has no placeholder to wait for: its id is the one the
                // Anime tab opens (`anilist:21`), so the record **is** the title —
                // that is what lets Continue and the shelf show it and a click open it.
                // A film's record is what ticks it in a catalogue.
                if !anime {
                    log::info!("{provider}: {} has no record here yet; kept as a placeholder too", watch.title.title);
                    missing.push((imdb.to_owned(), kind, watch.title.title.clone(), watch.title.year.clone()));
                }
                if view == TrackedView::Movie {
                    let mut record = MovieProgress {
                        provider: media_provider(),
                        id: imdb.to_owned(),
                        imdb: (!anime).then(|| imdb.to_owned()),
                        ..MovieProgress::default()
                    };
                    record.finished = true;
                    stamp(&mut record, provider, now, watch.at);
                    log::info!("{provider}: {} watched (its first record here)", watch.title.title);
                    movies.progress.push(record);
                    notes.note(watch, imdb, &view, now);
                    watched += 1;
                } else if let TrackedView::Episode { season, number } = view {
                    let mut record = MovieProgress {
                        provider: media_provider(),
                        id: imdb.to_owned(),
                        imdb: (!anime).then(|| imdb.to_owned()),
                        updated_at: now,
                        ..MovieProgress::default()
                    };
                    record.episodes.insert(
                        episode_key(imdb, season, number),
                        EpisodeProgress {
                            season: Some(season),
                            number: Some(number),
                            finished: true,
                            updated_at: now,
                            origin: Origin::Imported,
                            imported_from: Some(provider.to_owned()),
                            imported_at: Some(now),
                            remote_updated_at: watch.at,
                            ..EpisodeProgress::default()
                        },
                    );
                    log::info!("{provider}: {} S{season}E{number} watched (its first record here)", watch.title.title);
                    movies.progress.push(record);
                    notes.note(watch, imdb, &view, now);
                    watched += 1;
                }
                continue;
            };
            if !anime {
                if import_only(record) {
                    missing.push((imdb.to_owned(), kind, watch.title.title.clone(), watch.title.year.clone()));
                } else {
                    present.push((imdb.to_owned(), kind));
                }
            }
            // A title marked "not watched" here stays that way: the person said so.
            if record.unwatched {
                log::info!("{provider}: {} left alone (marked not watched here)", watch.title.title);
                held += 1;
                continue;
            }
            match view {
                TrackedView::Movie => {
                    if record.finished {
                        log::info!("{provider}: {} left alone (already watched here)", watch.title.title);
                        notes.note(watch, imdb, &view, now);
                        held += 1;
                        continue;
                    }
                    record.finished = true;
                    stamp(record, provider, now, watch.at);
                    log::info!("{provider}: {} watched", watch.title.title);
                    notes.note(watch, imdb, &view, now);
                    watched += 1;
                }
                TrackedView::Episode { season, number } => {
                    // A series keeps one record per episode. Playback keys them by
                    // the provider's episode id, so an entry is matched by its own
                    // season and number before a new one is made.
                    let key = record
                        .episodes
                        .iter()
                        .find(|(_, episode)| episode.season == Some(season) && episode.number == Some(number))
                        .map(|(key, _)| key.clone())
                        // The same shape every other writer uses (`tt1:1:2`), so a
                        // later local play of this episode finds this entry instead
                        // of adding a second one.
                        .unwrap_or_else(|| episode_key(imdb, season, number));
                    let episode = record.episodes.entry(key).or_default();
                    if episode.unwatched || episode.finished {
                        if episode.finished && !episode.unwatched {
                            notes.note(watch, imdb, &view, now);
                        }
                        held += 1;
                        continue;
                    }
                    episode.season = Some(season);
                    episode.number = Some(number);
                    episode.finished = true;
                    // Ours, like the film path: when this machine learned it. The
                    // provider's own clock lives in `remote_updated_at`.
                    episode.updated_at = now;
                    episode.origin = Origin::Imported;
                    episode.imported_from = Some(provider.to_owned());
                    episode.imported_at = Some(now);
                    episode.remote_updated_at = watch.at;
                    log::info!("{provider}: {} S{season}E{number} watched", watch.title.title);
                    notes.note(watch, imdb, &view, now);
                    watched += 1;
                }
            }
        }
        for position in &positions {
            let Some(key) =
                key_of(&position.title, &bridge, |ids| local_match(&bridge, ids, movies.progress.iter().map(|r| r.id.as_str())))
            else {
                continue;
            };
            let imdb = key.as_str();
            let anime = is_anime_key(imdb);
            let (kind, _) = view_of(&position.view);
            let Some(record) = find(movies, imdb) else {
                // No anime is waiting as a placeholder: with no record there is no
                // length to place a percentage on either.
                if !anime {
                    missing.push((imdb.to_owned(), kind, position.title.title.clone(), position.title.year.clone()));
                }
                continue;
            };
            if !anime && !import_only(record) {
                present.push((imdb.to_owned(), kind));
            }
            if let TrackedView::Episode { season, number } = position.view {
                if place_episode(record, provider, season, number, position, last_pull_at, now) {
                    placed += 1;
                } else {
                    held += 1;
                }
                continue;
            }
            if record.finished || record.unwatched || record.duration_ms == 0 {
                held += 1;
                continue;
            }
            // A position set here since the last pull is the person's, not the
            // provider's.
            if record.origin == Origin::Local && last_pull_at.is_some_and(|last| record.updated_at > last) {
                held += 1;
                continue;
            }
            record.finished = position.percent >= 80.0;
            record.position_ms = position_at(record.duration_ms, position.percent);
            stamp(record, provider, now, position.at);
            placed += 1;
        }
        keep_standings(movies, provider, pulled, &bridge, now);
        Ok(())
    })?;

    // A title no source here has becomes a library entry of its own: it appears
    // where titles appear, greyed, and leaves when the library gains it.
    match notes.keep(app, bridge.set.as_deref()) {
        Ok(learned) => report.learned = learned,
        Err(error) => log::warn!("import: keeping the sessions of what was imported: {error:#}"),
    }
    let found = missing
        .into_iter()
        .map(|(imdb, kind, title, year)| Placeholder { imdb, kind, title, year, provider: provider.to_owned(), first_seen: Some(now) })
        .collect();
    report.no_local = placeholders::apply(app, found, &present)?;

    report.watched = watched;
    report.positions = placed;
    report.blocked += held;
    Ok((report, seen))
}

/// Reconciles each list against the ledger with the three-way table
/// (`docs/WATCH-SYNC-RULES.md`): the local decision, what the last tick saw the
/// provider holding, and what it holds now. Absence alone never removes.
///
/// Two facts gate the table: the local side is the person's **intent**
/// (`PersonalLibrary::local_membership`), so a row a pull wrote never votes for
/// them; and a **delta** answer (`Pulled::lists` = `ListAnswer::Delta`) says nothing
/// about the titles it left out, so it can add a title to a list but never remove
/// one. A whole answer — a baseline, or the pull a moved list asks for — is what
/// finds a removal there.
fn apply_lists(
    app: &AppPaths,
    provider: &str,
    pulled: &Pulled,
    last_seen: &BTreeMap<String, Vec<String>>,
    now: DateTime<Utc>,
    bridge: &Bridge,
) -> Result<(usize, usize, Vec<ListChange>, BTreeMap<String, Vec<String>>)> {
    // Under the shelf's lock from the read to the write: a press meanwhile waits,
    // and is applied to what this leaves.
    heronite_watch_state::personal::update(app, |library| reconcile_lists(library, provider, pulled, last_seen, now, bridge))
}

/// [`apply_lists`] on the shelf it is given.
fn reconcile_lists(
    library: &mut PersonalLibrary,
    provider: &str,
    pulled: &Pulled,
    last_seen: &BTreeMap<String, Vec<String>>,
    now: DateTime<Utc>,
    bridge: &Bridge,
) -> (usize, usize, Vec<ListChange>, BTreeMap<String, Vec<String>>) {
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut pushes: Vec<ListChange> = Vec::new();
    let whole = pulled.lists == ListAnswer::Whole;

    // What the provider says each list holds now.
    let mut remote: BTreeMap<String, Vec<&RemoteMembership>> = BTreeMap::new();
    for membership in &pulled.memberships {
        if membership.member {
            remote.entry(membership.list.clone()).or_default().push(membership);
        }
    }
    // What it holds under another status: a whole answer names them all, a delta
    // adds to what is known, and a title planned again leaves.
    let mut elsewhere: BTreeSet<String> = pulled.elsewhere.iter().flat_map(|title| names(title, bridge)).collect();
    if !whole {
        elsewhere.extend(last_seen.get(ELSEWHERE).into_iter().flatten().cloned());
        for row in remote.get(WATCHLIST).into_iter().flatten() {
            names(&row.title, bridge).iter().for_each(|name| _ = elsewhere.remove(name));
        }
    }
    let refused: Vec<String> = last_seen.get(REFUSED).cloned().unwrap_or_default();
    // Both kinds, always: a local entry the provider has never mentioned is a
    // change to push, so the loop cannot depend on what was reported.
    let mut held_now: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for kind in [WATCHLIST, FAVOURITES] {
        // AniList and MyAnimeList never report favourites: for them the kind is
        // not theirs to reconcile, and a local favourite would be "owed" to them
        // on every tick.
        if anime_only(provider) && kind == FAVOURITES {
            continue;
        }
        // Each remote row under the id the library keeps that title by.
        let there: Vec<(String, &RemoteMembership)> = remote
            .get(kind)
            .map(|rows| {
                rows.iter()
                    .filter_map(|m| {
                        let local =
                            |ids: &AnimeIds| local_match(bridge, ids, local_items(library, kind).iter().map(|item| item.id.as_str()));
                        key_of(&m.title, bridge, local).map(|key| (key, *m))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let was: Vec<String> = last_seen.get(kind).cloned().unwrap_or_default();

        let mut now_ids: Vec<String> = there.iter().map(|(key, _)| key.clone()).collect();
        // A local entry the provider holds under another of its ids is there too
        // (two records of one anime from before the ids were matched): without
        // this each would be "absent there" and pushed on every tick.
        let row_ids: Vec<AnimeIds> =
            remote.get(kind).into_iter().flatten().filter_map(|m| m.title.anime.as_ref()).map(|ids| bridge.enrich(ids)).collect();
        for item in local_items(library, kind) {
            if let Some(own) = AnimeIds::of_id(&item.id).map(|own| bridge.enrich(&own)) {
                if row_ids.iter().any(|ids| ids.shares(&own)) {
                    now_ids.push(item.id.clone());
                }
            }
        }
        now_ids.sort();
        now_ids.dedup();

        // Everything either side knows about, plus what the local list holds (a
        // local add with nothing remote must be pushed, not dropped).
        let mut universe: BTreeSet<String> = now_ids.iter().cloned().collect();
        universe.extend(was.iter().cloned());
        for item in local_items(library, kind) {
            universe.insert(item.id.clone());
        }
        // An anime-only provider has no say about a title known by its IMDb id.
        if anime_only(provider) {
            universe.retain(|id| is_anime_key(id));
        }

        for imdb in universe {
            let local = match library.local_membership(kind, &imdb) {
                Some(Membership::In) => Local::In,
                Some(Membership::Out) => Local::Out,
                None => Local::Unset,
            };
            let seen = if was.iter().any(|id| id == &imdb) { Seen::In } else { Seen::Absent };
            let known_as = names_of_key(&imdb, bridge);
            let away = kind == WATCHLIST && known_as.iter().any(|name| elsewhere.contains(name));
            // A delta that does not name a title leaves it where it was last seen.
            let silent = !whole && seen == Seen::In && !away;
            let is = if silent || now_ids.iter().any(|id| id == &imdb) { Remote::In } else { Remote::Absent };
            let title = there.iter().find(|(key, _)| *key == imdb).map(|(_, m)| m.title.clone());

            let decision = |state: Membership| ListDecision {
                state,
                changed_at: now,
                origin: Origin::Imported,
                imported_from: Some(provider.to_owned()),
            };
            let action = reconcile(local, seen, is);
            // A delta left this title out: it was not reported, which is not the
            // same as "not there". Only a whole answer may remove here.
            if !whole && matches!(action, Action::RemoveLocal) {
                continue;
            }
            match action {
                Action::AddLocal => {
                    let Some(title) = title else { continue };
                    // The kind decides which shelf: a series from the provider's
                    // favourites is a favourite here, not a watchlist entry.
                    match kind {
                        FAVOURITES => library.add_favourite(&list_item(&title, &imdb)),
                        _ => library.add_watchlist(&list_item(&title, &imdb)),
                    };
                    library.decide(kind, "", &imdb, decision(Membership::In));
                    added += 1;
                }
                Action::RemoveLocal => {
                    // By id: the entry a sync removes may have been kept with
                    // another kind or no provider at all.
                    if library.remove_any(kind, &imdb) {
                        removed += 1;
                    }
                    library.decide(kind, "", &imdb, decision(Membership::Out));
                }
                // A local decision the provider has not been told about yet.
                Action::PushAdd | Action::PushRemove => {
                    let member = matches!(action, Action::PushAdd);
                    // Watching or watched there: "plan to watch" would take that back.
                    if member && away {
                        continue;
                    }
                    if known_as.iter().any(|name| refused.contains(&refusal(kind, member, name))) {
                        continue;
                    }
                    let target = title.clone().or_else(|| local_tracked(library, kind, &imdb, bridge));
                    if let Some(target) = target {
                        pushes.push(ListChange { title: target, list: kind.to_owned(), member });
                    }
                }
                // Both moved: the local state wins on both sides.
                Action::Conflict | Action::None => {}
            }
        }
        // What this tick can say the provider holds: a whole answer is the list;
        // a delta is the rows it named, and everything the last tick saw that it
        // was silent about. Narrowing `seen` to a delta would make the next tick
        // read the titles it left out as removed.
        let mut held: BTreeSet<String> = now_ids.iter().cloned().collect();
        if !whole {
            let gone = |id: &&String| kind == WATCHLIST && names_of_key(id, bridge).iter().any(|name| elsewhere.contains(name));
            held.extend(was.iter().filter(|id| !gone(id)).cloned());
        }
        held_now.insert(kind.to_owned(), held.into_iter().collect());
    }

    held_now.insert(ELSEWHERE.to_owned(), elsewhere.into_iter().collect());
    if !refused.is_empty() {
        held_now.insert(REFUSED.to_owned(), refused);
    }
    (added, removed, pushes, held_now)
}

/// The id the media provider uses: a record or session written here belongs to it,
/// exactly as if the title had been played in this app.
fn media_provider() -> String {
    crate::registry::providers().first().map(|provider| provider.id().to_owned()).unwrap_or_default()
}

/// The id a title's local records and shelf entries are kept under. An anime
/// the library already holds under **any** of its ids keeps that key (`local`
/// finds it by sharing an id, not by the same string), ahead of its IMDb id: one
/// anime is one record, whichever service reported it. Otherwise its IMDb id when
/// it has one, else the anime id the Anime tab keys it by — `anilist:21`, else
/// `kitsu:12`, else `mal:21`. An AniDB id alone names nothing the Anime tab can
/// open: `None`.
fn key_of(title: &TrackedTitle, bridge: &Bridge, local: impl Fn(&AnimeIds) -> Option<String>) -> Option<String> {
    let ids = title.anime.as_ref().map(|ids| bridge.enrich(ids)).filter(|ids| !ids.is_empty());
    if let Some(key) = ids.as_ref().and_then(local) {
        return Some(key);
    }
    if let Some(imdb) = title.imdb.as_deref().map(str::trim).filter(|imdb| !imdb.is_empty()) {
        return Some(imdb.to_owned());
    }
    let ids = ids?;
    [("anilist", ids.anilist), ("kitsu", ids.kitsu), ("mal", ids.mal)]
        .into_iter()
        .find_map(|(space, id)| id.map(|id| format!("{space}:{id}")))
}

/// The id a watched fact is recorded under, and what it is there. An anime goes by
/// its own entry, which is how every anime service and the Anime tab count it: a
/// show's third season is not its first again. A record the library already has for
/// that entry keeps its id.
fn watch_key(
    title: &TrackedTitle,
    view: &TrackedView,
    bridge: &Bridge,
    local: impl Fn(&AnimeIds) -> Option<String>,
) -> Option<(String, TrackedView)> {
    let imdb = title.imdb.as_deref().map(str::trim).filter(|imdb| !imdb.is_empty());
    let ids = title.anime.as_ref().map(|ids| bridge.enrich(ids)).filter(|ids| !ids.is_empty());
    if let Some(ids) = ids.filter(|_| matches!(view, TrackedView::Movie | TrackedView::Episode { season: 1, .. })) {
        if let Some(key) = local(&ids).or_else(|| ids.anilist.map(|id| format!("anilist:{id}"))) {
            return Some((key, view.clone()));
        }
    }
    if let Some((anilist, seat)) = imdb.and_then(|imdb| bridge.set.as_ref()?.seat(imdb, view)) {
        let ids = bridge.enrich(&AnimeIds { anilist: Some(anilist), ..AnimeIds::default() });
        return Some((local(&ids).unwrap_or_else(|| format!("anilist:{anilist}")), seat));
    }
    key_of(title, bridge, |_| None).map(|key| (key, view.clone()))
}

/// The local anime key (a record's or a shelf entry's id) that names the same
/// anime as `ids`: they share an id in one database, after each is completed with
/// what the import has learned.
fn local_match<'a>(bridge: &Bridge, ids: &AnimeIds, keys: impl Iterator<Item = &'a str>) -> Option<String> {
    keys.into_iter().find(|key| AnimeIds::of_id(key).is_some_and(|own| bridge.enrich(&own).shares(ids))).map(str::to_owned)
}

/// What the import knows about how the anime databases' ids relate: every row
/// that carries two ids teaches one, and ARM answers for a row that matches
/// nothing here. Kept in the cache folder (`watch-anime-ids.json`), so deleting it
/// costs a few lookups. Never a source of truth for the library.
#[derive(Default, Serialize, Deserialize)]
struct Bridge {
    #[serde(default)]
    ids: BTreeMap<String, AnimeIds>,
    #[serde(skip)]
    dirty: bool,
    /// The published list: no request per anime, and it knows nearly all of them.
    #[serde(skip)]
    set: Option<Arc<AnimeSet>>,
    #[serde(skip)]
    known: HashMap<u64, AnimeIds>,
}

/// ARM lookups one pull may make: a first pull of a long list spreads them over
/// the next ticks, and each answer (even "unknown") is kept.
const LOOKUPS: usize = 20;

impl Bridge {
    fn path(app: &AppPaths) -> std::path::PathBuf {
        app.cache.join("watch-anime-ids.json")
    }

    /// The learned ids, plus what this pull's rows teach and what ARM adds for
    /// the rows that match no local entry. Failures only cost a lookup.
    fn prepare(app: &AppPaths, pulled: &Pulled, http: Option<&dyn Transport>) -> Self {
        let mut bridge: Bridge = heronite_data::json_store::read(&Self::path(app)).unwrap_or_default();
        let anything = !(pulled.watches.is_empty() && pulled.memberships.is_empty() && pulled.positions.is_empty());
        bridge.set = match http.filter(|_| anything) {
            Some(http) => crate::catalog::anime_set(http, app),
            None => crate::catalog::kept_anime_set(app),
        };
        bridge.known = bridge.set.as_ref().map(|set| set.by_anilist()).unwrap_or_default();
        let rows = || {
            let titles = pulled.watches.iter().map(|w| &w.title).chain(pulled.positions.iter().map(|p| &p.title));
            titles.chain(pulled.memberships.iter().map(|m| &m.title))
        };
        for ids in rows().filter_map(|title| title.anime.as_ref()) {
            bridge.learn(ids);
        }
        if let Some(http) = http {
            let mut local: Vec<String> = store::read_movies(app).progress.into_iter().map(|record| record.id).collect();
            let library = heronite_watch_state::personal::read(app);
            local.extend(library.watchlist.iter().chain(&library.favourites).map(|item| item.id.clone()));
            let mut wanted: Vec<AnimeIds> = Vec::new();
            for title in rows().filter(|title| title.imdb.is_none()) {
                let Some(ids) = title.anime.as_ref().map(|ids| bridge.enrich(ids)) else { continue };
                if ids.is_empty() || ids.anilist.is_some() || bridge.knows(&ids) || wanted.contains(&ids) {
                    continue;
                }
                if local_match(&bridge, &ids, local.iter().map(String::as_str)).is_none() {
                    wanted.push(ids);
                }
            }
            bridge.resolve(http, wanted);
        }
        if bridge.dirty {
            if let Err(error) = heronite_data::json_store::write(&Self::path(app), &bridge) {
                log::warn!("import: keeping the anime ids it learned: {error:#}");
            }
        }
        bridge
    }

    fn spaces(ids: &AnimeIds) -> Vec<String> {
        [("anilist", ids.anilist), ("kitsu", ids.kitsu), ("mal", ids.mal), ("anidb", ids.anidb)]
            .into_iter()
            .filter_map(|(space, id)| id.map(|id| format!("{space}:{id}")))
            .collect()
    }

    /// `ids` completed with every id learned for any of them.
    fn enrich(&self, ids: &AnimeIds) -> AnimeIds {
        let mut out = ids.clone();
        for key in Self::spaces(ids) {
            if let Some(known) = self.ids.get(&key) {
                out.fill(known);
            }
        }
        if out.anilist.is_none() {
            out.anilist = self.set.as_ref().and_then(|set| Self::spaces(&out).iter().find_map(|id| set.anilist_of(id)));
        }
        if let Some(known) = out.anilist.and_then(|id| self.known.get(&id)) {
            out.fill(known);
        }
        out
    }

    /// Whether any of these ids was learned or asked about already.
    fn knows(&self, ids: &AnimeIds) -> bool {
        Self::spaces(ids).iter().any(|key| self.ids.contains_key(key))
    }

    /// Keeps what a row with two ids or more says: they are one anime.
    fn learn(&mut self, ids: &AnimeIds) {
        if Self::spaces(ids).len() > 1 {
            let full = self.enrich(ids);
            self.keep(&full, ids);
        }
    }

    fn keep(&mut self, full: &AnimeIds, asked: &AnimeIds) {
        for key in Self::spaces(full).into_iter().chain(Self::spaces(asked)) {
            if self.ids.get(&key) != Some(full) {
                self.ids.insert(key, full.clone());
                self.dirty = true;
            }
        }
    }

    fn resolve(&mut self, http: &dyn Transport, wanted: Vec<AnimeIds>) {
        for ids in wanted.into_iter().take(LOOKUPS) {
            match heronite_watch_animeids::arm::resolve(http, &ids) {
                Ok(Some(mapping)) => self.keep(&mapping.anime, &ids),
                // ARM does not know it: remembered, so it is not asked again.
                Ok(None) => self.keep(&ids, &ids),
                Err(error) => {
                    log::warn!("import: ARM could not be asked ({error:#}); anime ids stay as the provider gave them");
                    break;
                }
            }
        }
    }
}

/// Whether a key is an anime id rather than an IMDb one.
fn is_anime_key(key: &str) -> bool {
    AnimeIds::of_id(key).is_some()
}

/// A pull of a provider that keeps anime and nothing else. It can say nothing
/// about a film or a series known by its IMDb id, so those are not its to
/// reconcile: a local entry it never holds would otherwise be "owed" to every
/// tracker on every tick.
fn anime_only(provider: &str) -> bool {
    identity::anime_only(provider)
}

/// The episode key every writer uses (`tt1:1:2`). An anime counts its episodes
/// within the entry, as the Anime tab's own ids do (`kitsu:12:5`).
pub(crate) fn episode_key(key: &str, season: u32, number: u32) -> String {
    if is_anime_key(key) {
        format!("{key}:{number}")
    } else {
        format!("{key}:{season}:{number}")
    }
}

/// The episode key every writer uses; `None` for a film.
fn video_id_of(view: &TrackedView, key: &str) -> Option<String> {
    match view {
        TrackedView::Movie => None,
        TrackedView::Episode { season, number } => Some(episode_key(key, *season, *number)),
    }
}

/// A watched fact as the session a playback would have written.
fn session_of(watch: &RemoteWatch, key: &str, view: &TrackedView, provider: &str, now: DateTime<Utc>) -> WatchSession {
    // Simkl writes a watch nobody dated as the first second of 1970.
    let dated = watch.at.filter(|at| at.year() > 1970);
    let at = dated.unwrap_or(now);
    let (season, number) = slot(view).unzip();
    let title = match slot(view) {
        None => watch.title.title.clone(),
        Some((season, number)) => format!("S{season}E{number} · {}", watch.title.title),
    };
    WatchSession {
        provider: media_provider(),
        kind: if *view == TrackedView::Movie { "movie".into() } else { "series".into() },
        id: key.to_owned(),
        video_id: video_id_of(view, key),
        season,
        number,
        name: watch.title.title.clone(),
        year: watch.title.year.clone(),
        title,
        started_at: at,
        ended_at: at,
        // Nobody counted it: what a recap goes by is the length of what was watched.
        elapsed_seconds: 0.0,
        position_from_ms: 0,
        position_to_ms: 0,
        duration_ms: watch.minutes.map_or(0, |minutes| u64::from(minutes) * 60_000),
        finished: true,
        imported_at: Some(now),
        undated: dated.is_none(),
        known_by: vec![provider.to_owned()],
    }
}

/// Dates an imported watch `at` when that is earlier than what it says, or it says
/// nothing: a service told of it later holds the day it was told. Says whether it did.
fn date_from(session: &mut WatchSession, at: DateTime<Utc>) -> bool {
    let earlier = at < session.started_at || (session.undated && session.imported_at != Some(at));
    if earlier {
        (session.started_at, session.ended_at, session.undated) = (at, at, false);
    }
    earlier
}

/// What a pull tells the history: one session per watched fact, once.
struct Notes<'a> {
    provider: &'a str,
    played: Vec<WatchSession>,
}

impl<'a> Notes<'a> {
    fn new(provider: &'a str) -> Self {
        Self { provider, played: Vec::new() }
    }

    fn note(&mut self, watch: &RemoteWatch, key: &str, view: &TrackedView, now: DateTime<Utc>) {
        self.played.push(session_of(watch, key, view, self.provider, now));
    }

    /// Adds what the history does not have, and notes on what it has that this
    /// service has it too. Returns how many it did not have.
    fn keep(&mut self, app: &AppPaths, set: Option<&AnimeSet>) -> Result<usize> {
        if anime_only(self.provider) {
            // One date for the whole entry: it is the day of the furthest episode.
            // When the others were watched nobody says.
            let mut furthest: HashMap<String, Option<u32>> = HashMap::new();
            for played in &self.played {
                let last = furthest.entry(played.id.clone()).or_default();
                *last = (*last).max(played.number);
            }
            for played in &mut self.played {
                played.undated |= furthest[&played.id] != played.number;
            }
        }
        let learned = std::cell::Cell::new(0);
        sessions::change(app, |history| {
            let (added, changed) = self.merge(history, set);
            learned.set(added);
            changed
        })?;
        Ok(learned.get())
    }

    fn merge(&self, history: &mut Vec<WatchSession>, set: Option<&AnimeSet>) -> (usize, bool) {
        let name = |session: &WatchSession| canon(set, &session.id, session.season.zip(session.number));
        let mut at: HashMap<(String, Slot), Vec<usize>> = HashMap::new();
        for (index, session) in history.iter().enumerate().filter(|(_, session)| session.finished) {
            at.entry(name(session)).or_default().push(index);
        }
        let (mut added, mut changed) = (0, false);
        let mut gone: HashSet<usize> = HashSet::new();
        for played in &self.played {
            let known = at.entry(name(played)).or_default();
            // An import from before lengths and origins were kept: this is the same
            // watch, told in full. It may have been kept more than once.
            let bare: Vec<usize> = known.iter().copied().filter(|index| history[*index].bare()).collect();
            if let Some((first, rest)) = bare.split_first() {
                gone.extend(rest);
                known.retain(|index| !rest.contains(index));
                // The date kept may be another service's, and the older one.
                let kept = bare.iter().map(|index| history[*index].started_at).filter(|at| at.year() > 1970).min();
                history[*first] = played.clone();
                if let Some(at) = kept {
                    date_from(&mut history[*first], at);
                }
                added += 1;
                changed = true;
                continue;
            }
            if known.is_empty() {
                known.push(history.len());
                history.push(played.clone());
                added += 1;
                changed = true;
                continue;
            }
            for index in known.iter() {
                let session = &mut history[*index];
                if !session.known_by.iter().any(|id| id == self.provider) {
                    session.known_by.push(self.provider.to_owned());
                    changed = true;
                }
                changed |= session.imported() && !played.undated && date_from(session, played.started_at);
                // The shorter one: a broadcast slot counts the advertisements.
                if session.imported() && played.duration_ms > 0 && (session.duration_ms == 0 || played.duration_ms < session.duration_ms) {
                    session.duration_ms = played.duration_ms;
                    changed = true;
                }
            }
        }
        let mut index = 0;
        history.retain(|_| {
            index += 1;
            !gone.contains(&(index - 1))
        });
        (added, changed)
    }
}

/// A local list entry as a tracker's title: what a push is about when the
/// provider has never mentioned it.
fn local_tracked(
    library: &heronite_watch_core::personal::PersonalLibrary,
    kind: &str,
    imdb: &str,
    bridge: &Bridge,
) -> Option<TrackedTitle> {
    local_items(library, kind).iter().find(|item| item.id == imdb).map(|item| {
        // An anime entry is named by its anime id, never passed off as an IMDb
        // one, and by every other id the import has learned for it.
        let anime = AnimeIds::of_id(&item.id).map(|ids| bridge.enrich(&ids));
        TrackedTitle {
            imdb: anime.is_none().then(|| item.id.clone()),
            kind: item.kind.clone(),
            title: item.name.clone(),
            year: item.release.clone(),
            anime,
        }
    })
}

/// The items a local list holds.
fn local_items<'a>(library: &'a heronite_watch_core::personal::PersonalLibrary, kind: &str) -> &'a [ShelfTitle] {
    match kind {
        FAVOURITES => &library.favourites,
        _ => &library.watchlist,
    }
}

/// A list entry for a title we may not have: the snapshot the shelf keeps, under
/// `id` (see [`key_of`]). An anime belongs to the media provider like any title
/// the Anime tab shows, so the shelf can open it; an IMDb one stays unowned.
fn list_item(title: &TrackedTitle, id: &str) -> ShelfTitle {
    ShelfTitle {
        id: id.to_owned(),
        kind: if title.kind == "series" { "series".into() } else { "movie".into() },
        name: title.title.clone(),
        release: title.year.clone(),
        provider: if is_anime_key(id) { media_provider() } else { String::new() },
        ..ShelfTitle::default()
    }
}

/// The library kind and the view a remote fact carries.
fn view_of(view: &TrackedView) -> (String, TrackedView) {
    let kind = match view {
        TrackedView::Movie => "movie",
        TrackedView::Episode { .. } => "series",
    };
    (kind.to_owned(), view.clone())
}

/// Whether the outbox or the echo window says "leave this title alone".
fn blocked(outbox: &tracking::TrackingFile, title: &TrackedTitle, view: &TrackedView) -> bool {
    let now = Utc::now();
    tracking::pending_for(outbox, title, view, now) || tracking::pushed_within(outbox, title, view, ECHO, now)
}

/// Whether a "watched" for this is already settled here: the outbox still owes
/// somebody "not watched", or it is what we sent a moment ago.
fn answered_here(outbox: &tracking::TrackingFile, title: &TrackedTitle, view: &TrackedView) -> bool {
    let now = Utc::now();
    let ours = |sent: &tracking::PushedRecord| {
        sent.watched
            && sent.view == *view
            && now.signed_duration_since(sent.delivered_at) < ECHO
            && tracking::same_title(&sent.title, title)
    };
    outbox.pushed.iter().any(ours)
        || outbox.events.iter().any(|queued| {
            queued.event.watch == TrackedWatch::Unwatched && queued.event.view == *view && tracking::same_title(&queued.event.title, title)
        })
}

/// Whether a record says no more than an import wrote. The title is then still one
/// nothing here plays, and keeps its placeholder: the record alone draws nothing.
fn import_only(record: &MovieProgress) -> bool {
    let imported = if record.episodes.is_empty() {
        record.origin == Origin::Imported
    } else {
        record.episodes.values().all(|episode| episode.origin == Origin::Imported)
    };
    imported && record.duration_ms == 0 && record.position_ms == 0
}

/// The record a remote fact is about: the local one carrying the same IMDb id.
fn find<'a>(movies: &'a mut heronite_watch_state::store::MoviesFile, imdb: &str) -> Option<&'a mut MovieProgress> {
    // By the id **or** the imdb: a record written by playback carries the provider's
    // id and may leave `imdb` empty, and matching only the imdb made the import write
    // a second record for a title this machine already knew.
    movies.progress.iter_mut().find(|record| record.id == imdb || record.imdb.as_deref() == Some(imdb))
}

/// A percentage of a length, in milliseconds.
fn position_at(duration_ms: u64, percent: f64) -> u64 {
    (duration_ms as f64 * percent.clamp(0.0, 100.0) / 100.0).round() as u64
}

/// Places a position in the episode it is about, never in the show: the show's own
/// position is another episode's, and at 80 % it would mark the whole series
/// watched. `false` when it is left alone: the episode is not known here (there is
/// no length to measure on), is watched or un-marked, or moved here since the last
/// pull.
fn place_episode(
    record: &mut MovieProgress,
    provider: &str,
    season: u32,
    number: u32,
    position: &RemotePosition,
    last_pull_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    let found = record.episodes.iter_mut().find(|(_, episode)| episode.season == Some(season) && episode.number == Some(number));
    let Some((key, episode)) = found else { return false };
    let moved_here = episode.origin == Origin::Local && last_pull_at.is_some_and(|last| episode.updated_at > last);
    if record.unwatched || episode.finished || episode.unwatched || episode.duration_ms == 0 || moved_here {
        return false;
    }
    episode.finished = position.percent >= 80.0;
    episode.position_ms = position_at(episode.duration_ms, position.percent);
    episode.updated_at = now;
    episode.origin = Origin::Imported;
    episode.imported_from = Some(provider.to_owned());
    episode.imported_at = Some(now);
    episode.remote_updated_at = position.at;
    // The show follows only when this is the last thing watched of it.
    if position.at.is_some_and(|at| at > record.updated_at) {
        let (key, position_ms, duration_ms) = (key.clone(), episode.position_ms, episode.duration_ms);
        record.video_id = Some(key);
        record.position_ms = position_ms;
        record.duration_ms = duration_ms;
        stamp(record, provider, now, position.at);
    }
    true
}

/// Keeps where the provider files each series this machine has a record of. A
/// series with no record was never watched, so there is nothing to file.
///
/// A fact keeps its date until the provider says something else: the date is what
/// tells which of two trackers changed its mind last.
fn keep_standings(
    movies: &mut heronite_watch_state::store::MoviesFile,
    provider: &str,
    pulled: &Pulled,
    bridge: &Bridge,
    now: DateTime<Utc>,
) {
    let mut named = HashSet::new();
    for remote in &pulled.standings {
        let local = |ids: &AnimeIds| local_match(bridge, ids, movies.progress.iter().map(|record| record.id.as_str()));
        let Some(key) = key_of(&remote.title, bridge, local) else { continue };
        let Some(record) = find(movies, &key) else { continue };
        named.insert(record.id.clone());
        match remote.standing {
            Some(standing) if record.standings.get(provider).is_none_or(|known| known.standing != standing) => {
                record.standings.insert(provider.to_owned(), StandingFact { standing, since: now });
            }
            Some(_) => {}
            None => {
                record.standings.remove(provider);
            }
        }
    }
    // Only a whole answer says that a series left the provider's lists.
    if pulled.lists == ListAnswer::Whole {
        for record in movies.progress.iter_mut().filter(|record| !named.contains(&record.id)) {
            record.standings.remove(provider);
        }
    }
}

/// Who wrote it, and when: provenance, never a change of behaviour.
fn stamp(record: &mut MovieProgress, provider: &str, now: DateTime<Utc>, remote: Option<DateTime<Utc>>) {
    record.origin = Origin::Imported;
    record.imported_from = Some(provider.to_owned());
    record.imported_at = Some(now);
    record.remote_updated_at = remote;
    record.updated_at = now;
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};
    use heronite_watch_core::tracker::TrackEvent;
    use serde_json::Value;

    fn app(root: &std::path::Path) -> AppPaths {
        AppPaths { config: root.join("config"), cache: root.join("cache") }
    }

    fn record(app: &AppPaths, imdb: &str, duration_ms: u64) {
        store::update_movies(app, |movies| {
            let record =
                MovieProgress { provider: "stremio".into(), id: imdb.into(), duration_ms, imdb: Some(imdb.into()), ..Default::default() };
            store::upsert_progress(movies, record);
            Ok(())
        })
        .unwrap();
    }

    fn title(imdb: &str) -> TrackedTitle {
        TrackedTitle { imdb: Some(imdb.into()), kind: "movie".into(), title: "A Film".into(), year: None, anime: None }
    }

    fn watch(imdb: &str) -> RemoteWatch {
        RemoteWatch { title: title(imdb), view: TrackedView::Movie, at: Some(Utc::now()), minutes: Some(100) }
    }

    fn position(imdb: &str, percent: f64) -> RemotePosition {
        RemotePosition { title: title(imdb), view: TrackedView::Movie, percent, at: Some(Utc::now()) }
    }

    fn stored(app: &AppPaths, imdb: &str) -> MovieProgress {
        store::read_movies(app).progress.into_iter().find(|record| record.imdb.as_deref() == Some(imdb)).expect("the record")
    }

    #[test]
    fn a_pull_writes_a_watch_and_a_position_with_provenance() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        record(&app, "tt2", 6_000_000);
        let pulled = Pulled { watches: vec![watch("tt1")], positions: vec![position("tt2", 40.0)], skipped: 2, ..Pulled::default() };

        let report = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap().0;
        assert_eq!((report.watched, report.positions, report.skipped), (1, 1, 2), "{report:?}");
        let watched = stored(&app, "tt1");
        assert!(watched.finished);
        assert_eq!(watched.origin, Origin::Imported);
        assert_eq!(watched.imported_from.as_deref(), Some("simkl"));
        assert!(!watched.unwatched, "an imported mark is a mark, not a veto");
        let placed = stored(&app, "tt2");
        assert_eq!(placed.position_ms, 2_400_000, "40 % of the local length");
        assert!(!placed.finished);
    }

    #[test]
    fn an_unwatched_marker_wins_over_the_provider() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        store::update_movies(&app, |movies| {
            movies.progress[0].unwatched = true;
            Ok(())
        })
        .unwrap();
        let report = apply(&app, "simkl", &Pulled { watches: vec![watch("tt1")], ..Default::default() }, None, &BTreeMap::new()).unwrap().0;
        assert_eq!(report.watched, 0);
        assert_eq!(report.blocked, 1);
        assert!(!stored(&app, "tt1").finished);
    }

    #[test]
    fn a_title_unmarked_by_hand_is_not_ticked_again_by_the_next_pull() {
        use crate::progress::{set_watched, Mark, MarkTarget};
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let film = Mark {
            provider: "stremio",
            id: "tt1",
            imdb: Some("tt1"),
            kind: "movie",
            name: "A Film",
            year: None,
            target: MarkTarget::Movie,
        };
        let pulled = Pulled { watches: vec![watch("tt1")], ..Default::default() };
        set_watched(&app, &film, true).unwrap();
        set_watched(&app, &film, false).unwrap();
        apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert!(!stored(&app, "tt1").finished, "the person said not watched");

        // Marking it again lifts the veto; an episode carries its own.
        set_watched(&app, &film, true).unwrap();
        assert!(!stored(&app, "tt1").unwatched);
        let episode = MarkTarget::Episode { video_id: "tt2:1:1", season: 1, number: 1 };
        let show = Mark { id: "tt2", imdb: Some("tt2"), kind: "series", target: episode, ..film };
        set_watched(&app, &show, false).unwrap();
        let show = stored(&app, "tt2");
        assert!(show.episodes["tt2:1:1"].unwatched);
        assert!(!show.unwatched, "one episode holds back that episode, not the show");
    }

    #[test]
    fn a_finished_record_is_not_downgraded_by_a_position() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        store::update_movies(&app, |movies| {
            movies.progress[0].finished = true;
            Ok(())
        })
        .unwrap();
        let report = apply(&app, "simkl", &Pulled { positions: vec![position("tt1", 30.0)], ..Default::default() }, None, &BTreeMap::new())
            .unwrap()
            .0;
        assert_eq!(report.positions, 0);
        assert_eq!(report.blocked, 1);
        assert!(stored(&app, "tt1").finished);
    }

    #[test]
    fn a_title_the_library_does_not_have_becomes_a_placeholder() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let report = apply(&app, "simkl", &Pulled { watches: vec![watch("tt9")], ..Default::default() }, None, &BTreeMap::new()).unwrap().0;
        assert_eq!(report.no_local, 1);
        let film = stored(&app, "tt9");
        assert!(film.finished && import_only(&film), "watched, though nothing here plays it: {film:?}");
        let history = sessions::read(&app).sessions;
        assert_eq!((history.len(), history[0].seconds()), (1, 6000.), "and it counts, by its length");
        let placeholders = placeholders::read(&app).items;
        assert_eq!(placeholders.len(), 1);
        assert_eq!(placeholders[0].imdb, "tt9");
        assert_eq!(placeholders[0].provider, "simkl");
    }

    #[test]
    fn a_placeholder_leaves_when_the_library_gains_the_title() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        apply(&app, "simkl", &Pulled { watches: vec![watch("tt9")], ..Default::default() }, None, &BTreeMap::new()).unwrap();
        assert_eq!(placeholders::read(&app).items.len(), 1);

        record(&app, "tt9", 6_000_000);
        apply(&app, "simkl", &Pulled { watches: vec![watch("tt9")], ..Default::default() }, None, &BTreeMap::new()).unwrap();
        assert!(placeholders::read(&app).items.is_empty(), "the library has it now");
    }

    fn queued(app: &AppPaths, imdb: &str, watch: TrackedWatch) {
        tracking::enqueue(app, TrackEvent { seq: 0, at: Utc::now(), title: title(imdb), view: TrackedView::Movie, watch }).unwrap();
    }

    #[test]
    fn a_waiting_position_does_not_swallow_the_news_that_it_was_watched() {
        // A delta names the title once: held back now, it would never be heard.
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        queued(&app, "tt1", TrackedWatch::InProgress { position_ms: 1, duration_ms: 6_000_000 });
        let pulled = Pulled { watches: vec![watch("tt1")], positions: vec![position("tt1", 40.0)], ..Default::default() };
        let report = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap().0;
        assert_eq!((report.watched, report.blocked), (1, 1), "the position is ours to say: {report:?}");
        assert!(stored(&app, "tt1").finished);
    }

    #[test]
    fn a_waiting_unmark_holds_the_old_answer_back() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        queued(&app, "tt1", TrackedWatch::Unwatched);
        let report = apply(&app, "simkl", &Pulled { watches: vec![watch("tt1")], ..Default::default() }, None, &BTreeMap::new()).unwrap().0;
        assert_eq!(report.blocked, 1, "{report:?}");
        assert!(!stored(&app, "tt1").finished);
    }

    #[test]
    fn a_series_only_an_import_knows_keeps_its_placeholder() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // Two episodes in one answer: the first makes the record the second finds.
        let pulled = Pulled { watches: vec![episode("tt9", 1, 1), episode("tt9", 1, 2)], ..Default::default() };
        for _ in 0..2 {
            apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
            assert_eq!(placeholders::read(&app).items.len(), 1, "the record alone draws nothing");
        }
        assert_eq!(stored(&app, "tt9").episodes.len(), 2);
    }

    #[test]
    fn where_a_tracker_files_a_series_is_kept_until_it_says_otherwise() {
        use heronite_watch_core::pull::RemoteStanding;
        use heronite_watch_core::types::Standing;
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let filed = |imdb: &str, standing| RemoteStanding { title: TrackedTitle { kind: "series".into(), ..title(imdb) }, standing };
        let pull = |standings, lists| {
            let pulled = Pulled { watches: vec![episode("tt9", 1, 1)], standings, lists, ..Default::default() };
            apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
            stored(&app, "tt9").standing()
        };
        let first = pull(vec![filed("tt9", Some(Standing::Watching)), filed("tt8", Some(Standing::Dropped))], ListAnswer::Whole).unwrap();
        assert_eq!(first.standing, Standing::Watching);
        assert_eq!(store::read_movies(&app).progress.len(), 1, "a series nobody watched gets no record");
        let again = pull(vec![filed("tt9", Some(Standing::Watching))], ListAnswer::Whole);
        assert_eq!(again, Some(first), "the same word keeps its date");
        assert_eq!(pull(Vec::new(), ListAnswer::Delta), Some(first), "an update that does not name it says nothing");
        assert_eq!(pull(vec![filed("tt9", Some(Standing::Dropped))], ListAnswer::Delta).map(|fact| fact.standing), Some(Standing::Dropped));
        assert_eq!(pull(vec![filed("tt9", None)], ListAnswer::Delta), None, "only planned");
        pull(vec![filed("tt9", Some(Standing::OnHold))], ListAnswer::Delta);
        assert_eq!(pull(Vec::new(), ListAnswer::Whole), None, "gone from the service's lists");
    }

    #[test]
    fn our_own_echo_is_ignored() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        tracking::update(&app, |file| {
            let event = TrackEvent { seq: 1, at: Utc::now(), title: title("tt1"), view: TrackedView::Movie, watch: TrackedWatch::Watched };
            tracking::record_pushed(file, &event, Utc::now());
            Ok(())
        })
        .unwrap();
        let report = apply(&app, "simkl", &Pulled { positions: vec![position("tt1", 40.0)], ..Default::default() }, None, &BTreeMap::new())
            .unwrap()
            .0;
        assert_eq!(report.blocked, 1, "{report:?}");
        assert_eq!(stored(&app, "tt1").position_ms, 0);
    }

    #[test]
    fn a_local_position_newer_than_the_pull_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        store::update_movies(&app, |movies| {
            movies.progress[0].position_ms = 4_800_000;
            movies.progress[0].updated_at = Utc::now();
            Ok(())
        })
        .unwrap();
        let last_pull = Utc::now() - chrono::Duration::hours(3);
        let report = apply(
            &app,
            "simkl",
            &Pulled { positions: vec![position("tt1", 40.0)], ..Default::default() },
            Some(last_pull),
            &BTreeMap::new(),
        )
        .unwrap()
        .0;
        assert_eq!(report.blocked, 1);
        assert_eq!(stored(&app, "tt1").position_ms, 4_800_000);
    }

    #[test]
    fn an_episodes_position_stays_in_that_episode() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 2_400_000);
        store::update_movies(&app, |movies| {
            let show = &mut movies.progress[0];
            show.video_id = Some("tt1:1:2".into());
            show.position_ms = 1_200_000;
            for number in [1, 2] {
                let episode = EpisodeProgress { season: Some(1), number: Some(number), duration_ms: 2_000_000, ..Default::default() };
                show.episodes.insert(format!("tt1:1:{number}"), episode);
            }
            Ok(())
        })
        .unwrap();
        let at = |number, percent, at| RemotePosition { view: TrackedView::Episode { season: 1, number }, at, ..position("tt1", percent) };
        let old = Some(DateTime::<Utc>::MIN_UTC);
        let pulled = Pulled { positions: vec![at(1, 90.0, old), at(9, 40.0, old)], ..Default::default() };
        let report = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap().0;
        assert_eq!((report.positions, report.blocked), (1, 1), "an episode with no length here has nowhere to go");
        let show = stored(&app, "tt1");
        assert!(show.episodes["tt1:1:1"].finished);
        assert!(!show.finished, "one episode at 90 % is not the series");
        assert_eq!((show.video_id.as_deref(), show.position_ms), (Some("tt1:1:2"), 1_200_000), "an older watch does not move the show");

        let later = Pulled { positions: vec![at(2, 50.0, Some(Utc::now()))], ..Default::default() };
        apply(&app, "simkl", &later, None, &BTreeMap::new()).unwrap();
        let show = stored(&app, "tt1");
        assert_eq!((show.episodes["tt1:1:2"].position_ms, show.position_ms), (1_000_000, 1_000_000));
    }

    fn episode(imdb: &str, season: u32, number: u32) -> RemoteWatch {
        RemoteWatch { title: title(imdb), view: TrackedView::Episode { season, number }, at: Some(Utc::now()), minutes: Some(25) }
    }

    #[test]
    fn an_import_writes_into_the_record_playback_made() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // What playback writes: the provider's id, and `imdb` left empty.
        store::update_movies(&app, |movies| {
            movies.progress.push(MovieProgress {
                provider: "stremio".into(),
                id: "tt9".into(),
                updated_at: Utc::now(),
                ..MovieProgress::default()
            });
            Ok(())
        })
        .unwrap();

        let pulled = Pulled { watches: vec![episode("tt9", 1, 2)], ..Default::default() };
        let (report, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(report.watched, 1, "{report:?}");
        assert_eq!(report.no_local, 0, "the title was already known here");

        let movies = store::read_movies(&app);
        let records: Vec<_> = movies.progress.iter().filter(|record| record.id == "tt9").collect();
        assert_eq!(records.len(), 1, "one record, not two");
        assert_eq!(records[0].provider, "stremio", "the one playback made");
        assert!(
            records[0].episodes.values().any(|episode| episode.season == Some(1) && episode.number == Some(2) && episode.finished),
            "with the imported episode in it"
        );
    }

    #[test]
    fn an_imported_episode_is_a_session_as_if_played_here() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let pulled = Pulled { watches: vec![episode("tt9", 2, 4)], ..Default::default() };
        let _ = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();

        let sessions = heronite_watch_state::sessions::read(&app).sessions;
        assert_eq!(sessions.len(), 1, "a session, like any playback writes");
        let session = &sessions[0];
        assert!(session.finished);
        assert_eq!(session.id, "tt9");
        assert_eq!(session.video_id.as_deref(), Some("tt9:2:4"), "numbered like every other writer");
        let media = crate::registry::providers().first().map(|provider| provider.id()).unwrap_or("");
        assert_eq!(session.provider, media, "the media provider's, not a world of its own");
    }

    #[test]
    fn a_second_pull_adds_no_second_session() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let pulled = Pulled { watches: vec![episode("tt9", 2, 4)], ..Default::default() };
        let _ = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        let _ = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();

        assert_eq!(heronite_watch_state::sessions::read(&app).sessions.len(), 1, "counted once");
    }

    #[test]
    fn a_show_the_library_lacks_still_keeps_its_episodes() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // Nothing recorded for this show, and no rail carrying it either.
        let pulled = Pulled { watches: vec![episode("tt9", 3, 7)], ..Default::default() };
        let (report, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(report.watched, 1, "{report:?}");
        assert_eq!(report.no_local, 1, "and the title is a placeholder");

        let record = stored(&app, "tt9");
        let entry = record.episodes.values().next().expect("the episode is a record");
        assert_eq!((entry.season, entry.number), (Some(3), Some(7)));
        assert!(entry.finished, "a series nobody here has can still be partly watched");
    }

    #[test]
    fn an_episode_watched_elsewhere_finishes_here() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt9", 6_000_000);

        let pulled = Pulled { watches: vec![episode("tt9", 2, 4)], ..Default::default() };
        let (report, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(report.watched, 1, "{report:?}");

        let stored = stored(&app, "tt9");
        let key = stored.episodes.keys().next().expect("one episode");
        assert_eq!(key, "tt9:2:4", "the key other writers use");
        let entry = stored.episodes.values().next().expect("one episode");
        assert_eq!((entry.season, entry.number), (Some(2), Some(4)), "which episode it was");
        assert!(entry.finished, "watched elsewhere, watched here");
        assert_eq!(entry.origin, Origin::Imported);
        assert_eq!(entry.imported_from.as_deref(), Some("simkl"));
    }

    #[test]
    fn an_episode_already_finished_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt9", 6_000_000);
        let pulled = Pulled { watches: vec![episode("tt9", 2, 4)], ..Default::default() };
        let _ = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();

        let (second, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(second.watched, 0, "nothing new to record");
        assert_eq!(second.blocked, 1, "counted as held, not rewritten");
        assert_eq!(stored(&app, "tt9").episodes.len(), 1, "still one entry");
    }

    fn membership(imdb: &str) -> RemoteMembership {
        RemoteMembership { title: title(imdb), list: "watchlist".into(), member: true }
    }

    fn watchlist(app: &AppPaths) -> Vec<String> {
        heronite_watch_state::personal::read(app).watchlist.iter().map(|item| item.id.clone()).collect()
    }

    fn keep_local(app: &AppPaths, imdb: &str) {
        let mut library = heronite_watch_state::personal::read(app);
        library.add_watchlist(&ShelfTitle { id: imdb.into(), kind: "movie".into(), name: "A Film".into(), ..ShelfTitle::default() });
        heronite_watch_state::personal::write(app, &library).unwrap();
    }

    #[test]
    fn a_title_added_on_the_phone_enters_the_watchlist() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let pulled = Pulled { memberships: vec![membership("tt9")], ..Default::default() };
        let (report, seen) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(report.lists_added, 1, "{report:?}");
        assert_eq!(watchlist(&app), ["tt9"]);
        assert_eq!(seen.get("watchlist"), Some(&vec!["tt9".to_owned()]), "the tick remembers what it saw");
    }

    #[test]
    fn a_favourite_lands_on_the_favourites_shelf() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let pulled = Pulled {
            memberships: vec![RemoteMembership { title: title("tt9"), list: "favourites".into(), member: true }],
            ..Default::default()
        };
        let _ = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();

        let library = heronite_watch_state::personal::read(&app);
        assert_eq!(library.favourites.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["tt9"]);
        assert!(library.watchlist.is_empty(), "a favourite is not a watchlist entry");
    }

    /// A whole answer about the lists: every title it does not name is not there.
    fn whole(pulled: Pulled) -> Pulled {
        Pulled { lists: ListAnswer::Whole, ..pulled }
    }

    #[test]
    fn a_title_removed_on_the_phone_leaves_the_watchlist() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        keep_local(&app, "tt1");
        let seen = BTreeMap::from([("watchlist".to_owned(), vec!["tt1".to_owned()])]);

        let (report, after) = apply(&app, "simkl", &whole(Pulled::default()), None, &seen).unwrap();
        assert_eq!(report.lists_removed, 1, "{report:?}");
        assert!(watchlist(&app).is_empty(), "gone here too");
        assert!(after.get("watchlist").is_none_or(|ids| ids.is_empty()));
    }

    #[test]
    fn a_delta_that_says_nothing_about_a_title_never_removes_it() {
        // The wipe this fix is about: a delta pull carries the rows that moved
        // and nothing else, so a watchlisted title with no activity on the
        // provider is simply absent from the answer. It is absent from the
        // *answer*, not from the list.
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        keep_local(&app, "tt1");
        let seen = BTreeMap::from([("watchlist".to_owned(), vec!["tt1".to_owned()])]);

        let (report, after) = apply(&app, "simkl", &Pulled::default(), None, &seen).unwrap();
        assert_eq!(report.lists_removed, 0, "{report:?}");
        assert_eq!(watchlist(&app), ["tt1"], "the shelf keeps what the person kept");
        assert_eq!(after.get("watchlist"), Some(&vec!["tt1".to_owned()]), "and the next tick still knows the provider had it");
        assert!(report.pushes.is_empty(), "nothing is owed either way: the answer said nothing");
    }

    #[test]
    fn an_import_that_wrote_removed_does_not_keep_the_title_off_the_shelf() {
        // What the delta-pull bug left in `watch-personal.json`: an `out` an
        // import derived, with the title still on the provider's list. The next
        // whole answer brings it back, and nothing is pushed to take it away
        // there.
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let mut library = heronite_watch_state::personal::read(&app);
        library.decide(
            "watchlist",
            "",
            "tt1",
            heronite_watch_core::personal::ListDecision {
                state: heronite_watch_core::personal::Membership::Out,
                changed_at: Utc::now(),
                origin: Origin::Imported,
                imported_from: Some("simkl".into()),
            },
        );
        heronite_watch_state::personal::write(&app, &library).unwrap();

        let (report, _) =
            apply(&app, "simkl", &whole(Pulled { memberships: vec![membership("tt1")], ..Default::default() }), None, &BTreeMap::new())
                .unwrap();
        assert_eq!(report.lists_added, 1, "{report:?}");
        assert_eq!(watchlist(&app), ["tt1"], "the shelf holds it again");
        assert!(report.pushes.is_empty(), "and the provider is not asked to remove what it has");
    }

    #[test]
    fn a_press_after_a_whole_answer_is_pushed_as_the_removal_it_is() {
        // The person takes the title off the shelf; the provider still has it, and
        // the ledger says so. That is the one row that owes a removal.
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let mut library = heronite_watch_state::personal::read(&app);
        let item = ShelfTitle { id: "tt1".into(), kind: "movie".into(), name: "A Film".into(), ..ShelfTitle::default() };
        library.toggle_watchlist(&item);
        assert!(!library.toggle_watchlist(&item), "the second press takes it off");
        heronite_watch_state::personal::write(&app, &library).unwrap();
        let seen = BTreeMap::from([("watchlist".to_owned(), vec!["tt1".to_owned()])]);

        let (report, _) =
            apply(&app, "simkl", &whole(Pulled { memberships: vec![membership("tt1")], ..Default::default() }), None, &seen).unwrap();
        assert_eq!(report.pushes.len(), 1, "{report:?}");
        assert!(!report.pushes[0].member, "a removal, derived from the person's own press");
    }

    #[test]
    fn a_title_added_here_and_absent_there_is_pushed_not_removed() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        keep_local(&app, "tt1");

        let (report, _) = apply(&app, "simkl", &Pulled::default(), None, &BTreeMap::new()).unwrap();
        assert_eq!(report.lists_push, 1, "{report:?}");
        assert_eq!(watchlist(&app), ["tt1"], "absence is not a removal");
        assert_eq!(report.pushes.len(), 1, "the change is owed to the provider");
        assert_eq!(report.pushes[0].list, "watchlist");
        assert!(report.pushes[0].member, "an add, not a removal");
        assert_eq!(report.pushes[0].title.imdb.as_deref(), Some("tt1"), "the local entry names it");
    }

    /// A puller that remembers the window it was asked for.
    struct Recording {
        pulled: Pulled,
        since: std::sync::Mutex<Option<Value>>,
    }

    impl WatchSync for Recording {
        fn id(&self) -> &'static str {
            "simkl"
        }
        fn name(&self) -> &'static str {
            "Simkl"
        }
        fn snapshot(&self, _: &Ctx<'_>) -> Result<Value> {
            Ok(serde_json::json!({"all": "2026-02-01T00:00:00Z"}))
        }
        fn unchanged(&self, _: &Value, _: &Value) -> bool {
            false
        }
        fn pull(&self, _: &Ctx<'_>, since: Option<&Value>, _: &Value) -> Result<Pulled> {
            *self.since.lock().unwrap() = since.cloned();
            Ok(self.pulled.clone())
        }
    }

    #[test]
    fn a_local_change_pulls_now_even_when_the_schedule_says_later() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        set_enabled(&app, "simkl", true).unwrap();
        // A pull just ran: the schedule says "not for another hour".
        cursor::update(&app, "simkl", |cursor| {
            cursor.next_at = Some(Utc::now() + chrono::Duration::hours(1));
            Ok(())
        })
        .unwrap();

        let sync = Recording { pulled: Pulled::default(), since: Default::default() };
        let sources: [&dyn WatchSync; 1] = [&sync];
        assert!(run_tick_with(&app, &sources, false).is_empty(), "the timer respects the schedule");
        assert_eq!(run_tick_with(&app, &sources, true).len(), 1, "a press does not");
    }

    #[test]
    fn a_cursor_from_an_older_build_is_fetched_as_a_baseline() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // What the build before episodes left behind: a snapshot and no schema.
        cursor::update(&app, "simkl", |cursor| {
            cursor.snapshot = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
            cursor.last_pull_at = Some(Utc::now());
            Ok(())
        })
        .unwrap();

        let sync = Recording { pulled: Pulled::default(), since: Default::default() };
        let _ = run(&app, &sync, true).unwrap();
        assert!(sync.since.lock().unwrap().is_none(), "an old cursor must not narrow the pull to a delta");
        assert_eq!(cursor::read(&app, "simkl").schema, CURSOR_SCHEMA, "and the cursor is stamped");
    }

    #[test]
    fn switching_the_import_on_asks_for_the_whole_history() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // A cursor that would otherwise make the next pull a delta.
        cursor::update(&app, "simkl", |cursor| {
            cursor.schema = CURSOR_SCHEMA;
            cursor.snapshot = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
            Ok(())
        })
        .unwrap();

        set_enabled(&app, "simkl", true).unwrap();
        let sync = Recording { pulled: Pulled::default(), since: Default::default() };
        let _ = run(&app, &sync, true).unwrap();
        assert!(sync.since.lock().unwrap().is_none(), "on means the whole history, not a window");
    }

    struct FakeSync {
        snapshot: Value,
        pulled: Pulled,
    }

    impl WatchSync for FakeSync {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn name(&self) -> &'static str {
            "Fake"
        }
        fn snapshot(&self, _: &Ctx<'_>) -> Result<Value> {
            Ok(self.snapshot.clone())
        }
        fn unchanged(&self, since: &Value, now: &Value) -> bool {
            since == now
        }
        fn pull(&self, _: &Ctx<'_>, _: Option<&Value>, _: &Value) -> Result<Pulled> {
            Ok(self.pulled.clone())
        }
    }

    /// The anime id list is down; nothing else may be asked.
    fn only_the_list(url: &url::Url) -> Result<Vec<u8>> {
        assert!(url.as_str().contains("anime-list"), "{url}");
        anyhow::bail!("no list today")
    }

    struct NoNet;
    impl Transport for NoNet {
        fn get(&self, url: &url::Url) -> Result<Vec<u8>> {
            only_the_list(url)
        }
        fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }
    struct NoCreds;
    impl Credentials for NoCreds {
        fn get(&self, _: &str) -> Result<Option<Secret>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &Secret) -> Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_cursor_without_a_schedule_is_due_and_a_failure_backs_off() {
        let mut cursor = cursor::Cursor::default();
        let now = Utc::now();
        assert!(due(&cursor, now), "never pulled is due");

        record_result(&mut cursor, &Ok(Report { watched: 1, positions: 2, ..Report::default() }), now);
        assert!(!due(&cursor, now), "a success schedules the next one");
        assert!(due(&cursor, now + INTERVAL));
        let last = cursor.last.clone().expect("a result is kept");
        assert_eq!((last.watched, last.positions, last.unchanged), (1, 2, false));

        record_result(&mut cursor, &Err(anyhow::anyhow!("network down")), now);
        assert_eq!(cursor.attempts, 1);
        assert_eq!(cursor.next_at, Some(now + backoff(1)));
        assert!(cursor.last.as_ref().unwrap().error.as_deref().is_some_and(|error| error.contains("network down")));

        record_result(&mut cursor, &Err(anyhow::anyhow!("again")), now);
        assert_eq!(cursor.next_at, Some(now + backoff(2)));
        assert!(backoff(2) > backoff(1), "the ladder grows");
        record_result(&mut cursor, &Ok(Report::default()), now);
        assert_eq!(cursor.attempts, 0, "a success resets the ladder");
    }

    #[test]
    fn the_same_snapshot_stops_after_one_request_and_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        record(&app, "tt1", 6_000_000);
        let sync = FakeSync {
            snapshot: serde_json::json!({"all": "2026-01-01T00:00:00Z"}),
            pulled: Pulled { watches: vec![watch("tt1")], ..Default::default() },
        };
        let credentials = NoCreds;
        let ctx = Ctx { http: &NoNet, credentials: &credentials };

        let first = run_with(&app, &sync, &ctx).unwrap();
        assert_eq!(first.watched, 1, "{first:?}");
        assert!(!first.unchanged);
        assert!(stored(&app, "tt1").finished, "the first pull wrote");

        // A pulled watch makes the next tick see a different picture only through
        // its snapshot; here the snapshot is identical, so nothing runs.
        let second = run_with(&app, &sync, &ctx).unwrap();
        assert!(second.unchanged, "{second:?}");
        assert_eq!(second.watched, 0);
        let cursor = cursor::read(&app, "fake");
        assert_eq!(cursor.snapshot, sync.snapshot, "the snapshot was saved");
        assert!(cursor.last_pull_at.is_some());
    }

    /// A puller that refuses the first look with a 401, as an expired token does.
    struct Refused {
        looks: std::sync::atomic::AtomicUsize,
        refreshed: std::sync::atomic::AtomicUsize,
    }

    impl WatchSync for Refused {
        fn id(&self) -> &'static str {
            "simkl"
        }
        fn name(&self) -> &'static str {
            "Simkl"
        }
        fn snapshot(&self, _: &Ctx<'_>) -> Result<Value> {
            if self.looks.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                let url = url::Url::parse("https://api.simkl.com/sync/activities")?;
                return Err(heronite_watch_core::http::HttpStatus::new(&url, 401).into());
            }
            Ok(serde_json::json!({"all": "2026-01-05T00:00:00Z"}))
        }
        fn unchanged(&self, _: &Value, _: &Value) -> bool {
            false
        }
        fn pull(&self, _: &Ctx<'_>, _: Option<&Value>, _: &Value) -> Result<Pulled> {
            Ok(Pulled::default())
        }
        fn reauthenticate(&self, _: &Ctx<'_>) -> Result<bool> {
            self.refreshed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(true)
        }
    }

    #[test]
    fn a_refused_session_is_replaced_and_the_pull_asks_once_more() {
        use std::sync::atomic::Ordering;
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let sync = Refused { looks: 0.into(), refreshed: 0.into() };
        let report = run(&app, &sync, true).expect("the second look succeeds");
        assert!(!report.unchanged);
        assert_eq!(sync.looks.load(Ordering::Relaxed), 2, "one refused look, one retry");
        assert_eq!(sync.refreshed.load(Ordering::Relaxed), 1, "the session was replaced once");
        assert_eq!(cursor::read(&app, "simkl").snapshot["all"], "2026-01-05T00:00:00Z", "the retried pull's snapshot is kept");
    }

    /// AniList's answer for one list, behind the real [`AnilistPull`]: the facade
    /// is tested on the shape the provider crate emits, not on one we invent here.
    struct AnilistAnswers(&'static str);

    impl Transport for AnilistAnswers {
        fn get(&self, url: &url::Url) -> Result<Vec<u8>> {
            only_the_list(url)
        }
        fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_json_full(&self, _: &url::Url, token: Option<&str>, _: &Value) -> Result<heronite_watch_core::http::Answer> {
            assert_eq!(token, Some("anilist-token"));
            Ok(heronite_watch_core::http::Answer { status: 200, headers: Vec::new(), body: self.0.as_bytes().to_vec() })
        }
    }

    struct SignedIn;

    impl Credentials for SignedIn {
        fn get(&self, provider: &str) -> Result<Option<Secret>> {
            assert_eq!(provider, "anilist");
            Ok(Some(Secret::new(serde_json::json!({"token": "anilist-token", "id": 7, "name": "Someone"}))))
        }
        fn set(&self, _: &str, _: &Secret) -> Result<()> {
            unreachable!()
        }
        fn clear(&self, _: &str) -> Result<()> {
            unreachable!()
        }
    }

    const ANILIST_LIST: &str = r#"{"data":{"MediaListCollection":{"hasNextChunk":false,"lists":[
      {"entries":[{"status":"CURRENT","progress":3,"updatedAt":1767225600,
        "media":{"id":21,"idMal":21,"format":"TV","episodes":null,"seasonYear":1999,"title":{"english":"One Piece","userPreferred":"ONE PIECE","romaji":"ONE PIECE"}}}]},
      {"entries":[{"status":"PLANNING","progress":0,"updatedAt":1767225600,
        "media":{"id":16498,"idMal":16498,"format":"TV","episodes":25,"seasonYear":2013,"title":{"english":"Attack on Titan","userPreferred":"Shingeki no Kyojin","romaji":"Shingeki no Kyojin"}}}]}
    ]}}}"#;

    fn pull_anilist(app: &AppPaths, list: &'static str) -> Report {
        let http = AnilistAnswers(list);
        let ctx = Ctx { http: &http, credentials: &SignedIn };
        run_with(app, &AnilistPull, &ctx).unwrap()
    }

    #[test]
    fn an_anilist_pull_keeps_the_anime_under_the_id_the_anime_tab_opens() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let report = pull_anilist(&app, ANILIST_LIST);

        assert_eq!((report.watched, report.no_local, report.lists_added), (3, 0, 1), "{report:?}");
        let movies = store::read_movies(&app);
        let record = movies.progress.iter().find(|record| record.id == "anilist:21").expect("the Continue record");
        assert_eq!((record.provider.as_str(), record.imdb.clone()), ("stremio", None));
        assert_eq!(record.episodes.len(), 3, "episodes 1 to 3 read as watched");
        let two = record.episodes.get("anilist:21:2").expect("an episode keyed like the Anime tab's");
        assert!(two.finished);
        assert_eq!((two.season, two.number, two.origin), (Some(1), Some(2), Origin::Imported));
        assert_eq!(two.imported_from.as_deref(), Some("anilist"));
        assert!(placeholders::read(&app).items.is_empty(), "an anime is a record, not a greyed placeholder");

        let library = heronite_watch_state::personal::read(&app);
        assert_eq!(library.watchlist.len(), 1);
        let shelf = &library.watchlist[0];
        assert_eq!((shelf.id.as_str(), shelf.provider.as_str(), shelf.kind.as_str()), ("anilist:16498", "stremio", "series"));
        assert_eq!(shelf.name, "Attack on Titan");

        // Every episode counts; the entry's one date is the day of the furthest.
        let sessions = sessions::read(&app).sessions;
        let days: Vec<_> = sessions.iter().map(|session| (session.video_id.as_deref().unwrap(), session.undated)).collect();
        assert_eq!(days, [("anilist:21:1", true), ("anilist:21:2", true), ("anilist:21:3", false)]);

        // The same list again changes nothing.
        let again = pull_anilist(&app, ANILIST_LIST);
        assert_eq!((again.watched, again.lists_added, again.lists_removed), (0, 0, 0), "{again:?}");
        assert_eq!(store::read_movies(&app).progress.len(), 1);
        assert_eq!(sessions::read(&app).sessions.len(), 3);
    }

    #[test]
    fn what_we_just_delivered_is_not_imported_back_by_anime_id() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // Episode 3 was played here and delivered to AniList a moment ago, from a
        // title the Anime tab knew only as kitsu:12 + anilist:21.
        let delivered = TrackedTitle {
            imdb: None,
            kind: "series".into(),
            title: "Another spelling".into(),
            year: None,
            anime: Some(AnimeIds { kitsu: Some(12), anilist: Some(21), ..AnimeIds::default() }),
        };
        tracking::update(&app, |file| {
            let event = TrackEvent {
                seq: 1,
                at: Utc::now(),
                title: delivered.clone(),
                view: TrackedView::Episode { season: 1, number: 3 },
                watch: TrackedWatch::Watched,
            };
            tracking::record_pushed(file, &event, Utc::now());
            Ok(())
        })
        .unwrap();

        let report = pull_anilist(&app, ANILIST_LIST);
        assert_eq!(report.watched, 2, "episodes 1 and 2 are news, 3 is our echo: {report:?}");
        assert!(report.blocked >= 1, "{report:?}");
        let movies = store::read_movies(&app);
        let record = movies.progress.iter().find(|record| record.id == "anilist:21").unwrap();
        assert!(record.episodes.contains_key("anilist:21:2"));
        assert!(!record.episodes.contains_key("anilist:21:3"), "the episode we delivered is not re-imported");
    }

    #[test]
    fn a_title_the_person_has_under_another_anime_id_is_the_same_title() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        store::update_movies(&app, |movies| {
            movies.progress.push(MovieProgress { provider: "stremio".into(), id: "kitsu:12".into(), ..Default::default() });
            Ok(())
        })
        .unwrap();
        let ids = AnimeIds { kitsu: Some(12), anilist: Some(21), ..AnimeIds::default() };
        let watch = RemoteWatch {
            title: TrackedTitle { imdb: None, kind: "series".into(), title: "One Piece".into(), year: None, anime: Some(ids) },
            view: TrackedView::Episode { season: 1, number: 1 },
            at: None,
            minutes: None,
        };
        apply(&app, "simkl", &Pulled { watches: vec![watch], ..Default::default() }, None, &BTreeMap::new()).unwrap();
        let movies = store::read_movies(&app);
        assert_eq!(movies.progress.len(), 1, "no second record under anilist:21");
        assert!(movies.progress[0].episodes.contains_key("kitsu:12:1"));
    }

    #[test]
    fn an_anime_list_never_asks_the_trackers_for_a_film_known_by_imdb() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        keep_local(&app, "tt1");
        let report = pull_anilist(&app, ANILIST_LIST);
        assert!(report.pushes.is_empty() && report.lists_push == 0, "an anime-only list has no say about tt1: {report:?}");
        assert!(watchlist(&app).contains(&"tt1".to_owned()));
    }

    #[test]
    fn a_title_that_leaves_the_planning_list_leaves_the_watchlist() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        pull_anilist(&app, ANILIST_LIST);
        assert_eq!(watchlist(&app), ["anilist:16498"]);
        // Started watching it elsewhere: it is no longer planned.
        let started = r#"{"data":{"MediaListCollection":{"hasNextChunk":false,"lists":[{"entries":[{"status":"CURRENT","progress":1,"updatedAt":1767225600,
          "media":{"id":16498,"idMal":16498,"format":"TV","episodes":25,"seasonYear":2013,"title":{"english":"Attack on Titan"}}}]}]}}}"#;
        let report = pull_anilist(&app, started);
        assert_eq!(report.lists_removed, 1, "{report:?}");
        assert!(watchlist(&app).is_empty());
    }

    // One anime, several services, several ids.

    fn anime(ids: AnimeIds) -> TrackedTitle {
        TrackedTitle { imdb: None, kind: "series".into(), title: "One Piece".into(), year: None, anime: Some(ids) }
    }

    fn ids(anilist: Option<u64>, mal: Option<u64>, kitsu: Option<u64>) -> AnimeIds {
        AnimeIds { anilist, mal, kitsu, ..AnimeIds::default() }
    }

    fn row(title: TrackedTitle, list: &str) -> RemoteMembership {
        RemoteMembership { title, list: list.into(), member: true }
    }

    fn whole_of(rows: Vec<RemoteMembership>) -> Pulled {
        Pulled { memberships: rows, lists: ListAnswer::Whole, ..Default::default() }
    }

    /// An ARM that answers the same body to every question and counts them.
    struct Arm(&'static str, std::sync::atomic::AtomicUsize);

    impl Transport for Arm {
        fn get(&self, url: &url::Url) -> Result<Vec<u8>> {
            if url.as_str().contains("anime-list") {
                return only_the_list(url);
            }
            self.1.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(self.0.as_bytes().to_vec())
        }
        fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }

    fn apply_http(app: &AppPaths, provider: &str, pulled: &Pulled, http: &dyn Transport) -> (Report, BTreeMap<String, Vec<String>>) {
        apply_with(app, provider, pulled, None, &BTreeMap::new(), Some(http)).unwrap()
    }

    #[test]
    fn a_planned_anime_is_one_entry_for_anilist_and_mal_and_neither_pushes_it_to_the_other() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // AniList's row carries both ids, MAL's only its own.
        let anilist = whole_of(vec![row(anime(ids(Some(21), Some(21), None)), "watchlist")]);
        let mal = whole_of(vec![row(anime(ids(None, Some(21), None)), "watchlist")]);
        let (first, _) = apply(&app, "anilist", &anilist, None, &BTreeMap::new()).unwrap();
        assert_eq!(first.lists_added, 1);
        assert_eq!(watchlist(&app), ["anilist:21"]);
        for provider in ["mal", "anilist", "mal"] {
            let pulled = if provider == "mal" { &mal } else { &anilist };
            let (report, _) = apply(&app, provider, pulled, None, &BTreeMap::new()).unwrap();
            assert_eq!((report.lists_added, report.lists_push), (0, 0), "{provider}: {report:?}");
        }
        assert_eq!(watchlist(&app), ["anilist:21"], "no second entry");
    }

    #[test]
    fn an_entry_the_provider_holds_under_another_of_its_ids_is_present_there() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let mut library = heronite_watch_state::personal::read(&app);
        for id in ["mal:5", "kitsu:9"] {
            library.add_watchlist(&ShelfTitle { id: id.into(), kind: "series".into(), name: "X".into(), ..ShelfTitle::default() });
        }
        heronite_watch_state::personal::write(&app, &library).unwrap();
        let pulled = whole_of(vec![row(anime(ids(Some(7), Some(5), Some(9))), "watchlist")]);
        let (report, seen) = apply(&app, "anilist", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!(report.lists_push, 0, "{report:?}");
        assert_eq!(seen["watchlist"], ["kitsu:9", "mal:5"].map(String::from), "both entries are held there");
    }

    #[test]
    fn a_mal_only_row_finds_the_anilist_entry_through_arm_once_and_remembers_it() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        // Planned from a title played elsewhere: one id, no bridge to MAL's.
        let mut library = heronite_watch_state::personal::read(&app);
        library.add_watchlist(&ShelfTitle {
            id: "anilist:21".into(),
            kind: "series".into(),
            name: "One Piece".into(),
            ..ShelfTitle::default()
        });
        heronite_watch_state::personal::write(&app, &library).unwrap();

        let arm = Arm(r#"{"anilist":21,"myanimelist":21,"kitsu":12}"#, Default::default());
        let pulled = whole_of(vec![row(anime(ids(None, Some(21), None)), "watchlist")]);
        let (report, _) = apply_http(&app, "mal", &pulled, &arm);
        assert_eq!((report.lists_added, report.lists_push), (0, 0), "{report:?}");
        assert_eq!(watchlist(&app), ["anilist:21"]);
        assert_eq!(arm.1.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Asked once: the answer is kept in the cache folder.
        apply_http(&app, "mal", &pulled, &arm);
        assert_eq!(arm.1.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_mal_only_row_for_an_anime_nobody_has_becomes_anilist_when_arm_knows_it() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let arm = Arm(r#"{"anilist":21,"myanimelist":21}"#, Default::default());
        let pulled = whole_of(vec![row(anime(ids(None, Some(21), None)), "watchlist")]);
        apply_http(&app, "mal", &pulled, &arm);
        assert_eq!(watchlist(&app), ["anilist:21"]);
        // An ARM that cannot be reached falls back to the id the row has.
        struct Down;
        impl Transport for Down {
            fn get(&self, _: &url::Url) -> Result<Vec<u8>> {
                anyhow::bail!("down")
            }
            fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
                anyhow::bail!("down")
            }
        }
        let other = tempfile::tempdir().unwrap();
        let offline = AppPaths { config: other.path().join("config"), cache: other.path().join("cache") };
        apply_http(&offline, "mal", &pulled, &Down);
        assert_eq!(watchlist(&offline), ["mal:21"]);
    }

    #[test]
    fn a_simkl_row_with_an_imdb_id_joins_the_anime_record_the_person_already_has() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        store::update_movies(&app, |movies| {
            movies.progress.push(MovieProgress { provider: "stremio".into(), id: "kitsu:12".into(), ..Default::default() });
            Ok(())
        })
        .unwrap();
        let mut title = anime(ids(None, None, Some(12)));
        title.imdb = Some("tt0388629".into());
        let watch = RemoteWatch { title, view: TrackedView::Episode { season: 1, number: 2 }, at: None, minutes: None };
        apply(&app, "simkl", &Pulled { watches: vec![watch], ..Default::default() }, None, &BTreeMap::new()).unwrap();
        let movies = store::read_movies(&app);
        assert_eq!(movies.progress.len(), 1, "no tt0388629 record beside kitsu:12");
        assert!(movies.progress[0].episodes.contains_key("kitsu:12:2"));
        assert!(placeholders::read(&app).items.is_empty());
    }

    #[test]
    fn an_anime_only_provider_owes_no_favourites_and_still_pushes_a_real_plan() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let mut library = heronite_watch_state::personal::read(&app);
        library.add_favourite(&ShelfTitle {
            id: "anilist:21".into(),
            kind: "series".into(),
            name: "One Piece".into(),
            ..ShelfTitle::default()
        });
        library.add_watchlist(&ShelfTitle {
            id: "anilist:30".into(),
            kind: "series".into(),
            name: "Other".into(),
            ..ShelfTitle::default()
        });
        heronite_watch_state::personal::write(&app, &library).unwrap();
        for provider in ["anilist", "mal"] {
            let (report, _) = apply(&app, provider, &whole_of(Vec::new()), None, &BTreeMap::new()).unwrap();
            let lists: Vec<&str> = report.pushes.iter().map(|push| push.list.as_str()).collect();
            assert_eq!(lists, ["watchlist"], "{provider}: favourites are not theirs; a plan they lack is");
        }
    }

    /// The provider's side unmoved, and a baseline behind it that saw `there`.
    fn quiet(app: &AppPaths, there: &[&str]) -> FakeSync {
        let snapshot = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
        cursor::update(app, "fake", |cursor| {
            cursor.schema = CURSOR_SCHEMA;
            cursor.snapshot = snapshot.clone();
            cursor.list_ids = BTreeMap::from([("watchlist".to_owned(), there.iter().map(|id| (*id).to_owned()).collect())]);
            Ok(())
        })
        .unwrap();
        FakeSync { snapshot, pulled: whole(Pulled { memberships: there.iter().map(|id| membership(id)).collect(), ..Default::default() }) }
    }

    #[test]
    fn a_shelf_press_reaches_a_provider_where_nothing_moved() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let sync = quiet(&app, &[]);
        keep_local(&app, "tt1");
        let report = run_with(&app, &sync, &Ctx { http: &NoNet, credentials: &NoCreds }).unwrap();
        assert!(report.unchanged);
        assert_eq!(report.pushes.len(), 1, "{report:?}");
        assert!(report.pushes[0].member);
    }

    #[test]
    fn a_title_taken_off_the_shelf_is_taken_off_there_though_nothing_moved() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let sync = quiet(&app, &["tt1", "tt2"]);
        let shelf = ShelfTitle { id: "tt1".into(), kind: "movie".into(), name: "A Film".into(), ..ShelfTitle::default() };
        assert!(crate::personal::toggle_watchlist(&app, &shelf).unwrap());
        assert!(!crate::personal::toggle_watchlist(&app, &shelf).unwrap());

        let ctx = Ctx { http: &NoNet, credentials: &NoCreds };
        let report = run_with(&app, &sync, &ctx).unwrap();
        assert_eq!(report.pushes.len(), 1, "{report:?}");
        assert!(!report.pushes[0].member);
        assert_eq!(report.pushes[0].title, title("tt1"), "named by the provider's own row");

        // Refused for good: not asked about, nor looked up, on every tick after.
        cursor::update(&app, "fake", |cursor| {
            cursor.list_ids.insert(REFUSED.into(), vec![refusal(WATCHLIST, false, "tt1")]);
            Ok(())
        })
        .unwrap();
        let after = run_with(&app, &sync, &ctx).unwrap();
        assert!(after.unchanged && after.pushes.is_empty(), "{after:?}");
    }

    #[test]
    fn a_title_already_watched_there_is_not_sent_back_to_planned() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        keep_local(&app, "tt1");
        let pulled = Pulled { elsewhere: vec![title("tt1")], ..Default::default() };
        let (report, seen) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert!(report.pushes.is_empty(), "{report:?}");
        // The next answers do not name it, and it is still watched there.
        let (report, seen) = apply(&app, "simkl", &Pulled::default(), None, &seen).unwrap();
        assert!(report.pushes.is_empty(), "{report:?}");
        assert_eq!(watchlist(&app), ["tt1"], "the shelf is the person's");

        // Un-marked there by this app, it may be planned again.
        cursor::update(&app, "simkl", |cursor| {
            cursor.list_ids = seen;
            Ok(())
        })
        .unwrap();
        no_longer_elsewhere(&app, "simkl", &title("tt1"));
        let seen = cursor::read(&app, "simkl").list_ids;
        let (report, _) = apply(&app, "simkl", &Pulled::default(), None, &seen).unwrap();
        assert_eq!(report.pushes.len(), 1, "{report:?}");
    }

    /// Answers with a list of three anime, two of them seasons of one show.
    struct List;
    impl Transport for List {
        fn get(&self, url: &url::Url) -> Result<Vec<u8>> {
            assert!(url.as_str().contains("anime-list"), "{url}");
            Ok(br#"[{"type":"TV","anilist_id":1535,"mal_id":1535,"imdb_id":["tt0877057"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":16498,"mal_id":16498,"imdb_id":["tt2560140"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":20958,"mal_id":25777,"imdb_id":["tt2560140"],"season":{"tvdb":2}}]"#
                .to_vec())
        }
        fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }

    /// An episode as Simkl reports an anime: every id, counted within its entry.
    fn simkl_anime(imdb: &str, anilist: u64, number: u32) -> RemoteWatch {
        let mut watch = episode(imdb, 1, number);
        watch.title.anime = Some(ids(Some(anilist), None, None));
        watch
    }

    #[test]
    fn every_service_and_every_page_mean_the_same_anime() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let simkl = Pulled {
            watches: vec![simkl_anime("tt0877057", 1535, 1), simkl_anime("tt2560140", 16498, 1), simkl_anime("tt2560140", 20958, 1)],
            ..Default::default()
        };
        let (first, _) = apply_http(&app, "simkl", &simkl, &List);
        assert_eq!((first.watched, first.learned), (3, 3), "the second season is not the first again: {first:?}");

        // MyAnimeList says the same with its own ids.
        let mal_row = |mal| RemoteWatch { title: anime(ids(None, Some(mal), None)), ..episode("", 1, 1) };
        let mal = Pulled { watches: vec![mal_row(1535), mal_row(25777)], ..Default::default() };
        let (second, _) = apply_http(&app, "mal", &mal, &List);
        assert_eq!((second.watched, second.learned), (0, 0), "{second:?}");
        let history = sessions::read(&app).sessions;
        assert_eq!(history.len(), 3);
        assert_eq!(history.iter().filter(|session| session.known_by == ["simkl", "mal"]).count(), 2);

        // A page opened by IMDb id, and one by the anime's own.
        let show = crate::progress::local(&app, "stremio", "tt2560140").unwrap();
        assert!(show.episode("", 1, 1).unwrap().finished && show.episode("", 2, 1).unwrap().finished);
        assert!(show.episode("", 2, 2).is_none());
        assert!(crate::progress::local(&app, "stremio", "anilist:1535").unwrap().episode("", 1, 1).unwrap().finished);

        // Taken away on one page, it is gone from the other, and stays gone.
        use crate::progress::{set_watched, Mark, MarkTarget};
        let target = MarkTarget::Episode { video_id: "tt0877057:1:1", season: 1, number: 1 };
        let mark = Mark { provider: "stremio", id: "tt0877057", imdb: Some("tt0877057"), kind: "series", name: "D", year: None, target };
        set_watched(&app, &mark, false).unwrap();
        for _ in 0..2 {
            for id in ["tt0877057", "anilist:1535"] {
                let record = crate::progress::local(&app, "stremio", id);
                assert!(!record.is_some_and(|record| record.episode("", 1, 1).is_some_and(|episode| episode.finished)), "{id}");
            }
            apply_http(&app, "simkl", &simkl, &List);
        }
    }

    #[test]
    fn the_earliest_date_any_service_has_is_the_one_kept() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let on = |year| {
            let at: DateTime<Utc> = format!("{year}-06-15T12:00:00Z").parse().unwrap();
            Pulled { watches: vec![RemoteWatch { at: Some(at), ..watch("tt9") }], ..Default::default() }
        };
        for (provider, year, kept) in [("simkl", 2026, 2026), ("mal", 2014, 2014), ("simkl", 2026, 2014)] {
            apply(&app, provider, &on(year), None, &BTreeMap::new()).unwrap();
            let history = sessions::read(&app).sessions;
            assert_eq!((history.len(), history[0].started_at.year()), (1, kept));
        }
        // One an older build kept without its origin, too.
        sessions::change(&app, |history| {
            (history[0].duration_ms, history[0].imported_at, history[0].known_by) = (0, None, Vec::new());
            true
        })
        .unwrap();
        apply(&app, "simkl", &on(2026), None, &BTreeMap::new()).unwrap();
        let history = sessions::read(&app).sessions;
        assert_eq!((history.len(), history[0].started_at.year(), history[0].seconds()), (1, 2014, 6000.));
    }

    #[test]
    fn a_history_from_before_lengths_were_kept_is_told_again_in_full_once() {
        let root = tempfile::tempdir().unwrap();
        let app = app(root.path());
        let pulled = Pulled { watches: vec![episode("tt9", 1, 1), watch("tt8")], ..Default::default() };
        apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        // As the older build left it.
        sessions::change(&app, |history| {
            for session in history.iter_mut() {
                (session.duration_ms, session.imported_at, session.known_by) = (0, None, Vec::new());
            }
            true
        })
        .unwrap();
        let (report, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!((report.watched, report.learned), (0, 2), "{report:?}");
        let history = sessions::read(&app).sessions;
        assert_eq!(history.iter().map(|session| session.seconds()).sum::<f64>(), (25. + 100.) * 60.);
        assert_eq!(history.len(), 2, "not a second time");
        let (report, _) = apply(&app, "simkl", &pulled, None, &BTreeMap::new()).unwrap();
        assert_eq!((report.learned, sessions::read(&app).sessions.len()), (0, 2));
    }
}
