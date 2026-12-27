//! What was watched of YouTube here, and playing it.
//!
//! YouTube tells no app what an account has watched and takes no word of it, so
//! this machine's file is the only record. The time also goes to the session log,
//! as every playback's does; no tracker is told.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_watch_core::progress::finished;
use heronite_watch_player::player::PlaybackOutcome;
use serde::{Deserialize, Serialize};

use super::{Video, KEPT};

/// Less than this is a look, not a start.
const STARTED_MS: u64 = 30_000;
/// How long a video is remembered. Longer than the list keeps it, or a watched one
/// would come back as new.
const REMEMBERED: Duration = Duration::days(365);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub video: Video,
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub finished: bool,
    pub at: DateTime<Utc>,
}

impl Seen {
    /// Left part-way.
    pub fn is_started(&self) -> bool {
        !self.finished && self.position_ms >= STARTED_MS
    }

    /// How much of it was seen, for a bar.
    pub fn part(&self) -> Option<f32> {
        (self.is_started() && self.duration_ms > 0).then(|| (self.position_ms as f32 / self.duration_ms as f32).min(1.))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    videos: BTreeMap<String, Seen>,
}

pub(super) fn path(app: &AppPaths) -> PathBuf {
    app.config.join("watch-youtube.json")
}

/// Every video started, watched or marked here, by id.
pub fn seen(app: &AppPaths) -> BTreeMap<String, Seen> {
    let file: File = json_store::read(&path(app)).unwrap_or_else(|error| {
        log::warn!("youtube: what was watched could not be read: {error:#}");
        File::default()
    });
    file.videos
}

/// The videos left part-way lately, the last one first.
pub fn started(seen: &BTreeMap<String, Seen>) -> Vec<&Seen> {
    let oldest = Utc::now() - KEPT;
    let mut started: Vec<&Seen> = seen.values().filter(|seen| seen.is_started() && seen.at > oldest).collect();
    started.sort_by_key(|seen| std::cmp::Reverse(seen.at));
    started
}

fn keep(app: &AppPaths, seen: Seen) -> Result<()> {
    json_store::update(&path(app), |file: &mut File| {
        let oldest = Utc::now() - REMEMBERED;
        file.videos.retain(|_, seen| seen.at > oldest);
        file.videos.insert(seen.video.id.clone(), seen);
        Ok(())
    })
    .context("keeping what was watched")
}

/// Marks a video as watched, or as never started.
pub fn mark(app: &AppPaths, video: &Video, watched: bool) -> Result<()> {
    if watched {
        return keep(app, Seen { video: video.clone(), position_ms: 0, duration_ms: 0, finished: true, at: Utc::now() });
    }
    json_store::update(&path(app), |file: &mut File| {
        file.videos.remove(&video.id);
        Ok(())
    })
    .context("keeping what was watched")
}

/// Where a play starts: where it was left, and a finished one from the top.
fn start_at(seen: Option<&Seen>) -> Option<u64> {
    seen.filter(|seen| seen.is_started()).map(|seen| seen.position_ms)
}

/// What an ended (or running) play leaves behind. A look at a video that was
/// watched before does not make it new again.
fn after(video: &Video, before: Option<&Seen>, outcome: &PlaybackOutcome) -> Option<Seen> {
    let done = finished(outcome.position_ms, outcome.duration_ms);
    if !done && (outcome.position_ms < STARTED_MS || before.is_some_and(|before| before.finished)) {
        return None;
    }
    Some(Seen { video: video.clone(), position_ms: outcome.position_ms, duration_ms: outcome.duration_ms, finished: done, at: Utc::now() })
}

/// Plays a video in mpv from where it was left, and keeps how far it got. The
/// player opens the public page: the sign-in stays out of it. Blocking.
pub fn play(app: &AppPaths, video: &Video, stop: &AtomicBool, showing: &mut dyn FnMut()) -> Result<()> {
    let before = seen(app).remove(&video.id);
    let start_ms = start_at(before.as_ref());
    let lines = heronite_watch_state::settings::read(app).stream_lines;
    let started_at = Utc::now();
    let save = |outcome: &PlaybackOutcome| {
        if let Some(Err(error)) = after(video, before.as_ref(), outcome).map(|seen| keep(app, seen)) {
            log::warn!("youtube: {error:#}");
        }
    };
    let mut shown = false;
    let outcome = crate::playback::play_page(&video.page(), &video.title, start_ms, lines, stop, &mut |outcome| {
        if std::mem::replace(&mut shown, true) {
            save(outcome);
        } else {
            showing();
        }
    })?;
    save(&outcome);
    crate::playback::record_video(app, &video.id, &video.title, started_at, start_ms.unwrap_or(0), &outcome);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;

    fn video(id: &str) -> Video {
        Video {
            id: id.into(),
            title: "Example".into(),
            channel: "UCexample".into(),
            by: "Example Channel".into(),
            published: Utc::now(),
            picture: String::new(),
            seconds: Some(600),
            live: false,
            about: String::new(),
        }
    }

    fn at(position_ms: u64) -> PlaybackOutcome {
        PlaybackOutcome { position_ms, duration_ms: 600_000, played_ms: position_ms }
    }

    #[test]
    fn a_look_leaves_nothing_and_a_start_is_gone_on_with() {
        let video = video("a");
        assert_eq!(after(&video, None, &at(5_000)), None);
        let half = after(&video, None, &at(240_000)).unwrap();
        assert!(half.is_started());
        assert_eq!((half.part(), start_at(Some(&half))), (Some(0.4), Some(240_000)));
        let done = after(&video, Some(&half), &at(590_000)).unwrap();
        assert!(done.finished && done.part().is_none());
        assert_eq!(start_at(Some(&done)), None, "a watched one starts from the top");
        assert_eq!(after(&video, Some(&done), &at(60_000)), None, "and stays watched");
    }

    #[test]
    fn marks_are_kept_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        keep(&app, after(&video("a"), None, &at(240_000)).unwrap()).unwrap();
        mark(&app, &video("b"), true).unwrap();
        let all = seen(&app);
        assert_eq!(started(&all).len(), 1);
        assert!(all["b"].finished);
        mark(&app, &video("b"), false).unwrap();
        mark(&app, &video("a"), true).unwrap();
        let all = seen(&app);
        assert!(!all.contains_key("b") && started(&all).is_empty());
    }
}
