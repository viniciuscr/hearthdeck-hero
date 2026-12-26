//! What there is to say when a playback ends: how long it was, how far it got,
//! and what it adds up to with what was watched before.
//!
//! Numbers only, from this machine's files; the app words them. It reads the whole
//! session log, so it belongs on the playback's own thread.

use std::collections::BTreeSet;

use chrono::{Local, NaiveDate, Utc};
use heronite_data::paths::AppPaths;
use heronite_watch_core::metadata::TitleRef;
use heronite_watch_core::progress::ended;
use heronite_watch_player::player::PlaybackOutcome;
use heronite_watch_state::sessions::{self, WatchSession};

use crate::playback::PlaybackRequest;

/// A longer break than this between two playbacks starts another session.
const BREAK: chrono::Duration = chrono::Duration::minutes(20);

/// A playback that ended, and what it adds up to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ending {
    /// Time watched in one go: this playback, and those of the title before it with
    /// no long break between.
    pub seconds: u64,
    /// Different episodes played to their end in that time.
    pub in_a_row: usize,
    /// Time on the title, this one included, wherever it was watched.
    pub total_seconds: u64,
    /// How far into the film or episode it stopped, 0 to 100; `None` when the
    /// player never learnt the length.
    pub percent: Option<u8>,
    /// What is left of it, in seconds.
    pub left_seconds: u64,
    /// It played to its credits.
    pub ended: bool,
    pub series: bool,
    /// How many sittings a film that ended took, this one included.
    pub sittings: usize,
    /// How many episodes of the series are watched, of those that are out; `None`
    /// when its episodes are not known here.
    pub episodes: Option<(usize, usize)>,
    /// Different episodes of the series played to their end today.
    pub today: usize,
    /// Days in a row with something of this title watched, today included.
    pub streak: usize,
    /// Days since the title was last watched before this session; `None` for the
    /// first time.
    pub away_days: Option<usize>,
}

/// What to say of `outcome`, once it is saved; `None` for a playback too short to
/// be watching.
pub fn of(app: &AppPaths, request: &PlaybackRequest, outcome: &PlaybackOutcome) -> Option<Ending> {
    if (outcome.played_ms as f64) < sessions::MIN_SESSION_SECS * 1000. {
        return None;
    }
    let log = crate::watched::sessions(app);
    let mut ending = told(&log, request, outcome, Local::now().date_naive());
    if ending.series {
        let title = TitleRef::new(&request.provider, &request.id, &request.kind);
        let details = crate::metadata::kept(app, &title).map(|(details, _)| details);
        let record = crate::progress::local(app, &request.provider, &request.id);
        ending.episodes = details.zip(record).and_then(|(details, record)| crate::continuing::tally(&record, &details, Utc::now()));
    }
    Some(ending)
}

/// [`of`], from the session log alone.
fn told(log: &[WatchSession], request: &PlaybackRequest, outcome: &PlaybackOutcome, today: NaiveDate) -> Ending {
    let own: Vec<&WatchSession> = log.iter().filter(|session| session.id == request.id && session.kind == request.kind).collect();
    let over = |session: &WatchSession| ended(session.position_to_ms, session.duration_ms);
    // Since the film was last seen through; an import is a whole watch of its own.
    let sittings = own.iter().rev().skip(1).take_while(|session| !session.imported() && !over(session)).count() + 1;
    let episodes: BTreeSet<&str> = own
        .iter()
        .filter(|session| !session.imported() && over(session) && session.started_at.with_timezone(&Local).date_naive() == today)
        .filter_map(|session| session.video_id.as_deref())
        .collect();
    // Back from this playback, for as long as one follows the other.
    let mut row: Vec<&WatchSession> = Vec::new();
    for session in own.iter().rev().filter(|session| !session.imported()) {
        if row.last().is_some_and(|later| later.started_at - session.ended_at > BREAK) {
            break;
        }
        row.push(session);
    }
    let seconds = (row.iter().map(|session| session.seconds()).sum::<f64>() as u64).max(outcome.played_ms / 1000);
    let in_a_row: BTreeSet<&str> = row.iter().filter(|session| over(session)).filter_map(|session| session.video_id.as_deref()).collect();
    // What was watched before this session, here or elsewhere, when its day is known.
    let day = |at: chrono::DateTime<Utc>| at.with_timezone(&Local).date_naive();
    let since = row.last().map_or(today, |first| day(first.started_at));
    let before = own.iter().filter(|session| !session.undated && !row.iter().any(|played| std::ptr::eq(*played, **session)));
    let away_days = before.map(|session| (since - day(session.started_at)).num_days()).filter(|days| *days >= 0).min();
    let streak = {
        let own: Vec<WatchSession> = own.iter().map(|session| (*session).clone()).collect();
        heronite_watch_stats::compute(&own, heronite_watch_stats::period(heronite_watch_stats::Span::Week, today)).current_streak
    };
    let known = outcome.duration_ms > 0;
    Ending {
        seconds,
        in_a_row: in_a_row.len(),
        total_seconds: (own.iter().map(|session| session.seconds()).sum::<f64>() as u64).max(seconds),
        percent: known.then(|| (outcome.position_ms.saturating_mul(100) / outcome.duration_ms.max(1)).min(100) as u8),
        left_seconds: outcome.duration_ms.saturating_sub(outcome.position_ms) / 1000,
        ended: ended(outcome.position_ms, outcome.duration_ms),
        series: request.kind == "series",
        sittings,
        episodes: None,
        today: episodes.len(),
        streak,
        away_days: away_days.map(|days| days as usize),
    }
}

/// Where a series was left, for a person who comes back to it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LastTime {
    pub days: usize,
    /// The season and the number of the episode last watched, when known.
    pub episode: Option<(u32, u32)>,
    pub total_seconds: u64,
    /// As [`Ending::episodes`].
    pub episodes: Option<(usize, usize)>,
    /// The episode about to play, when its page was read: season, number, name.
    pub starting: Option<(u32, u32, String)>,
}

/// When the series was last watched, here or elsewhere; `None` for the first time.
/// `video` is the episode about to play. It reads the whole session log: not for
/// the UI's thread.
pub fn last_time(app: &AppPaths, provider: &str, id: &str, video: Option<&str>) -> Option<LastTime> {
    let mut last = left(&crate::watched::sessions(app), id, Local::now().date_naive())?;
    let details = crate::metadata::kept(app, &TitleRef::new(provider, id, "series")).map(|(details, _)| details);
    let record = crate::progress::local(app, provider, id);
    last.starting = details.as_ref().zip(video).and_then(|(details, video)| {
        let episode = details.episodes.iter().find(|episode| episode.id == video)?;
        Some((episode.season, episode.number, episode.name.clone()))
    });
    last.episodes = details.zip(record).and_then(|(details, record)| crate::continuing::tally(&record, &details, Utc::now()));
    Some(last)
}

/// [`last_time`], from the session log alone.
fn left(log: &[WatchSession], id: &str, today: NaiveDate) -> Option<LastTime> {
    let own = || log.iter().filter(|session| session.id == id && session.kind == "series");
    let last = own().filter(|session| !session.undated).max_by_key(|session| session.started_at)?;
    let days = (today - last.started_at.with_timezone(&Local).date_naive()).num_days();
    Some(LastTime {
        days: days.max(0) as usize,
        episode: last.season.zip(last.number),
        total_seconds: own().map(|session| session.seconds()).sum::<f64>() as u64,
        episodes: None,
        starting: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Duration, TimeZone};

    const HOUR: u64 = 3_600_000;

    /// Noon, so an hour either way is the same day.
    fn noon() -> DateTime<Utc> {
        Local.with_ymd_and_hms(2026, 12, 25, 12, 0, 0).unwrap().with_timezone(&Utc)
    }

    fn request(kind: &str) -> PlaybackRequest {
        PlaybackRequest {
            provider: "stremio".into(),
            imdb: None,
            id: "tt1".into(),
            kind: kind.into(),
            video_id: None,
            season: None,
            number: None,
            title: "A Title".into(),
            name: "A Title".into(),
            year: None,
            stream: Default::default(),
        }
    }

    fn session(kind: &str, video: Option<&str>, days_ago: i64, to_ms: u64) -> WatchSession {
        let started_at = noon() - Duration::days(days_ago);
        WatchSession {
            provider: "stremio".into(),
            kind: kind.into(),
            id: "tt1".into(),
            video_id: video.map(str::to_owned),
            season: None,
            number: None,
            title: "A Title".into(),
            name: "A Title".into(),
            year: None,
            started_at,
            ended_at: started_at + Duration::minutes(30),
            elapsed_seconds: 1800.,
            position_from_ms: 0,
            position_to_ms: to_ms,
            duration_ms: HOUR,
            finished: to_ms * 10 >= HOUR * 7,
            imported_at: None,
            undated: false,
            known_by: Vec::new(),
        }
    }

    fn outcome(position_ms: u64) -> PlaybackOutcome {
        PlaybackOutcome { position_ms, duration_ms: HOUR, played_ms: 1_800_000 }
    }

    fn today() -> NaiveDate {
        noon().with_timezone(&Local).date_naive()
    }

    #[test]
    fn a_film_stopped_part_way_says_what_is_left() {
        let ending = told(&[session("movie", None, 0, HOUR / 2)], &request("movie"), &outcome(HOUR / 2), today());
        assert_eq!((ending.percent, ending.left_seconds, ending.ended), (Some(50), 1800, false));
        assert_eq!((ending.seconds, ending.total_seconds, ending.streak), (1800, 1800, 1));
        let unknown = told(&[], &request("movie"), &PlaybackOutcome { duration_ms: 0, ..outcome(HOUR / 2) }, today());
        assert_eq!((unknown.percent, unknown.left_seconds, unknown.ended), (None, 0, false));
    }

    #[test]
    fn the_sittings_of_a_film_start_over_once_it_was_seen_through() {
        let log = [
            session("movie", None, 9, HOUR),
            session("movie", None, 2, HOUR / 4),
            session("movie", None, 1, HOUR / 2),
            session("movie", None, 0, HOUR),
        ];
        let ending = told(&log, &request("movie"), &outcome(HOUR), today());
        assert!(ending.ended);
        assert_eq!(ending.sittings, 3, "the watch of nine days ago is another one");
        assert_eq!(ending.total_seconds, 4 * 1800);
        assert_eq!(ending.streak, 3);
    }

    #[test]
    fn a_series_come_back_to_says_where_it_was_left() {
        let mut later = session("series", Some("tt1:1:4"), 6, HOUR);
        (later.season, later.number) = (Some(1), Some(4));
        let undated = WatchSession { undated: true, ..session("series", Some("tt1:1:5"), 0, HOUR) };
        // An import is appended after what was watched later than it.
        let log = [later, session("series", Some("tt1:1:3"), 9, HOUR), undated];
        let last = left(&log, "tt1", today()).unwrap();
        assert_eq!((last.days, last.episode, last.total_seconds), (6, Some((1, 4)), 3 * 1800));
        assert_eq!(left(&log, "tt2", today()), None);
    }

    #[test]
    fn today_counts_episodes_not_sessions() {
        let log = [
            session("series", Some("tt1:1:1"), 1, HOUR),
            session("series", Some("tt1:1:2"), 0, HOUR),
            session("series", Some("tt1:1:2"), 0, HOUR),
            session("series", Some("tt1:1:3"), 0, HOUR / 2),
            session("series", Some("tt1:1:3"), 0, HOUR),
        ];
        assert_eq!(told(&log, &request("series"), &outcome(HOUR), today()).today, 2);
    }

    #[test]
    fn episodes_watched_one_after_the_other_are_one_session() {
        let at = |video, minutes_ago: i64, to_ms| {
            let started_at = noon() - Duration::minutes(minutes_ago);
            WatchSession { started_at, ended_at: started_at + Duration::minutes(30), ..session("series", Some(video), 0, to_ms) }
        };
        // This morning's, then two in a row, and the third left half-way.
        let log = [at("tt1:1:1", 240, HOUR), at("tt1:1:2", 95, HOUR), at("tt1:1:3", 64, HOUR), at("tt1:1:4", 30, HOUR / 2)];
        let ending = told(&log, &request("series"), &outcome(HOUR / 2), today());
        assert_eq!((ending.seconds, ending.in_a_row), (3 * 1800, 2));
        assert_eq!(ending.total_seconds, 4 * 1800);
    }

    #[test]
    fn the_streak_and_the_time_away_are_the_titles_own() {
        let other = |days_ago| WatchSession { id: "tt9".into(), ..session("series", Some("tt9:1:1"), days_ago, HOUR) };
        // Something every day, but this series only six days ago and today.
        let log = [session("series", Some("tt1:1:1"), 6, HOUR), other(2), other(1), session("series", Some("tt1:1:2"), 0, HOUR)];
        let ending = told(&log, &request("series"), &outcome(HOUR), today());
        assert_eq!((ending.streak, ending.away_days), (1, Some(6)));
        assert_eq!((ending.seconds, ending.in_a_row, ending.today), (1800, 1, 1), "the session starts over");
        assert_eq!(ending.total_seconds, 2 * 1800, "the total does not");

        let log = [session("series", Some("tt1:1:1"), 1, HOUR), session("series", Some("tt1:1:2"), 0, HOUR)];
        let ending = told(&log, &request("series"), &outcome(HOUR), today());
        assert_eq!((ending.streak, ending.away_days), (2, Some(1)));
        assert_eq!(told(&log[1..], &request("series"), &outcome(HOUR), today()).away_days, None, "the first time");
    }

    #[test]
    fn a_mis_click_has_nothing_to_say() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        assert_eq!(of(&app, &request("movie"), &PlaybackOutcome { played_ms: 5_000, ..outcome(HOUR) }), None);
    }
}
