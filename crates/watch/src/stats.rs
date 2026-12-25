//! The Watch recap, as the app asks for it: the session log and a window in,
//! the numbers a screen draws out.
//!
//! The computation lives in `heronite-watch-stats` (pure, no files); this is the
//! one door the app opens: it reads `watch-sessions.json` and the clock.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use chrono::NaiveDate;
use heronite_data::paths::AppPaths;

pub use heronite_watch_stats::{
    months, period, previous, Break, Bucket, Day, Period, ProviderShare, Recap, SessionRecord, Span, TitleRow, TitleShare, Totals,
    TOP_TITLES,
};

/// The recap of `span` as the clock reads it now. A session log that is missing
/// or broken is an empty recap, never an error.
///
/// Kept until the log, the window or the day changes: a settings page asks on
/// every draw.
pub fn recap(app: &AppPaths, span: Span) -> Arc<Recap> {
    static LAST: Mutex<Option<(Asked, Arc<Recap>)>> = Mutex::new(None);
    let asked = Asked { log: heronite_watch_state::sessions::path(app), version: version(app), span, today: today() };
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, recap)) = last.as_ref().filter(|(known, _)| *known == asked) {
        return recap.clone();
    }
    let recap = Arc::new(recap_on(app, span, asked.today));
    *last = Some((asked, recap.clone()));
    recap
}

/// What a kept recap answers.
#[derive(PartialEq)]
struct Asked {
    log: PathBuf,
    version: Version,
    span: Span,
    today: NaiveDate,
}

/// Which version of the session log is on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version(Option<(SystemTime, u64)>);

/// The log's version now, by one `stat`: another one means something was watched,
/// marked or brought in since.
pub fn version(app: &AppPaths) -> Version {
    let meta = std::fs::metadata(heronite_watch_state::sessions::path(app)).ok();
    Version(meta.and_then(|meta| Some((meta.modified().ok()?, meta.len()))))
}

/// [`recap`] on a date the caller already read, for a page that computes off
/// the UI thread. The session log is still read here.
pub fn recap_on(app: &AppPaths, span: Span, today: NaiveDate) -> Recap {
    let sessions = heronite_watch_state::sessions::read(app).sessions;
    heronite_watch_stats::compute(&sessions, heronite_watch_stats::period(span, today))
}

/// The recap of the last `days` days, today included. The session log is read
/// here: not for the UI thread.
pub fn last_days(app: &AppPaths, today: NaiveDate, days: u32) -> Recap {
    let sessions = heronite_watch_state::sessions::read(app).sessions;
    let end = today + chrono::Duration::days(1);
    let start = end - chrono::Duration::days(i64::from(days));
    heronite_watch_stats::compute(&sessions, Period { span: Span::Week, start, end })
}

/// Today, as the app's clock reads it.
pub fn today() -> NaiveDate {
    heronite_watch_stats::today()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use heronite_data::paths::DataPaths;
    use heronite_watch_state::sessions::{self, WatchSession};

    fn app(dir: &std::path::Path) -> AppPaths {
        AppPaths::for_data(&DataPaths::at(dir.to_path_buf()))
    }

    #[test]
    fn the_facade_reads_the_log_and_windows_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let now = Utc::now();
        sessions::append(
            &app,
            WatchSession {
                provider: "stremio".into(),
                kind: "movie".into(),
                id: "tt1".into(),
                video_id: None,
                season: None,
                number: None,
                name: "A Film".into(),
                year: Some("1999".into()),
                title: "A Film".into(),
                started_at: now,
                ended_at: now,
                elapsed_seconds: 3_600.,
                position_from_ms: 0,
                position_to_ms: 3_600_000,
                duration_ms: 7_200_000,
                finished: false,
                imported_at: None,
                undated: false,
                known_by: Vec::new(),
            },
        )
        .unwrap();
        // The window is read on the session's own clock date, so the test does
        // not flip at the local midnight that crosses a week boundary.
        let week = recap_on(&app, Span::Week, today());
        assert_eq!(week.totals.sessions, 1);
        assert!((week.totals.hours() - 1.).abs() < 1e-9);
        assert_eq!(week.titles[0].title, "A Film");
        let days = last_days(&app, today(), 7);
        assert_eq!(days.day_seconds(today()), 3_600.);
        assert_eq!(last_days(&app, today() + chrono::Duration::days(7), 7).totals.sessions, 0, "a week later it is out");
    }

    #[test]
    fn no_log_is_an_empty_recap() {
        let dir = tempfile::tempdir().unwrap();
        let recap = recap(&app(dir.path()), Span::Month);
        assert_eq!(recap.totals.sessions, 0);
        assert!(recap.titles.is_empty());
        // A quiet helper for the tests that need a timestamp.
        let _ = Utc.timestamp_opt(0, 0);
    }
}
