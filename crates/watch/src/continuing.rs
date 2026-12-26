//! What Continue watching lists: the titles with something left to play.
//!
//! A film leaves once it is played to its credits, or was marked watched. A
//! series stays while the episode the person stopped in has an end to see or
//! another one is out after it, and comes back when a new one airs. The episodes
//! are the ones the details cache holds: nothing here goes to the network.
//!
//! A series whose episodes nobody has loaded stays when it was watched here. One
//! that only an import knows is a history until a tracker says it is being
//! watched: a show finished years ago is not something to go on with. What a
//! tracker has on hold or dropped is left out until it is watched again, and so is
//! what the person took off the list ([`remove`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::paths::AppPaths;
use heronite_data::DataPaths;
use heronite_watch_core::http::UreqTransport;
use heronite_watch_core::metadata::{Episode, Related, SeasonEntry, TitleDetails, TitleRef};
pub use heronite_watch_core::progress::ended;
use heronite_watch_core::provider::Ctx;
use heronite_watch_core::title::{Title, Watched};
use heronite_watch_core::tracker::{TrackedTitle, TrackedView};
use heronite_watch_core::types::{MovieProgress, Standing};
use heronite_watch_state::store::StoreCredentials;

use crate::progress::LocalProgress;

/// What Continue watching lists of `titles`: each id, with the id of the title
/// whose play put it there. That is the title itself, or the season just watched
/// when the show's next one is what is left.
pub fn continuing(app: &AppPaths, titles: &[Title]) -> HashMap<String, String> {
    let local = LocalProgress::read(app);
    let now = Utc::now();
    let mut listed = HashMap::new();
    for title in titles {
        let id = title.key.id.as_str();
        let provider = title.providers.iter().next().map(|provider| provider.as_str()).unwrap_or_default();
        let details = || details_of(app, provider, id, title.key.kind.as_str());
        if continues(title, local.of(title).as_deref(), details, now) {
            listed.insert(id.to_owned(), id.to_owned());
        }
    }
    for (watched, card) in seasons_after(app, titles, &local) {
        if details_of_card(app, &card).is_some_and(|details| has_aired(&details, now)) {
            listed.insert(card.id, watched);
        }
    }
    let removed = heronite_watch_state::set_aside::read(app);
    if !removed.is_empty() {
        let by_id: HashMap<&str, &Title> = titles.iter().map(|title| (title.key.id.as_str(), title)).collect();
        listed.retain(|id, from| {
            let Some(off) = removed.get(id) else { return true };
            by_id.get(from.as_str()).and_then(|title| last_watched(title, local.of(title).as_deref())).is_some_and(|at| at > *off)
        });
    }
    listed
}

/// The series of `titles` with nothing left to watch, by id: every episode out was
/// watched, or a tracker says so of a show whose episodes nobody has loaded. One
/// leaves when a new episode airs.
pub fn finished(app: &AppPaths, titles: &[Title]) -> HashSet<String> {
    let local = LocalProgress::read(app);
    let now = Utc::now();
    let over = |title: &&Title| {
        let provider = title.providers.iter().next().map(|provider| provider.as_str()).unwrap_or_default();
        let details = || details_of(app, provider, title.key.id.as_str(), "series");
        title.key.kind.as_str() == "series" && is_over(title, local.of(title).as_deref(), details, now)
    };
    titles.iter().filter(over).map(|title| title.key.id.as_str().to_owned()).collect()
}

pub(crate) fn is_over(
    title: &Title,
    record: Option<&MovieProgress>,
    details: impl FnOnce() -> Option<TitleDetails>,
    now: DateTime<Utc>,
) -> bool {
    let account = title.watched.as_ref().filter(|seen| account_later(record, seen) && seen.position_ms > 0);
    if account.is_some_and(|seen| !ended(seen.position_ms, seen.duration_ms)) {
        return false;
    }
    let filed = record.is_some_and(|record| {
        let since = record.standing().filter(|fact| fact.standing == Standing::Completed).map(|fact| fact.since);
        since.is_some_and(|since| record.last_here().is_none_or(|here| since > here))
    });
    if !filed && account.is_none() && !record.is_some_and(has_finished) {
        return false;
    }
    let Some(details) = details().filter(|details| !details.episodes.is_empty()) else { return filed };
    if let Some(video) = account.and_then(|seen| seen.video.as_deref()).filter(|video| details.episode_with_id(video).is_some()) {
        return episode_after(record, &details.episodes, video, now).is_none();
    }
    match record {
        // Only the newest episode of a long show leaves nothing after it either.
        Some(record) if has_finished(record) => {
            let most = || tally(record, &details, now).is_some_and(|(watched, out)| watched * 2 >= out);
            caught_up(record, &details) && (filed || most())
        }
        _ => filed,
    }
}

fn has_finished(record: &MovieProgress) -> bool {
    record.episodes.values().any(|episode| episode.finished)
}

/// Takes a title off Continue watching until it is watched again. What was watched
/// stays. Local: the account it plays from and the trackers are told by the next
/// [`crate::trackers::drain`].
pub fn remove(app: &AppPaths, title: &Title) -> Result<()> {
    let (id, at) = (title.key.id.as_str(), Utc::now());
    let kind = title.key.kind.as_str();
    heronite_watch_state::set_aside::remove(app, id, title.providers.iter().next().map(|provider| provider.as_str()), at)?;
    let local = LocalProgress::read(app);
    let record = local.of(title);
    let imdb = Some(id).filter(|id| id.starts_with("tt")).map(str::to_owned);
    let tracked = TrackedTitle {
        imdb: imdb.or_else(|| record.as_ref()?.imdb.clone()),
        kind: kind.to_owned(),
        title: title.name.clone(),
        year: title.release.clone(),
        anime: crate::trackers::anime_of(id),
    };
    let view = if kind == "series" { left_at(title, record.as_deref()) } else { TrackedView::Movie };
    crate::trackers::record_set_aside(app, tracked, view, at);
    Ok(())
}

/// The episode a series was left at: which season of an anime is meant.
fn left_at(title: &Title, record: Option<&MovieProgress>) -> TrackedView {
    let pointed = record.and_then(|record| {
        let episode = record.episodes.get(record.video_id.as_deref()?)?;
        episode.season.zip(episode.number)
    });
    let furthest = || {
        let finished = record?.episodes.values().filter(|episode| episode.finished);
        finished.filter_map(|episode| episode.season.zip(episode.number)).max()
    };
    // `tt1:2:5`, or `kitsu:1:5` for an anime, which has no seasons.
    let account = || {
        let rest = title.watched.as_ref()?.video.as_deref()?.strip_prefix(title.key.id.as_str())?.strip_prefix(':')?;
        let numbers: Vec<u32> = rest.split(':').map(str::parse).collect::<Result<_, _>>().ok()?;
        match numbers[..] {
            [season, number] => Some((season, number)),
            [number] => Some((1, number)),
            _ => None,
        }
    };
    let (season, number) = pointed.or_else(furthest).or_else(account).unwrap_or((1, 1));
    TrackedView::Episode { season, number }
}

/// Takes off each account's own Continue watching what was taken off here. One
/// that cannot be reached is asked again next time; a title played since is left
/// alone. Network work: never on the UI thread.
pub(crate) fn tell_accounts(app: &AppPaths) {
    let owed = heronite_watch_state::set_aside::owed(app);
    if owed.is_empty() {
        return;
    }
    let local = LocalProgress::read(app);
    let http = UreqTransport::new();
    let credentials = StoreCredentials::new(app);
    for (id, provider, at) in owed {
        let played = local.for_title(&provider, &id).and_then(|record| record.last_here()).is_some_and(|last| last > at);
        if let Some(provider) = crate::registry::find(&provider).filter(|_| !played) {
            if let Err(error) = provider.leave_continue(&Ctx { http: &http, credentials: &credentials }, &id) {
                log::warn!("{} still lists {id} to continue: {error:#}", provider.name());
                continue;
            }
            log::info!("{} no longer lists {id} to continue", provider.name());
        }
        if let Err(error) = heronite_watch_state::set_aside::settled(app, &id) {
            log::warn!("watch continuing: {error:#}");
        }
    }
}

/// When the title was last watched on this machine, on the account, or in another
/// app a tracker hears from: one that files it as being watched again says so.
/// A history filled in later is not watching, and moves nothing.
pub(crate) fn last_watched(title: &Title, record: Option<&MovieProgress>) -> Option<DateTime<Utc>> {
    let account = title.watched.as_ref().filter(|seen| account_later(record, seen)).and_then(|seen| seen.at);
    let elsewhere = record.and_then(MovieProgress::standing).filter(|fact| fact.standing == Standing::Watching).map(|fact| fact.since);
    record.and_then(MovieProgress::last_here).max(account).max(elsewhere)
}

/// How many seasons one pass asks the sources about.
pub(crate) const ASKED_AT_ONCE: usize = 6;

/// How long an answer that brought nothing (no source knows it, or none could be
/// reached) stands before the season is asked about again.
const ASK_AGAIN: Duration = Duration::from_secs(60 * 60);

/// The seasons asked about, and when.
static ASKED: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());

/// How long [`bring_next_seasons_if_due`] rests while nothing changed: a season
/// can air, or a page load its show's episodes, without a write it looks at.
const LOOK_AGAIN: Duration = Duration::from_secs(10 * 60);

/// What the last look at the next seasons saw of the records and the library.
type Looked = (Instant, [Option<SystemTime>; 2]);
static LOOKED: Mutex<Option<Looked>> = Mutex::new(None);

/// [`bring_next_seasons`] when something was watched, the library changed, or the
/// last look is old. The caller asks every few seconds, and a look reads the whole
/// library.
pub fn bring_next_seasons_if_due(app: &AppPaths) -> Result<bool> {
    let library = DataPaths::at(app.cache.join(heronite_watch_state::collection::ROOT)).sideload_library();
    let stamps =
        [heronite_watch_state::store::movies_path(app), library].map(|file| std::fs::metadata(file).and_then(|meta| meta.modified()).ok());
    {
        let mut looked = LOOKED.lock().unwrap_or_else(PoisonError::into_inner);
        if looked.as_ref().is_some_and(|(at, seen)| at.elapsed() < LOOK_AGAIN && *seen == stamps) {
            return Ok(false);
        }
        *looked = Some((Instant::now(), stamps));
    }
    bring_next_seasons(app)
}

/// Puts the season after each one watched to its end in the library, once it is
/// out, so [`continuing`] has a title to list. `Ok(true)` when one was added.
///
/// Network work, for a season this machine has not read: never on the UI thread.
pub fn bring_next_seasons(app: &AppPaths) -> Result<bool> {
    let titles = heronite_watch_state::collection::titles(&app.cache.join(heronite_watch_state::collection::ROOT));
    let held: HashSet<&str> = titles.iter().map(|title| title.key.id.as_str()).collect();
    let started: Vec<Title> = titles.iter().filter(|title| title.watched.is_some()).cloned().collect();
    let mut asked = 0;
    let mut added = learn_episodes(app, &started);
    for (_, card) in seasons_after(app, &started, &LocalProgress::read(app)) {
        let Some(reference) = reference_of(&card) else { continue };
        let details = match crate::metadata::kept(app, &reference) {
            Some((details, true)) => Some(details),
            _ if asked == ASKED_AT_ONCE || !ask_now(&card.id) => continue,
            _ => {
                asked += 1;
                crate::metadata::details(app, &reference).unwrap_or_else(|error| {
                    log::warn!("watch continuing: {} could not be asked: {error:#}", card.id);
                    None
                })
            }
        };
        if !held.contains(card.id.as_str()) && details.is_some_and(|details| has_aired(&details, Utc::now())) {
            added |= crate::catalog::adopt_related(app, &card)?;
        }
    }
    Ok(added)
}

/// Whether an episode list came since the library was last read again.
static LEARNED: AtomicBool = AtomicBool::new(false);

/// Loads the episodes of the series watched here or elsewhere whose page nobody
/// opened: without them nothing says whether one is over ([`finished`]). A few in a
/// pass, and the next pass goes on at once. `true` when the last one is in.
fn learn_episodes(app: &AppPaths, started: &[Title]) -> bool {
    let local = LocalProgress::read(app);
    let mut asked = 0;
    for title in started.iter().filter(|title| title.key.kind.as_str() == "series") {
        let id = title.key.id.as_str();
        let Some(provider) = title.providers.first().filter(|_| local.of(title).as_deref().is_some_and(has_finished)) else { continue };
        let reference = TitleRef::new(provider.as_str(), id, "series").named(&title.name, title.release.as_deref());
        if crate::metadata::kept(app, &reference).is_some_and(|(_, fresh)| fresh) {
            continue;
        }
        if asked == ASKED_AT_ONCE {
            *LOOKED.lock().unwrap_or_else(PoisonError::into_inner) = None;
            return false;
        }
        if !ask_now(id) {
            continue;
        }
        asked += 1;
        match crate::metadata::details(app, &reference) {
            Ok(Some(_)) => LEARNED.store(true, Ordering::Relaxed),
            Ok(None) => {}
            Err(error) => log::warn!("watch continuing: the episodes of {id} could not be asked for: {error:#}"),
        }
    }
    LEARNED.swap(false, Ordering::Relaxed)
}

/// Whether a season may be asked about, and that it is.
pub(crate) fn ask_now(id: &str) -> bool {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if asked.get(id).is_some_and(|at| at.elapsed() < ASK_AGAIN) {
        return false;
    }
    asked.insert(id.to_owned(), Instant::now());
    true
}

/// The season after each of `titles` that was watched to its end, with the id of
/// the one watched. A season already started is not one: it is listed, or not, for
/// itself.
fn seasons_after(app: &AppPaths, titles: &[Title], local: &LocalProgress) -> Vec<(String, Related)> {
    let started: HashSet<&str> = titles.iter().map(|title| title.key.id.as_str()).collect();
    let after = |title: &Title| {
        let id = title.key.id.as_str();
        let record = local.of(title).filter(|_| title.key.kind.as_str() == "series")?;
        let details = details_of(app, title.providers.iter().next()?.as_str(), id, "series")?;
        let next = season_after(&details.entries, id).filter(|_| caught_up(&record, &details))?;
        let new = next.card.kind == "series" && !started.contains(next.card.id.as_str());
        new.then(|| (id.to_owned(), next.card.clone()))
    };
    titles.iter().filter_map(after).collect()
}

/// The season after `id` in its show, when each is a title of its own.
pub fn season_after<'a>(entries: &'a [SeasonEntry], id: &str) -> Option<&'a SeasonEntry> {
    let here = entries.iter().position(|entry| entry.card.id == id)?;
    entries.get(here + 1)
}

/// Whether an episode is out. A list without one date says nothing about it, so
/// an announced season is not taken for one to watch.
fn has_aired(details: &TitleDetails, now: DateTime<Utc>) -> bool {
    details.episodes.iter().any(|episode| episode.released.as_deref().is_some_and(|date| !date.trim().is_empty()) && is_out(episode, now))
}

/// What a season's details are kept under: the title its card becomes.
fn reference_of(card: &Related) -> Option<TitleRef> {
    let title = crate::metadata::related_title(card);
    let provider = title.providers.first()?;
    Some(TitleRef::new(provider.as_str(), &card.id, &card.kind).named(&card.name, card.year.as_deref()))
}

fn details_of_card(app: &AppPaths, card: &Related) -> Option<TitleDetails> {
    crate::metadata::kept(app, &reference_of(card)?).map(|(details, _)| details)
}

pub(crate) fn details_of(app: &AppPaths, provider: &str, id: &str, kind: &str) -> Option<TitleDetails> {
    crate::metadata::kept(app, &TitleRef::new(provider, id, kind)).map(|(details, _)| details)
}

fn continues(title: &Title, record: Option<&MovieProgress>, details: impl FnOnce() -> Option<TitleDetails>, now: DateTime<Utc>) -> bool {
    let Some(seen) = &title.watched else { return false };
    let series = title.key.kind.as_str() == "series";
    // The account saw it later than this machine: its position is the one that
    // counts, as it is for the play ([`crate::playback`]).
    let account = account_later(record, seen);
    if series && set_aside(record, seen) {
        return false;
    }
    let account_stopped = account && seen.position_ms > 0 && !ended(seen.position_ms, seen.duration_ms);
    if account_stopped {
        return true;
    }
    let Some(record) = record else {
        // Ended there: a film is over, and a series has the episodes after it.
        if !series || seen.position_ms == 0 {
            return false;
        }
        let details = details().filter(|details| !details.episodes.is_empty());
        return match (details, seen.video.as_deref()) {
            (Some(details), Some(video)) if details.episode_with_id(video).is_some() => {
                episode_after(None, &details.episodes, video, now).is_some()
            }
            _ => true,
        };
    };
    if !series {
        return !account && record.spot(None, None, None).is_some_and(|spot| spot.resume_ms().is_some());
    }
    // The same account write that follows a play here lands a moment later, so the
    // episode is this record's either way.
    if stopped_in(record).is_some() {
        return true;
    }
    if !record.episodes.values().any(|episode| episode.finished) {
        return false;
    }
    match details().filter(|details| !details.episodes.is_empty()) {
        Some(details) => next_episode(record, &details.episodes, now).is_some(),
        None => match record.standing() {
            Some(fact) if record.last_here().is_none_or(|here| fact.since > here) => fact.standing == Standing::Watching,
            _ => record.last_here().is_some(),
        },
    }
}

/// Whether the account's word on a title is later than this machine's record.
fn account_later(record: Option<&MovieProgress>, seen: &Watched) -> bool {
    record.is_none_or(|record| seen.at.is_some_and(|at| at > record.last_seen()))
}

/// Whether a tracker has the series on hold or dropped, and nothing of it was
/// watched here or on the account since it said so.
fn set_aside(record: Option<&MovieProgress>, seen: &Watched) -> bool {
    let Some((record, fact)) = record.and_then(|record| Some((record, record.standing()?))) else { return false };
    let account = seen.at.filter(|_| account_later(Some(record), seen));
    let since = record.last_here().max(account);
    matches!(fact.standing, Standing::OnHold | Standing::Dropped) && since.is_none_or(|at| fact.since > at)
}

/// The episode a series was left part-way through.
pub(crate) fn stopped_in(record: &MovieProgress) -> Option<&str> {
    let video = record.video_id.as_deref()?;
    let episode = record.episodes.get(video)?;
    record.spot(Some(video), episode.season, episode.number)?.resume_ms().map(|_| video)
}

/// What Play starts on a series that was started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoesOn {
    /// The episode's id.
    pub video: String,
    /// It was watched to its end already and nothing newer is out: playing it is
    /// watching it again, not going on.
    pub again: bool,
}

/// Where a series goes on, from the record kept here and what the account saw;
/// `None` for one nobody started.
pub fn goes_on(record: Option<&MovieProgress>, seen: Option<&Watched>, details: &TitleDetails) -> Option<GoesOn> {
    let video = resumes_at(record, seen, details)?;
    let account = seen.filter(|seen| account_later(record, seen) && seen.position_ms > 1 && seen.video.as_deref() == Some(video.as_str()));
    let again = match account {
        Some(seen) => ended(seen.position_ms, seen.duration_ms),
        None => record.is_some_and(|record| {
            let episode = details.episode_with_id(&video);
            let known = episode.and_then(|episode| record.episode(&episode.id, episode.season, episode.number));
            stopped_in(record) != Some(video.as_str()) && known.is_some_and(|known| known.finished)
        }),
    };
    Some(GoesOn { video, again })
}

/// The episode a series' page opens on, from everything the library knows: the
/// record kept here, and what the account saw (`seen`) when that is later — a
/// series followed on another device has no record of its own here.
fn resumes_at(record: Option<&MovieProgress>, seen: Option<&Watched>, details: &TitleDetails) -> Option<String> {
    let here = || record.and_then(|record| opens_on(record, details));
    let Some(seen) = seen.filter(|seen| account_later(record, seen)) else { return here() };
    let Some(episode) = seen.video.as_deref().and_then(|video| details.episode_with_id(video)) else { return here() };
    if ended(seen.position_ms, seen.duration_ms) {
        let next = episode_after(record, &details.episodes, &episode.id, Utc::now()).unwrap_or(episode);
        return Some(next.id.clone());
    }
    // Only pointed at there (Stremio's way to list the next one), and watched here.
    let watched = record.and_then(|record| record.episode(&episode.id, episode.season, episode.number)).is_some_and(|known| known.finished);
    if watched && seen.position_ms <= 1 {
        return here();
    }
    Some(episode.id.clone())
}

/// The first episode after `video` that is out and not watched.
fn episode_after<'a>(record: Option<&MovieProgress>, episodes: &'a [Episode], video: &str, now: DateTime<Utc>) -> Option<&'a Episode> {
    let watched = |episode: &Episode| {
        record.and_then(|record| record.episode(&episode.id, episode.season, episode.number)).is_some_and(|known| known.finished)
    };
    let mut order: Vec<&Episode> = episodes.iter().filter(|episode| episode.season > 0).collect();
    order.sort_by_key(|episode| (episode.season, episode.number));
    let last = order.iter().position(|episode| episode.id == video)?;
    order.into_iter().skip(last + 1).find(|episode| is_out(episode, now) && !watched(episode))
}

/// The episode that follows `video` once that is watched.
pub fn follows(record: Option<&MovieProgress>, details: &TitleDetails, video: &str) -> Option<String> {
    episode_after(record, &details.episodes, video, Utc::now()).map(|episode| episode.id.clone())
}

/// The episode a series' page opens on: the one left part-way, else the next one
/// to watch, else the last one played.
pub fn opens_on(record: &MovieProgress, details: &TitleDetails) -> Option<String> {
    let next = || next_episode(record, &details.episodes, Utc::now()).map(|episode| episode.id.as_str());
    stopped_in(record).or_else(next).or(record.video_id.as_deref()).map(str::to_owned)
}

/// Whether everything out was watched: what is left of the show, if anything, is
/// another title (an anime's next season).
pub fn caught_up(record: &MovieProgress, details: &TitleDetails) -> bool {
    !details.episodes.is_empty()
        && stopped_in(record).is_none()
        && record.episodes.values().any(|episode| episode.finished)
        && next_episode(record, &details.episodes, Utc::now()).is_none()
}

/// The episode to play after the last one watched: the first after it that is out
/// and not watched. "The last" is the one the record points at when that is
/// watched, else the furthest one is. Specials (season 0) are never next.
fn next_episode<'a>(record: &MovieProgress, episodes: &'a [Episode], now: DateTime<Utc>) -> Option<&'a Episode> {
    let watched = |episode: &Episode| record.episode(&episode.id, episode.season, episode.number).is_some_and(|record| record.finished);
    let mut order: Vec<&Episode> = episodes.iter().filter(|episode| episode.season > 0).collect();
    order.sort_by_key(|episode| (episode.season, episode.number));
    let pointed = order.iter().position(|episode| record.video_id.as_deref() == Some(episode.id.as_str()) && watched(episode));
    let last = pointed.or_else(|| order.iter().rposition(|episode| watched(episode)))?;
    episode_after(Some(record), episodes, &order[last].id, now)
}

/// How many episodes of a series are watched, and how many are out (specials left
/// aside); `None` when its episodes are not known.
pub(crate) fn tally(record: &MovieProgress, details: &TitleDetails, now: DateTime<Utc>) -> Option<(usize, usize)> {
    let watched = |episode: &&Episode| record.episode(&episode.id, episode.season, episode.number).is_some_and(|known| known.finished);
    let out: Vec<&Episode> = details.episodes.iter().filter(|episode| episode.season > 0 && is_out(episode, now)).collect();
    (!out.is_empty()).then(|| (out.iter().copied().filter(watched).count(), out.len()))
}

/// Whether an episode has aired; one without a date is taken to have.
fn is_out(episode: &Episode, now: DateTime<Utc>) -> bool {
    let Some(date) = episode.released.as_deref().map(str::trim).filter(|date| !date.is_empty()) else { return true };
    if let Ok(at) = DateTime::parse_from_rfc3339(date) {
        return at <= now;
    }
    date.get(..10).and_then(|day| day.parse::<chrono::NaiveDate>().ok()).is_none_or(|day| day <= now.date_naive())
}

/// What the provider's account is told once an episode has ended: the next one,
/// at its beginning, or nothing left to resume. Without the episode list the
/// position goes as it is. The record kept here is not changed.
pub(crate) fn move_on(app: &AppPaths, kind: &str, progress: &mut MovieProgress) {
    if kind != "series" || !ended(progress.position_ms, progress.duration_ms) {
        return;
    }
    let Some(details) = details_of(app, &progress.provider, &progress.id, kind).filter(|details| !details.episodes.is_empty()) else {
        return;
    };
    match next_episode(progress, &details.episodes, Utc::now()) {
        // One, not zero: Stremio's own way to list an episode not started yet.
        Some(next) => {
            progress.position_ms = 1;
            progress.video_id = Some(next.id.clone());
        }
        None => progress.position_ms = 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::title::{ProviderId, TitleKey};
    use heronite_watch_core::types::{EpisodeProgress, Origin, StandingFact};

    const HOUR: u64 = 3_600_000;

    fn now() -> DateTime<Utc> {
        "2026-12-23T12:00:00Z".parse().unwrap()
    }

    fn title(kind: &str, at: DateTime<Utc>, position_ms: u64) -> Title {
        let mut title = Title::new(TitleKey::of_source(kind, "tt1", &ProviderId::declared("stremio")), "A Title");
        title.watched = Some(Watched { at: Some(at), minutes: 0.0, position_ms, duration_ms: HOUR, finished: false, video: None });
        title
    }

    fn film(position_ms: u64, finished: bool) -> MovieProgress {
        MovieProgress { id: "tt1".into(), position_ms, duration_ms: HOUR, updated_at: now(), finished, ..Default::default() }
    }

    fn show(watched: &[u32], pointer: u32) -> MovieProgress {
        let mut record = film(HOUR, false);
        for number in watched {
            let episode = EpisodeProgress {
                position_ms: HOUR,
                duration_ms: HOUR,
                finished: true,
                season: Some(1),
                number: Some(*number),
                ..Default::default()
            };
            record.episodes.insert(format!("tt1:1:{number}"), episode);
        }
        record.video_id = Some(format!("tt1:1:{pointer}"));
        record
    }

    fn episodes(dates: &[&str]) -> Option<TitleDetails> {
        let episode = |(at, date): (usize, &&str)| Episode {
            id: format!("tt1:1:{}", at + 1),
            season: 1,
            number: at as u32 + 1,
            released: Some((*date).to_owned()),
            ..Episode::default()
        };
        Some(TitleDetails { episodes: dates.iter().enumerate().map(episode).collect(), ..TitleDetails::default() })
    }

    #[test]
    fn a_film_leaves_when_it_ends_or_is_marked() {
        let lists = |record: MovieProgress| continues(&title("movie", now(), record.position_ms), Some(&record), || None, now());
        assert!(lists(film(HOUR / 2, false)));
        assert!(lists(film(HOUR * 80 / 100, true)), "watched, with its ending still to see");
        assert!(!lists(film(HOUR * 95 / 100, true)), "the credits");
        assert!(!lists(film(HOUR, true)), "marked by hand");
        assert!(!lists(film(0, false)), "a mark taken back is not a start");
        assert!(lists(film(HOUR / 5, true)), "a rewatch left part-way");
        assert!(!lists(MovieProgress { origin: Origin::Imported, ..film(HOUR / 5, true) }), "a tracker says it was watched");
    }

    #[test]
    fn the_accounts_later_word_on_a_film_wins() {
        let later = now() + chrono::Duration::hours(1);
        let half_here = film(HOUR / 2, false);
        assert!(!continues(&title("movie", later, HOUR), Some(&half_here), || None, now()), "ended on the phone");
        assert!(continues(&title("movie", later, HOUR / 4), Some(&film(HOUR, true)), || None, now()), "started again there");
        assert!(continues(&title("movie", later, HOUR / 4), None, || None, now()));
        assert!(!continues(&title("movie", later, HOUR), None, || None, now()));
    }

    #[test]
    fn a_series_leaves_after_its_last_episode_and_not_before() {
        let aired = ["2026-01-01", "2026-01-08", "2026-01-15"];
        let lists = |record: &MovieProgress, details: Option<TitleDetails>| {
            continues(&title("series", now(), HOUR), Some(record), move || details, now())
        };
        assert!(lists(&show(&[1], 1), episodes(&aired)), "another one is out");
        assert!(!lists(&show(&[1, 2, 3], 3), episodes(&aired)));
        assert!(!lists(&show(&[3], 3), episodes(&aired)), "skipping the first ones does not keep it");
        assert!(!lists(&show(&[1, 2], 2), episodes(&["2026-01-01", "2026-01-08", "2027-01-15"])), "the next is not out");
        assert!(lists(&show(&[1, 2, 3], 3), None), "nobody knows its episodes");
        assert!(!lists(&show(&[], 1), episodes(&aired)), "a mark taken back is not a start");

        let mut stopped = show(&[1, 2], 3);
        let half = EpisodeProgress { position_ms: HOUR / 2, duration_ms: HOUR, season: Some(1), number: Some(3), ..Default::default() };
        stopped.episodes.insert("tt1:1:3".into(), half);
        assert!(lists(&stopped, episodes(&aired)), "part-way through the last");

        let synced = title("series", now() + chrono::Duration::seconds(2), HOUR);
        assert!(!continues(&synced, Some(&show(&[1, 2, 3], 3)), || episodes(&aired), now()), "the account's copy of the same play");
    }

    /// `show`, as an import wrote it: nothing of it was watched here.
    fn history(watched: &[u32]) -> MovieProgress {
        let mut record = MovieProgress { video_id: None, position_ms: 0, duration_ms: 0, ..show(watched, 0) };
        for episode in record.episodes.values_mut() {
            episode.origin = Origin::Imported;
            episode.updated_at = now();
            episode.remote_updated_at = Some(now() - chrono::Duration::days(900));
        }
        record
    }

    fn filed(mut record: MovieProgress, standing: Standing, since: DateTime<Utc>) -> MovieProgress {
        record.standings.insert("simkl".into(), StandingFact { standing, since });
        record
    }

    #[test]
    fn an_imported_history_is_not_something_to_go_on_with() {
        let lists = |record: &MovieProgress, details| continues(&title("series", now(), 0), Some(record), move || details, now());
        let aired = ["2026-01-01", "2026-01-08"];
        assert!(!lists(&history(&[1]), None), "nobody says it is being watched");
        assert!(lists(&history(&[1]), episodes(&aired)), "until its episodes show one left");
        assert!(lists(&filed(history(&[1]), Standing::Watching, now()), None));
        assert!(!lists(&filed(history(&[1]), Standing::Completed, now()), None));
        assert!(lists(&show(&[1], 1), None), "watched here");
    }

    #[test]
    fn a_series_is_over_when_nothing_out_is_left() {
        let over = |record: &MovieProgress, details| is_over(&title("series", record.last_seen(), 0), Some(record), move || details, now());
        let aired = ["2026-01-01", "2026-01-08"];
        assert!(!over(&show(&[1], 1), episodes(&aired)), "one is left");
        assert!(over(&show(&[1, 2], 2), episodes(&aired)));
        assert!(over(&show(&[1, 2], 2), episodes(&["2026-01-01", "2026-01-08", "2099-01-01"])), "until the next one airs");
        assert!(over(&history(&[1, 2]), episodes(&aired)), "wherever it was watched");
        assert!(!over(&show(&[3], 3), episodes(&["2026-01-01", "2026-01-08", "2026-01-15"])), "the newest one alone is not the show");
        assert!(!over(&show(&[1, 2], 2), None), "its episodes are not known");
        assert!(over(&filed(history(&[1]), Standing::Completed, now()), None), "the tracker's word stands in for them");
        assert!(!over(&filed(history(&[1]), Standing::Dropped, now()), None));
        assert!(!over(&show(&[], 1), episodes(&aired)), "nothing was watched to its end");
    }

    #[test]
    fn play_goes_on_and_says_when_it_would_be_the_same_episode_again() {
        let details = episodes(&["2026-01-01", "2026-01-08"]).expect("two episodes");
        let first = details.episodes[0].id.clone();
        let last = details.episodes[1].id.clone();
        assert_eq!(goes_on(None, None, &details), None, "nobody started it");
        let next = goes_on(Some(&show(&[1], 1)), None, &details);
        assert_eq!(next, Some(GoesOn { video: last.clone(), again: false }), "the one after the last watched");
        let over = goes_on(Some(&show(&[1, 2], 2)), None, &details);
        assert_eq!(over, Some(GoesOn { video: last, again: true }), "nothing newer is out");
        let elsewhere = Watched {
            at: Some(now()),
            minutes: 0.0,
            position_ms: HOUR / 2,
            duration_ms: HOUR,
            finished: false,
            video: Some(first.clone()),
        };
        assert_eq!(goes_on(None, Some(&elsewhere), &details), Some(GoesOn { video: first, again: false }), "left part-way on the account");
    }

    #[test]
    fn a_dropped_series_stays_out_until_it_is_watched_again() {
        let aired = || episodes(&["2026-01-01", "2026-01-08"]);
        let later = now() + chrono::Duration::hours(1);
        let lists = |record: &MovieProgress, at| continues(&title("series", at, HOUR / 2), Some(record), aired, now());
        for standing in [Standing::Dropped, Standing::OnHold] {
            assert!(!lists(&filed(history(&[1]), standing, now()), now() - chrono::Duration::days(900)));
            assert!(!lists(&filed(show(&[1], 1), standing, later), now()), "said after the last play here");
            assert!(lists(&filed(show(&[1], 1), standing, now() - chrono::Duration::days(1)), now()), "played here since");
            assert!(lists(&filed(show(&[1], 1), standing, now()), later), "or on the phone");
        }
    }

    #[test]
    fn a_series_opens_where_another_device_left_it() {
        let details = episodes(&["2026-01-01", "2026-01-08", "2026-01-15"]).unwrap();
        let seen = |number: u32, position_ms: u64| Watched {
            at: Some(now()),
            position_ms,
            duration_ms: HOUR,
            video: Some(format!("tt1:1:{number}")),
            ..Watched::default()
        };
        let at = |number: u32| Some(format!("tt1:1:{number}"));
        assert_eq!(resumes_at(None, Some(&seen(2, HOUR / 2)), &details), at(2), "half-way, and nothing kept here");
        assert_eq!(resumes_at(None, Some(&seen(2, HOUR)), &details), at(3), "ended there");
        assert_eq!(resumes_at(None, Some(&seen(3, HOUR)), &details), at(3), "nothing after it");
        assert_eq!(resumes_at(Some(&history(&[1])), Some(&seen(2, HOUR / 2)), &details), at(2), "an old import is not later");
        assert_eq!(resumes_at(Some(&history(&[1, 2])), Some(&seen(1, 1)), &details), at(3), "only pointed at, and watched here");
        let older = Watched { at: Some(now() - chrono::Duration::days(1)), ..seen(1, HOUR / 2) };
        assert_eq!(resumes_at(Some(&show(&[1, 2], 2)), Some(&older), &details), at(3), "this machine's word is the later one");
        assert_eq!(resumes_at(None, None, &details), None);
    }

    #[test]
    fn a_series_opens_where_it_was_left_or_on_the_next_episode() {
        let details = episodes(&["2026-01-01", "2026-01-08", "2026-01-15"]).unwrap();
        let opens = |record: &MovieProgress| (opens_on(record, &details), caught_up(record, &details));
        let at = |number: u32| Some(format!("tt1:1:{number}"));
        assert_eq!(opens(&show(&[1], 1)), (at(2), false), "the first was watched");
        assert_eq!(opens(&MovieProgress { video_id: None, ..show(&[1, 2], 0) }), (at(3), false), "watched elsewhere, nothing played here");
        assert_eq!(opens(&show(&[1, 2, 3], 3)), (at(3), true), "nothing after the last");
        assert_eq!(opens(&show(&[], 2)), (at(2), false), "nothing watched yet");

        let mut stopped = show(&[1], 2);
        let half = EpisodeProgress { position_ms: HOUR / 2, duration_ms: HOUR, season: Some(1), number: Some(2), ..Default::default() };
        stopped.episodes.insert("tt1:1:2".into(), half);
        assert_eq!(opens(&stopped), (at(2), false));
    }

    #[test]
    fn a_watched_season_gives_its_place_to_the_next_once_it_airs() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let provider = ProviderId::declared("stremio");
        let root = app.cache.join(heronite_watch_state::collection::ROOT);
        let entry = |season: u32| SeasonEntry {
            season,
            card: Related {
                id: format!("anilist:{season}"),
                kind: "series".into(),
                name: format!("Season {season}"),
                ..Related::default()
            },
            ..SeasonEntry::default()
        };
        let keep = |id: &str, dates: &[&str]| {
            let details = TitleDetails { entries: vec![entry(1), entry(2)], ..episodes(dates).unwrap() };
            let cache = app.cache.join(heronite_watch_state::details::ROOT);
            let reference = TitleRef::new("stremio", id, "series");
            heronite_watch_state::details::write(&cache, &reference, &crate::metadata::sources_key(&app), &details, Utc::now()).unwrap();
        };
        let first = Title { watched: title("series", now(), HOUR).watched, ..crate::metadata::related_title(&entry(1).card) };
        assert!(first.providers.contains(&provider));
        heronite_watch_state::collection::adopt(&root, &first, heronite_watch_core::title::RailMark::feed("anilist", "opened")).unwrap();
        let record = MovieProgress { id: "anilist:1".into(), provider: "stremio".into(), ..show(&[1, 2], 2) };
        heronite_watch_state::store::update_movies(&app, |movies| {
            heronite_watch_state::store::upsert_progress(movies, record);
            Ok(())
        })
        .unwrap();
        let listed = || continuing(&app, std::slice::from_ref(&first));

        keep("anilist:1", &["2025-01-01", "2025-01-08"]);
        keep("anilist:2", &["2999-01-01"]);
        assert!(!bring_next_seasons(&app).unwrap(), "announced, not out");
        assert!(listed().is_empty());

        keep("anilist:2", &["2026-01-01", "2999-01-08"]);
        assert!(bring_next_seasons(&app).unwrap());
        assert!(!bring_next_seasons(&app).unwrap(), "once");
        assert!(heronite_watch_state::collection::titles(&root).iter().any(|title| title.key.id.as_str() == "anilist:2"));
        assert_eq!(listed(), HashMap::from([("anilist:2".to_owned(), "anilist:1".to_owned())]), "in the place of the first");

        let second = Title { watched: first.watched.clone(), ..crate::metadata::related_title(&entry(2).card) };
        let both = continuing(&app, &[first.clone(), second]);
        assert!(!both.values().any(|from| from == "anilist:1"), "once started it is there for itself: {both:?}");
    }

    #[test]
    fn a_title_taken_off_stays_off_until_it_is_watched_again() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let keep = |record: MovieProgress| {
            heronite_watch_state::store::update_movies(&app, |movies| {
                heronite_watch_state::store::upsert_progress(movies, MovieProgress { provider: "stremio".into(), ..record });
                Ok(())
            })
            .unwrap();
        };
        let half = title("movie", now(), HOUR / 2);
        let listed = |title: &Title| continuing(&app, std::slice::from_ref(title)).contains_key("tt1");

        keep(film(HOUR / 2, false));
        assert!(listed(&half));
        heronite_watch_state::set_aside::remove(&app, "tt1", Some("stremio"), now() + chrono::Duration::minutes(1)).unwrap();
        assert_eq!(heronite_watch_state::set_aside::owed(&app).len(), 1, "its account is still to be told");
        assert!(!listed(&half), "taken off");
        assert_eq!(LocalProgress::read(&app).of(&half).unwrap().position_ms, HOUR / 2, "where it was left is kept");

        assert!(listed(&title("movie", now() + chrono::Duration::hours(1), HOUR / 2)), "played on the phone since");
        keep(MovieProgress { updated_at: now() + chrono::Duration::hours(1), ..film(HOUR / 2, false) });
        assert!(listed(&half), "played here since");
    }

    #[test]
    fn a_series_taken_off_comes_back_when_a_tracker_says_it_is_watched_again() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let keep = |standing, since| {
            let record = MovieProgress { provider: "stremio".into(), ..filed(show(&[1], 1), standing, since) };
            heronite_watch_state::store::update_movies(&app, |movies| {
                heronite_watch_state::store::upsert_progress(movies, record);
                Ok(())
            })
            .unwrap();
        };
        let after = |minutes| now() + chrono::Duration::minutes(minutes);
        let series = title("series", now(), 0);
        let listed = || continuing(&app, std::slice::from_ref(&series)).contains_key("tt1");
        keep(Standing::Watching, now());
        assert!(listed());
        heronite_watch_state::set_aside::remove(&app, "tt1", None, after(1)).unwrap();
        assert!(!listed(), "it was being watched before that");
        keep(Standing::OnHold, after(2));
        assert!(!listed(), "our own word coming back");
        keep(Standing::Watching, after(60));
        assert!(listed(), "gone on with in another app");
    }

    #[test]
    fn what_is_left_says_which_season() {
        let at = |season, number| TrackedView::Episode { season, number };
        let series = |id: &str, video: Option<&str>| {
            let mut series = Title::new(TitleKey::of_source("series", id, &ProviderId::declared("stremio")), "A Show");
            series.watched = Some(Watched { video: video.map(str::to_owned), ..Watched::default() });
            series
        };
        assert_eq!(left_at(&series("tt1", None), Some(&show(&[1, 2], 2))), at(1, 2));
        assert_eq!(left_at(&series("tt1", None), Some(&history(&[1, 2, 3]))), at(1, 3), "only imported: the furthest");
        assert_eq!(left_at(&series("tt1", Some("tt1:2:5")), None), at(2, 5), "only the account knows");
        assert_eq!(left_at(&series("kitsu:1", Some("kitsu:1:5")), None), at(1, 5));
        assert_eq!(left_at(&series("tt1", None), None), at(1, 1));
    }

    #[test]
    fn the_season_after_the_last_one_is_none() {
        let entry = |id: &str| SeasonEntry { card: Related { id: id.into(), ..Related::default() }, ..SeasonEntry::default() };
        let show = [entry("anilist:1"), entry("anilist:2")];
        assert_eq!(season_after(&show, "anilist:1").map(|next| next.card.id.as_str()), Some("anilist:2"));
        assert_eq!(season_after(&show, "anilist:2"), None);
        assert_eq!(season_after(&show, "anilist:9"), None, "another show's");
    }

    #[test]
    fn the_account_moves_to_the_next_episode_or_has_nothing_left() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let mut unknown = MovieProgress { provider: "stremio".into(), ..show(&[1], 1) };
        move_on(&app, "series", &mut unknown);
        assert_eq!(unknown.position_ms, HOUR, "no list, no guess");

        let reference = TitleRef::new("stremio", "tt1", "series");
        let root = app.cache.join(heronite_watch_state::details::ROOT);
        let details = episodes(&["2026-01-01", "2026-01-08"]).unwrap();
        heronite_watch_state::details::write(&root, &reference, &crate::metadata::sources_key(&app), &details, Utc::now()).unwrap();
        let mut first = MovieProgress { provider: "stremio".into(), ..show(&[1], 1) };
        move_on(&app, "series", &mut first);
        assert_eq!((first.position_ms, first.video_id.as_deref()), (1, Some("tt1:1:2")));
        let mut last = MovieProgress { provider: "stremio".into(), ..show(&[1, 2], 2) };
        move_on(&app, "series", &mut last);
        assert_eq!((last.position_ms, last.video_id.as_deref()), (0, Some("tt1:1:2")));
    }
}
