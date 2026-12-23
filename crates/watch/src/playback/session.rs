//! Turning one playback into the session record the recap reads.
//!
//! The length is the time the picture moved, as the player counted it: skipping
//! ahead is not watching, a rewatch is, and a pause is not. The start is when mpv
//! opened, so an evening paused past midnight stays that evening's. A session too
//! short to be watching is not recorded.

use chrono::{DateTime, Utc};
use heronite_data::paths::AppPaths;
use heronite_watch_player::player::PlaybackOutcome;

use heronite_watch_state::sessions::{self, WatchSession};

use super::PlaybackRequest;

/// Appends the session `outcome` ended, if it is one worth keeping. It started at
/// `started_at`, `from` milliseconds into the title.
pub(super) fn record(app: &AppPaths, request: &PlaybackRequest, started_at: DateTime<Utc>, from: u64, outcome: &PlaybackOutcome) {
    // mpv exited before reporting anything: there is nothing to say.
    if outcome.position_ms == 0 && outcome.duration_ms == 0 {
        return;
    }
    let elapsed = outcome.played_ms as f64 / 1000.;
    if elapsed < sessions::MIN_SESSION_SECS {
        return;
    }
    let session = WatchSession {
        provider: request.provider.clone(),
        kind: request.kind.clone(),
        id: request.id.clone(),
        video_id: request.video_id.clone(),
        season: request.season,
        number: request.number,
        title: request.title.clone(),
        name: request.name.clone(),
        year: request.year.clone(),
        started_at,
        elapsed_seconds: elapsed,
        position_from_ms: from,
        position_to_ms: outcome.position_ms,
        duration_ms: outcome.duration_ms,
        ended_at: Utc::now(),
        finished: super::finished(outcome.position_ms, outcome.duration_ms),
        imported_at: None,
        undated: false,
        known_by: Vec::new(),
    };
    if let Err(error) = sessions::append(app, session) {
        // A recap is never worth failing a finished playback for.
        log::warn!("recording the watch session: {error:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::types::StreamChoice;

    fn request(video: Option<&str>) -> PlaybackRequest {
        PlaybackRequest {
            provider: "stremio".into(),
            imdb: Some("tt1".into()),
            id: "tt1".into(),
            kind: if video.is_some() { "series".into() } else { "movie".into() },
            video_id: video.map(str::to_owned),
            season: video.map(|_| 1),
            number: video.map(|_| 2),
            title: "A Film".into(),
            name: "A Film".into(),
            year: Some("1999".into()),
            stream: StreamChoice::default(),
        }
    }

    #[test]
    fn a_mis_click_is_not_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let started = Utc::now() - chrono::Duration::hours(3);
        // Five seconds of watching, however far the person skipped.
        let skipped = PlaybackOutcome { position_ms: 5_900_000, duration_ms: 6_000_000, played_ms: 5_000 };
        record(&app, &request(None), started, 0, &skipped);
        assert!(sessions::read(&app).sessions.is_empty(), "five seconds is not watching");

        let played = PlaybackOutcome { position_ms: 3_000_000, duration_ms: 6_000_000, played_ms: 600_000 };
        record(&app, &request(None), started, 2_400_000, &played);
        let kept = sessions::read(&app).sessions;
        assert_eq!(kept.len(), 1);
        assert_eq!((kept[0].position_from_ms, kept[0].position_to_ms), (2_400_000, 3_000_000));
        assert!((kept[0].elapsed_seconds - 600.).abs() < 1e-9);
        assert_eq!(kept[0].started_at, started, "a long pause does not move the start");
        assert!(!kept[0].finished, "half of it is not finished");
    }
}
