//! Playback: a provider's streams, its resolved URL and the player.
//!
//! `streams` resolves a title through the provider that owns it and sorts the
//! result for the picker. `play` asks the provider for the URL, hands it to mpv
//! and records the position. Everything here is blocking: the app calls
//! `streams` on a background task and `play` on its own thread, and flips
//! `stop` to end a session.

use std::sync::atomic::AtomicBool;

use anyhow::{anyhow, Result};
use chrono::Utc;
use heronite_data::paths::AppPaths;

use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::progress::{finished, Spot};
use heronite_watch_core::provider::{Ctx, ResolvedStream, WatchProvider};
use heronite_watch_core::rank::{self, Taste};
use heronite_watch_core::types::{MovieProgress, Origin, StreamChoice};
use heronite_watch_player::player::PlaybackOutcome;
#[cfg(unix)]
use heronite_watch_player::player::{MpvSession, PlayRequest};
use heronite_watch_state::store;
use heronite_watch_state::store::StoreCredentials;
#[cfg(unix)]
use url::Url;

mod session;

use crate::registry;

/// What to play: one normalized stream of a title.
#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackRequest {
    /// The provider that owns the title, as `GameInfo.runner` names it.
    pub provider: String,
    /// The IMDb id, when the title has one: kept with the record so it can be
    /// matched after a provider renames its own ids.
    pub imdb: Option<String>,
    /// The provider's id for the title, also the local progress key.
    pub id: String,
    /// `movie` or `series`.
    pub kind: String,
    /// The episode being played, when the title is a series. The progress
    /// record stays keyed by `id`; this is what resumes, and what the provider
    /// stores as the record's `video_id`.
    pub video_id: Option<String>,
    /// The episode's season and number, when the page knew them: kept with the
    /// record and the session, so a tracker asks for what Simkl wants instead of
    /// parsing the provider's id.
    pub season: Option<u32>,
    pub number: Option<u32>,
    /// What mpv's window and the desktop panels call it: the episode, when the
    /// page picked one.
    pub title: String,
    /// The title as the library names it — the film, or the show — and its year:
    /// what a tracker records, where `title` may name the episode.
    pub name: String,
    pub year: Option<String>,
    pub stream: StreamChoice,
}

/// The tallest picture a trailer is resolved at: full HD, which is what a
/// thirty-second clip deserves. Its source offers more, and decoding it costs more
/// than the clip is worth.
const TRAILER_MAX_HEIGHT: u32 = 1080;

/// Plays a trailer in mpv, and keeps nothing: no progress record, no session,
/// no tracker event — a trailer is not something a person is watching.
pub fn play_trailer(url: &str, title: Option<&str>, stop: &AtomicBool, showing: &mut dyn FnMut()) -> Result<()> {
    let mut shown = false;
    play_page(url, title.unwrap_or_default(), None, TRAILER_MAX_HEIGHT, stop, &mut |_| {
        if !std::mem::replace(&mut shown, true) {
            showing();
        }
    })?;
    Ok(())
}

/// Plays a video's web page in mpv, no taller than `lines` (`0`: the best there is).
///
/// The page goes to mpv as it is (YouTube today), and mpv resolves it through
/// yt-dlp, which the bootstrap installs. The player's own policy still applies:
/// it must be an https page and may not look like an option.
#[cfg(unix)]
pub(crate) fn play_page(
    url: &str,
    title: &str,
    start_ms: Option<u64>,
    lines: u32,
    stop: &AtomicBool,
    report: &mut dyn FnMut(&PlaybackOutcome),
) -> Result<PlaybackOutcome> {
    use heronite_watch_player::player::Quality;
    let url = Url::parse(url.trim()).map_err(|error| anyhow!("the video's address: {error}"))?;
    let mpv = heronite_watch_player::player::find_mpv().ok_or_else(|| anyhow!("mpv is not installed."))?;
    let gamepad = heronite_watch_player::player::gamepad_supported(&mpv);
    let play = PlayRequest {
        url,
        origin: heronite_watch_core::provider::StreamOrigin::Remote,
        start_ms,
        title: Some(title.to_owned()).filter(|title| !title.is_empty()),
        quality: if lines == 0 { Quality::Best } else { Quality::AtMost(lines) },
    };
    let mut session = MpvSession::start(&mpv, &play, gamepad)?;
    session.wait_until(stop, report)
}

/// Playing is Linux-only, like every session here.
#[cfg(not(unix))]
pub(crate) fn play_page(
    _url: &str,
    _title: &str,
    _start_ms: Option<u64>,
    _lines: u32,
    _stop: &AtomicBool,
    _report: &mut dyn FnMut(&PlaybackOutcome),
) -> Result<PlaybackOutcome> {
    anyhow::bail!("Playback is only available on Linux.")
}

/// The time spent on a web video, for the session log.
pub(crate) fn record_video(app: &AppPaths, id: &str, title: &str, started_at: chrono::DateTime<Utc>, from: u64, outcome: &PlaybackOutcome) {
    let request = PlaybackRequest {
        provider: "youtube".into(),
        imdb: None,
        id: id.to_owned(),
        kind: heronite_watch_stats::VIDEO.into(),
        video_id: None,
        season: None,
        number: None,
        title: title.to_owned(),
        name: title.to_owned(),
        year: None,
        stream: StreamChoice::default(),
    };
    session::record(app, &request, started_at, from, outcome);
}

/// The playable streams of a title, best first.
///
/// Every ask is logged here, once: a title with nothing to play is a warning
/// (it is what the person sees), a found list is info with its size, and the
/// per-addon detail behind either is the provider's own (`debug`).
///
/// `early` hears, at most once, the streams known while a slow addon is still
/// being waited for; the answer starts with the same ones.
///
/// `title` is the title's own id where `id` may be an episode's: what last played
/// it, and the person's settings, decide the order (`heronite_watch_core::rank`).
pub fn streams(
    app: &AppPaths,
    provider: &str,
    kind: &str,
    id: &str,
    title: &str,
    early: &mut dyn FnMut(&[StreamChoice]),
) -> Result<Vec<StreamChoice>> {
    if let Err(error) = enabled(app, provider) {
        log::warn!("watch streams: {provider} is off: {error:#}");
        return Err(error);
    }
    let http = UreqTransport::with_limits(ADDON_WAIT, 8 << 20);
    let ids = crate::stream_ids::of(&UreqTransport::with_limits(IDS_WAIT, 8 << 20), kind, id);
    let taste = Taste {
        lines: heronite_watch_state::settings::read(app).stream_lines,
        last: heronite_watch_state::chosen::last(app, provider, kind, title),
    };
    let answer = in_order(&taste, early, |early| streams_by(&http, app, provider, kind, &ids, early));
    match &answer {
        Ok(streams) if streams.is_empty() => log::warn!("watch streams: {provider}:{kind}:{id} — no stream"),
        Ok(streams) => log::info!("watch streams: {provider}:{kind}:{id} — {} stream(s)", streams.len()),
        Err(error) => log::warn!("watch streams: {provider}:{kind}:{id} could not be asked: {error:#}"),
    }
    answer
}

/// What `ask` answers, best first. The streams it gave `early` keep their rows;
/// what came after them is ordered under them.
fn in_order(
    taste: &Taste,
    early: &mut dyn FnMut(&[StreamChoice]),
    ask: impl FnOnce(&mut dyn FnMut(&[StreamChoice])) -> Result<Vec<StreamChoice>>,
) -> Result<Vec<StreamChoice>> {
    let mut shown: Vec<StreamChoice> = Vec::new();
    let mut found = ask(&mut |streams| {
        shown = streams.to_vec();
        rank::order(&mut shown, taste);
        early(&shown);
    })?;
    let mut late = found.split_off(shown.len().min(found.len()));
    rank::order(&mut late, taste);
    shown.extend(late);
    Ok(shown)
}

/// Whether Settings → Watch → Sources lets `provider` be asked for streams. Its
/// account and rails stay either way: only playback is gated.
pub fn enabled(app: &AppPaths, provider: &str) -> Result<()> {
    let settings = heronite_watch_state::settings::read(app);
    if settings.stream_providers.iter().any(|id| id == provider) {
        return Ok(());
    }
    anyhow::bail!("{provider} is turned off in Settings → Watch → Sources (Streams).")
}

/// [`streams`] with an injected transport, for tests.
pub fn streams_with(http: &dyn Transport, app: &AppPaths, provider: &str, kind: &str, id: &str) -> Result<Vec<StreamChoice>> {
    streams_by(http, app, provider, kind, &[id.to_owned()], &mut |_| {})
}

fn streams_by(
    http: &dyn Transport,
    app: &AppPaths,
    provider: &str,
    kind: &str,
    ids: &[String],
    early: &mut dyn FnMut(&[StreamChoice]),
) -> Result<Vec<StreamChoice>> {
    let credentials = StoreCredentials::new(app);
    let ctx = Ctx { http, credentials: &credentials };
    registry::find(provider).ok_or_else(|| anyhow!("Unknown Watch provider: {provider}"))?.streams_by(&ctx, kind, ids, early)
}

/// What [`play`] tells its caller on the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Moment {
    /// The picture is up.
    Showing,
    /// Only minutes are left of it: time to look for what follows. Said once.
    NearlyOver,
    /// The player closed and this machine's records are written. The account is
    /// told next, which nothing on screen has to wait for.
    Saved(PlaybackOutcome),
}

/// Plays `request` to the end (or until `stop`), then records the position.
/// `heard` is told, on this thread, how far it is. Blocking: the caller owns a
/// thread.
pub fn play(app: &AppPaths, request: &PlaybackRequest, stop: &AtomicBool, heard: &mut dyn FnMut(Moment)) -> Result<PlaybackOutcome> {
    enabled(app, &request.provider)?;
    let http = UreqTransport::with_limits(std::time::Duration::from_secs(20), crate::library::ANSWER_BYTES);
    let credentials = StoreCredentials::new(app);
    let ctx = Ctx { http: &http, credentials: &credentials };
    let provider = registry::find(&request.provider).ok_or_else(|| anyhow!("Unknown Watch provider: {}", request.provider))?;
    let local = store::progress_for(&store::read_movies(app), provider.id(), &request.id).cloned();
    // Asked while the stream resolves: the account's own record is another request.
    // Not between two episodes: what was just played here is the latest there is.
    let remote = (!just_played(local.as_ref(), Utc::now())).then(|| remote_record(app, provider, &request.id));
    let resolved = provider.resolve(&ctx, &request.stream, request.season.zip(request.number))?;
    // What the account said at the last refresh is the answer when it has none now.
    let remote = remote.and_then(|remote| remote.recv_timeout(REMOTE_WAIT).ok().flatten()).or_else(|| last_known(app, request));
    let start_ms = start_at(local.as_ref(), remote.as_ref(), request);
    let previous = local.or(remote);
    let started_at = Utc::now();
    // Saved as it plays, on this machine only: a crash or a power cut costs
    // seconds, not the evening.
    let mut shown = false;
    let mut near = false;
    let mut save = |outcome: &PlaybackOutcome| {
        // The first report only says the picture is up; there is nothing to keep yet.
        if !std::mem::replace(&mut shown, true) {
            heard(Moment::Showing);
            return;
        }
        save_local(app, provider.id(), request, previous.as_ref(), outcome);
        if !near && nearly_over(outcome) {
            near = true;
            heard(Moment::NearlyOver);
        }
    };
    let outcome = play_url(request, resolved, start_ms, stop, &mut save)?;
    let saved = save_local(app, provider.id(), request, previous.as_ref(), &outcome);
    // What the recap is built from: this playback, its start and its end.
    session::record(app, request, started_at, start_ms.unwrap_or(0), &outcome);
    // And what a tracker is told, later and elsewhere: the local files above are
    // already the truth, so this only appends to their outbox.
    crate::trackers::record_playback(app, request, previous.as_ref(), &outcome);
    heard(Moment::Saved(outcome.clone()));
    // The network comes last: an app that is quitting may not wait for it, and
    // everything above is already on the disk.
    if let Some(mut progress) = saved {
        crate::continuing::move_on(app, &request.kind, &mut progress);
        if let Err(error) = provider.write_progress(&ctx, &progress, &request.name, &request.kind) {
            log::warn!("writing watch progress to {}: {error:#}", provider.name());
        }
    }
    Ok(outcome)
}

#[cfg(unix)]
fn play_url(
    request: &PlaybackRequest,
    resolved: ResolvedStream,
    start_ms: Option<u64>,
    stop: &AtomicBool,
    report: &mut dyn FnMut(&PlaybackOutcome),
) -> Result<PlaybackOutcome> {
    let mpv = heronite_watch_player::player::find_mpv().ok_or_else(|| anyhow!("mpv is not installed."))?;
    let gamepad = heronite_watch_player::player::gamepad_supported(&mpv);
    let play = PlayRequest {
        url: resolved.url,
        origin: resolved.origin,
        start_ms,
        title: Some(request.title.clone()),
        quality: heronite_watch_player::player::Quality::Best,
    };
    let mut session = MpvSession::start(&mpv, &play, gamepad)?;
    session.wait_until(stop, report)
}

#[cfg(not(unix))]
fn play_url(
    _request: &PlaybackRequest,
    _resolved: ResolvedStream,
    _start_ms: Option<u64>,
    _stop: &AtomicBool,
    _report: &mut dyn FnMut(&PlaybackOutcome),
) -> Result<PlaybackOutcome> {
    anyhow::bail!("Playback is only available on Linux.")
}

/// How long one request to an addon may take.
const ADDON_WAIT: std::time::Duration = std::time::Duration::from_secs(8);

/// How long an anime's other ids may take: its own is asked without them.
const IDS_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// How long a play waits for the account's position once its stream is resolved.
/// Offline, the position kept here is enough.
const REMOTE_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// What follows is looked for when this much is left.
const NEARLY_OVER_MS: u64 = 5 * 60 * 1000;

fn nearly_over(outcome: &PlaybackOutcome) -> bool {
    outcome.duration_ms > 0 && outcome.duration_ms.saturating_sub(outcome.position_ms) <= NEARLY_OVER_MS
}

/// A title played here this recently is not asked about: nobody watched it
/// elsewhere meanwhile.
const JUST_PLAYED: chrono::Duration = chrono::Duration::minutes(20);

fn just_played(local: Option<&MovieProgress>, now: chrono::DateTime<Utc>) -> bool {
    local.is_some_and(|local| local.origin == Origin::Local && now - local.updated_at < JUST_PLAYED)
}

/// Asks the provider for its own record, on a thread of its own: a slow answer
/// must not hold the play past [`REMOTE_WAIT`].
fn remote_record(app: &AppPaths, provider: &'static dyn WatchProvider, id: &str) -> std::sync::mpsc::Receiver<Option<MovieProgress>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (app, id) = (app.clone(), id.to_owned());
    let asked = std::thread::Builder::new().name("watch-progress".into()).spawn(move || {
        let http = UreqTransport::new();
        let credentials = StoreCredentials::new(&app);
        let answer = provider.read_progress(&Ctx { http: &http, credentials: &credentials }, &id).unwrap_or_else(|error| {
            log::warn!("reading watch progress from {}: {error:#}", provider.name());
            None
        });
        // The play may have stopped waiting.
        let _ = tx.send(answer);
    });
    if let Err(error) = asked {
        log::warn!("reading watch progress: {error}");
    }
    rx
}

/// Where the library says the account's film stopped, as of its last refresh. A
/// series is left out: the library keeps no episode with the position.
fn last_known(app: &AppPaths, request: &PlaybackRequest) -> Option<MovieProgress> {
    if request.video_id.is_some() || request.kind == "series" {
        return None;
    }
    let titles = heronite_watch_state::collection::titles(&app.cache.join(heronite_watch_state::collection::ROOT));
    let title = titles.into_iter().find(|title| title.key.id.as_str() == request.id && title.key.kind.as_str() == request.kind)?;
    let seen = title.watched?;
    Some(MovieProgress {
        provider: request.provider.clone(),
        id: request.id.clone(),
        position_ms: seen.position_ms,
        duration_ms: seen.duration_ms,
        updated_at: seen.at?,
        finished: seen.finished,
        imdb: request.imdb.clone(),
        ..MovieProgress::default()
    })
}

/// Where this play starts: the later of what this machine and the account saw,
/// for exactly the film or episode being played.
fn start_at(local: Option<&MovieProgress>, remote: Option<&MovieProgress>, request: &PlaybackRequest) -> Option<u64> {
    let spot = |record: Option<&MovieProgress>| record?.spot(request.video_id.as_deref(), request.season, request.number);
    Spot::later(spot(local), spot(remote))?.resume_ms()
}

/// Writes what played into this machine's record and returns it, for the provider's
/// copy. `None` when nothing played, or it could not be saved.
fn save_local(
    app: &AppPaths,
    provider: &str,
    request: &PlaybackRequest,
    previous: Option<&MovieProgress>,
    outcome: &PlaybackOutcome,
) -> Option<MovieProgress> {
    let (id, video_id, imdb) = (request.id.as_str(), request.video_id.as_deref(), request.imdb.as_deref());
    // mpv exited before reporting anything: keep the position we had instead
    // of resetting it.
    if outcome.position_ms == 0 && outcome.duration_ms == 0 {
        return None;
    }
    let finished = finished(outcome.position_ms, outcome.duration_ms);
    let at = Utc::now();
    // The film ran for hours: a mark or an import may have written this record
    // since `previous` was read. Only what played is changed, on the record as it
    // is **now**; `previous` is the base only when there is no local one yet.
    let saved = store::update_movies(app, |movies| {
        let mut progress = store::progress_for(movies, provider, id).or(previous).cloned().unwrap_or_default();
        progress.provider = provider.to_owned();
        progress.id = id.to_owned();
        progress.position_ms = outcome.position_ms;
        // A player that never learnt the length must not erase the one we know.
        if outcome.duration_ms > 0 {
            progress.duration_ms = outcome.duration_ms;
        }
        progress.updated_at = at;
        progress.origin = Origin::Local;
        progress.imported_from = None;
        progress.imported_at = None;
        progress.remote_updated_at = None;
        // A film's own state; a series is finished episode by episode, so the
        // title-level flag says nothing about it. A rewatch does not take the mark
        // away: only the person does.
        progress.finished = video_id.is_none() && (finished || progress.finished);
        match video_id {
            // A series keeps each episode's state: finishing one does not erase the
            // one before it, and moving on does not un-watch what ended.
            Some(video) => {
                let episode = progress.episodes.entry(video.to_owned()).or_default();
                episode.position_ms = outcome.position_ms;
                if outcome.duration_ms > 0 {
                    episode.duration_ms = outcome.duration_ms;
                }
                episode.updated_at = at;
                episode.finished |= finished;
                episode.season = request.season.or(episode.season);
                episode.number = request.number.or(episode.number);
                episode.origin = Origin::Local;
                episode.imported_from = None;
                episode.imported_at = None;
                episode.remote_updated_at = None;
                // Watched to the end after all: an import may agree again.
                episode.unwatched &= !finished;
                progress.video_id = Some(video.to_owned());
            }
            None => {
                progress.unwatched &= !finished;
                // The pointer the record already had (a series), else the film's id.
                progress.video_id.get_or_insert_with(|| id.to_owned());
            }
        }
        // An IMDb id, from the caller, the record, or the title's own id when it is
        // one: a record with no imdb is a title nobody can match later.
        progress.imdb = imdb.map(str::to_owned).or_else(|| progress.imdb.take()).or_else(|| id.starts_with("tt").then(|| id.to_owned()));
        store::upsert_progress(movies, progress.clone());
        Ok(progress)
    });
    saved.map_err(|error| log::warn!("saving watch progress: {error:#}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(position_ms: u64, duration_ms: u64, finished: bool) -> MovieProgress {
        MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms,
            duration_ms,
            updated_at: Utc::now(),
            finished,
            video_id: None,
            imdb: None,
            episodes: Default::default(),
            ..Default::default()
        }
    }

    #[test]
    fn what_follows_is_looked_for_in_the_last_minutes() {
        let at = |minute: u64| PlaybackOutcome { position_ms: minute * 60_000, duration_ms: 45 * 60_000, played_ms: 0 };
        assert!(!nearly_over(&at(20)));
        assert!(nearly_over(&at(41)));
        assert!(!nearly_over(&PlaybackOutcome { duration_ms: 0, ..at(41) }), "its length is not known yet");
    }

    #[test]
    fn the_account_is_not_asked_between_two_episodes() {
        let mut record = progress(1, 2, false);
        record.origin = Origin::Local;
        let now = record.updated_at;
        assert!(just_played(Some(&record), now + chrono::Duration::minutes(1)));
        assert!(!just_played(Some(&record), now + chrono::Duration::hours(2)), "the phone may have gone on");
        record.origin = Origin::Imported;
        assert!(!just_played(Some(&record), now), "an import is not a play here");
        assert!(!just_played(None, now));
    }

    fn app(dir: &std::path::Path) -> AppPaths {
        AppPaths { config: dir.join("config"), cache: dir.join("cache") }
    }

    #[test]
    fn a_late_answer_never_moves_the_rows_already_shown() {
        let stream = |text: &str| StreamChoice { description: Some(text.into()), info_hash: Some(text.into()), ..Default::default() };
        let names = |streams: &[StreamChoice]| streams.iter().filter_map(|stream| stream.description.clone()).collect::<Vec<_>>();
        let taste = Taste { lines: 1080, last: None };
        let mut seen = Vec::new();
        let all = in_order(&taste, &mut |streams| seen = names(streams), |early| {
            let first = [stream("480p"), stream("720p")];
            early(&first);
            Ok(first.into_iter().chain([stream("2160p"), stream("1080p")]).collect())
        })
        .unwrap();
        assert_eq!(seen, ["720p", "480p"]);
        assert_eq!(names(&all), ["720p", "480p", "1080p", "2160p"]);

        let whole = in_order(&taste, &mut |_| {}, |_| Ok(vec![stream("480p"), stream("1080p")])).unwrap();
        assert_eq!(names(&whole), ["1080p", "480p"], "nothing was shown before: all of it is ordered");
    }

    #[test]
    fn seventy_percent_counts_as_watched() {
        assert!(!finished(0, 0));
        assert!(!finished(419, 600));
        assert!(finished(420, 600));
        assert!(finished(600, 600));
    }

    #[test]
    fn a_stream_without_a_url_or_hash_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let credentials = StoreCredentials::new(&app);
        let http = UreqTransport::new();
        let ctx = Ctx { http: &http, credentials: &credentials };
        let stream = StreamChoice::default();
        assert!(!stream.is_playable());
        let err = registry::find("stremio").unwrap().resolve(&ctx, &stream, None).unwrap_err().to_string();
        assert!(err.contains("nothing to play"), "{err}");
    }

    #[test]
    fn an_unlinked_account_is_told_where_to_link() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let http = UreqTransport::new();
        let err = streams_with(&http, &app, "stremio", "movie", "tt1").unwrap_err().to_string();
        assert!(err.contains("Settings → Watch"), "{err}");
    }

    #[test]
    fn an_unknown_provider_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let http = UreqTransport::new();
        let err = streams_with(&http, &app, "nowhere", "movie", "tt1").unwrap_err().to_string();
        assert!(err.contains("Unknown Watch provider"), "{err}");
    }

    #[test]
    fn recording_keeps_the_episode_pointer_it_had() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let previous = MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms: 1,
            duration_ms: 2,
            updated_at: Utc::now(),
            finished: false,
            video_id: Some("tt1:1:2".into()),
            imdb: Some("tt1".into()),
            episodes: Default::default(),
            ..Default::default()
        };
        save_local(
            &app,
            "stremio",
            &request("tt1", None),
            Some(&previous),
            &PlaybackOutcome { position_ms: 500, duration_ms: 1000, ..Default::default() },
        );

        let stored = store::read_movies(&app);
        assert_eq!(store::progress_for(&stored, "stremio", "tt1").unwrap().video_id.as_deref(), Some("tt1:1:2"));
    }

    #[test]
    fn a_series_records_the_episode_that_played_and_a_film_its_own_id() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        save_local(
            &app,
            "stremio",
            &request("tt1", Some("tt1:1:3")),
            None,
            &PlaybackOutcome { position_ms: 500, duration_ms: 1000, ..Default::default() },
        );
        assert_eq!(store::progress_for(&store::read_movies(&app), "stremio", "tt1").unwrap().video_id.as_deref(), Some("tt1:1:3"));

        save_local(
            &app,
            "stremio",
            &request("tt2", None),
            None,
            &PlaybackOutcome { position_ms: 500, duration_ms: 1000, ..Default::default() },
        );
        assert_eq!(store::progress_for(&store::read_movies(&app), "stremio", "tt2").unwrap().video_id.as_deref(), Some("tt2"));
    }

    #[test]
    fn finishing_an_episode_keeps_it_watched_when_the_next_one_plays() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        // Episode 1 played to the end (70 % is the threshold), then episode 2 began.
        save_local(
            &app,
            "stremio",
            &request("tt1", Some("tt1:1:1")),
            None,
            &PlaybackOutcome { position_ms: 1_800_000, duration_ms: 2_400_000, ..Default::default() },
        );
        save_local(
            &app,
            "stremio",
            &request("tt1", Some("tt1:1:2")),
            Some(&store::read_movies(&app).progress[0].clone()),
            &PlaybackOutcome { position_ms: 60_000, duration_ms: 2_400_000, ..Default::default() },
        );
        let stored = store::read_movies(&app);
        let title = store::progress_for(&stored, "stremio", "tt1").expect("the title's record");
        assert!(title.episodes.get("tt1:1:1").is_some_and(|episode| episode.finished), "the finished episode stays watched");
        assert!(title.episodes.get("tt1:1:2").is_some_and(|episode| !episode.finished), "the new one is not");
        assert_eq!(title.video_id.as_deref(), Some("tt1:1:2"), "the pointer moved to where playback resumes");
        assert!(!title.finished, "a series is not finished because one episode ended");
        assert_eq!(title.imdb.as_deref(), Some("tt1"), "the IMDb id is kept with the record");
    }

    #[test]
    fn what_was_marked_while_an_episode_played_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        // Read before mpv started: nothing watched yet.
        let previous = MovieProgress { provider: "stremio".into(), id: "tt1".into(), duration_ms: 2_400_000, ..Default::default() };
        store::update_movies(&app, |movies| {
            let mut now = previous.clone();
            let marked = heronite_watch_core::types::EpisodeProgress { finished: true, ..Default::default() };
            now.episodes.insert("tt1:1:1".into(), marked);
            now.extra.insert("newer".into(), true.into());
            store::upsert_progress(movies, now);
            Ok(())
        })
        .unwrap();

        let played = PlaybackOutcome { position_ms: 60_000, duration_ms: 0, ..Default::default() };
        save_local(&app, "stremio", &request("tt1", Some("tt1:1:2")), Some(&previous), &played);

        let stored = store::read_movies(&app);
        let title = store::progress_for(&stored, "stremio", "tt1").unwrap();
        assert!(title.episodes["tt1:1:1"].finished, "the mark made during playback survives");
        assert_eq!(title.episodes["tt1:1:2"].position_ms, 60_000);
        assert_eq!(title.duration_ms, 2_400_000, "an unknown length does not erase the known one");
        assert!(title.extra.contains_key("newer"), "a newer build's fields survive");
    }

    fn request(id: &str, video_id: Option<&str>) -> PlaybackRequest {
        PlaybackRequest {
            provider: "stremio".into(),
            imdb: Some(id.into()),
            id: id.into(),
            kind: if video_id.is_some() { "series".into() } else { "movie".into() },
            video_id: video_id.map(str::to_owned),
            season: video_id.map(|_| 1),
            number: video_id.map(|_| 1),
            title: id.into(),
            name: "A Title".into(),
            year: Some("2011".into()),
            stream: StreamChoice::default(),
        }
    }

    #[test]
    fn a_play_starts_where_the_last_device_stopped() {
        let hours_ago = |hours| Utc::now() - chrono::Duration::hours(hours);
        let here = MovieProgress { updated_at: hours_ago(24), ..progress(1_200_000, 6_000_000, false) };
        let phone = MovieProgress { updated_at: hours_ago(1), ..progress(4_800_000, 6_000_000, false) };
        let film = request("tt1", None);
        assert_eq!(start_at(Some(&here), Some(&phone), &film), Some(4_800_000), "the phone watched further, later");
        let here = MovieProgress { updated_at: hours_ago(0), ..here };
        assert_eq!(start_at(Some(&here), Some(&phone), &film), Some(1_200_000), "a later play here wins, even further back");
        assert_eq!(start_at(Some(&here), None, &film), Some(1_200_000), "offline");
        // The phone is on another episode: it says nothing about this one.
        let phone = MovieProgress { video_id: Some("tt1:1:2".into()), ..phone };
        let show = MovieProgress { video_id: Some("tt1:1:1".into()), ..here };
        assert_eq!(start_at(Some(&show), Some(&phone), &request("tt1", Some("tt1:1:1"))), Some(1_200_000));
    }

    #[test]
    fn a_rewatch_keeps_the_mark_and_its_own_position() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let at = |position_ms| PlaybackOutcome { position_ms, duration_ms: 6_000_000, ..Default::default() };
        for video in [None, Some("tt1:1:1")] {
            let request = request(if video.is_some() { "tt1" } else { "tt2" }, video);
            save_local(&app, "stremio", &request, None, &at(6_000_000)).unwrap();
            let kept = save_local(&app, "stremio", &request, None, &at(600_000)).unwrap();
            let spot = kept.spot(video, Some(1), Some(1)).unwrap();
            assert!(spot.finished, "starting it again does not un-watch it");
            assert_eq!(spot.resume_ms(), Some(600_000));
        }
    }

    #[test]
    fn a_provider_turned_off_in_sources_is_not_asked_for_a_stream() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        assert!(enabled(&app, "stremio").is_ok(), "the streaming service is on by default");

        let mut settings = heronite_watch_state::settings::read(&app);
        settings.stream_providers.clear();
        heronite_watch_state::settings::write(&app, &settings).unwrap();
        let error = enabled(&app, "stremio").unwrap_err();
        assert!(format!("{error:#}").contains("turned off"), "{error:#}");
        // Its account and rails are untouched: only asking for a stream is refused.
        assert!(heronite_watch_state::settings::read(&app).stream_providers.is_empty());

        let mut settings = heronite_watch_state::settings::read(&app);
        settings.stream_providers.push("stremio".into());
        heronite_watch_state::settings::write(&app, &settings).unwrap();
        assert!(enabled(&app, "stremio").is_ok());
    }

    #[test]
    fn absurd_durations_do_not_overflow() {
        let huge = MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms: u64::MAX,
            duration_ms: u64::MAX,
            updated_at: Utc::now(),
            finished: false,
            video_id: None,
            imdb: None,
            episodes: Default::default(),
            ..Default::default()
        };
        assert_eq!(huge.spot(None, None, None).unwrap().resume_ms(), None);
        assert!(finished(u64::MAX, u64::MAX));
        assert!(!finished(1, u64::MAX));
    }

    #[test]
    fn a_slow_account_is_answered_by_what_it_said_last() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let film = request("tt1", None);
        assert!(last_known(&app, &film).is_none());
        let item = heronite_watch_core::types::MovieItem {
            id: "tt1".into(),
            kind: "movie".into(),
            name: "A Film".into(),
            provider: "stremio".into(),
            last_watched: Some("2026-12-01T20:00:00Z".into()),
            position_ms: 1_200_000,
            duration_ms: 6_000_000,
            ..Default::default()
        };
        let root = app.cache.join(heronite_watch_state::collection::ROOT);
        heronite_watch_state::collection::write_root(&root, &[heronite_watch_core::title::Title::of_item(&item)]).unwrap();
        assert_eq!(start_at(None, last_known(&app, &film).as_ref(), &film), Some(1_200_000));
        assert!(last_known(&app, &request("tt1", Some("tt1:1:1"))).is_none(), "which episode is not known");
    }
}
