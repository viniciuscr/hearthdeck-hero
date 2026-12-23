//! One record per playback — what the Watch recap is built from.
//!
//! The progress record (`movies.json`) keeps only where a title stands now: a
//! rewatch overwrites it, and it says nothing about when anything was watched.
//! The games' Statistics page is built on `local_library/sessions.json` for the
//! same reason, so this is Watch's: an append-only list of what was played, when
//! it started and ended, and how far it got.
//!
//! Nothing here is read to play something — a title plays from its progress
//! record — so this file may be deleted without losing a position.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The file, under the app's config folder, like `movies.json`.
pub const FILE: &str = "watch-sessions.json";

/// One title's sessions kept before its oldest are dropped. A film watched every
/// day for five years is 1800; a series' episodes share the title's id, so the
/// cap is generous on purpose.
pub const MAX_PER_TITLE: usize = 2000;

/// Shorter than this is a mis-click or an mpv that never started, not watching.
pub const MIN_SESSION_SECS: f64 = 45.;

/// What was played, and how far it got. Times are UTC, as stored everywhere else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchSession {
    /// The provider that owns the title (`stremio`).
    pub provider: String,
    /// `movie` or `series`.
    pub kind: String,
    /// The provider's id for the title (`tt0133093`).
    pub id: String,
    /// The episode, for a series; `None` for a film.
    #[serde(default)]
    pub video_id: Option<String>,
    /// The episode's season and number, when the page knew them: what a tracker
    /// sends instead of guessing from `video_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// The name as it was when it played: a title renamed at its source keeps
    /// the old one in the recap, which is the honest record.
    #[serde(default)]
    pub title: String,
    /// The title the episode belongs to — the film's or the show's name — and the
    /// year: what a tracker records, where `title` may name the episode. Empty on
    /// a record written before they were kept.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    /// Time the picture moved, as the player counted it: neither the position nor
    /// the distance covered (a skip ahead is not watching).
    pub elapsed_seconds: f64,
    #[serde(default)]
    pub position_from_ms: u64,
    #[serde(default)]
    pub position_to_ms: u64,
    /// The title's length, when the player reported one.
    #[serde(default)]
    pub duration_ms: u64,
    /// Reached the finished threshold (Stremio's 70 %, see `finished`).
    #[serde(default)]
    pub finished: bool,
    /// When this machine learned it from a service; absent for what played here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_at: Option<DateTime<Utc>>,
    /// The service gave no date: `started_at` only says when it was learned.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undated: bool,
    /// The services that have it: it is never sent to one of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_by: Vec<String>,
}

impl WatchSession {
    /// Whether it happened elsewhere. An import from before that was kept says so
    /// by having no clock at all, which a playback never does.
    pub fn imported(&self) -> bool {
        self.imported_at.is_some() || self.bare()
    }

    /// An import that kept neither its length nor where it came from.
    pub fn bare(&self) -> bool {
        self.imported_at.is_none() && self.elapsed_seconds == 0. && self.duration_ms == 0 && self.position_to_ms == 0
    }

    /// The time it stands for: what the player counted, or for a watch that
    /// happened elsewhere the length of what was watched (0 when nobody said).
    pub fn seconds(&self) -> f64 {
        if self.imported() {
            self.duration_ms as f64 / 1000.
        } else {
            self.elapsed_seconds.max(0.)
        }
    }

    /// Watch this session covered, in hours.
    pub fn hours(&self) -> f64 {
        self.seconds() / 3600.
    }
}

/// The file's shape.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsFile {
    #[serde(default)]
    pub sessions: Vec<WatchSession>,
    /// Fields a newer build wrote; kept so a downgrade cannot drop them.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub fn path(app: &AppPaths) -> PathBuf {
    app.config.join(FILE)
}

/// Every session recorded, oldest first. A file that does not parse reads as
/// empty: a recap is never worth failing a start for.
pub fn read(app: &AppPaths) -> SessionsFile {
    let path = path(app);
    json_store::read(&path).unwrap_or_else(|error| {
        log::warn!("{}: {error:#}; the recap starts empty", path.display());
        SessionsFile::default()
    })
}

/// Appends one session, dropping a title's oldest past [`MAX_PER_TITLE`].
///
/// Under the file's lock, so a playback ending during an import loses neither
/// side's sessions. A file that does not parse is set aside before a new one is
/// started; one that cannot be *read* is an error, never an empty history.
pub fn append(app: &AppPaths, session: WatchSession) -> Result<()> {
    append_all(app, vec![session])
}

/// [`append`] for many at once: one write, not one per session.
pub fn append_all(app: &AppPaths, sessions: Vec<WatchSession>) -> Result<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let path = path(app);
    set_aside_unreadable(&path)?;
    json_store::update(&path, |file: &mut SessionsFile| {
        file.sessions.extend(sessions);
        cap(file);
        Ok(())
    })
}

/// Changes the history with `edit`, which says whether it did: nothing is written
/// when it did not.
pub fn change(app: &AppPaths, edit: impl Fn(&mut Vec<WatchSession>) -> bool) -> Result<bool> {
    if !edit(&mut read(app).sessions) {
        return Ok(false);
    }
    let path = path(app);
    set_aside_unreadable(&path)?;
    json_store::update(&path, |file: &mut SessionsFile| {
        let changed = edit(&mut file.sessions);
        cap(file);
        Ok(changed)
    })
}

/// Moves a history that does not parse to a name of its own (`….json.bad-<time>`).
fn set_aside_unreadable(path: &Path) -> Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    if json_store::read::<SessionsFile>(path).is_ok() || bytes.is_empty() {
        return Ok(());
    }
    let aside = path.with_extension(format!("json.bad-{}", Utc::now().timestamp_millis()));
    std::fs::rename(path, &aside).with_context(|| format!("setting {} aside", path.display()))?;
    log::warn!("{}: it does not parse; kept as {} and a new history started", path.display(), aside.display());
    Ok(())
}

/// Keeps each title's newest sessions within the cap.
fn cap(file: &mut SessionsFile) {
    let mut seen: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    // Oldest first, so the count per title runs forward and the newest survive.
    let mut kept = Vec::with_capacity(file.sessions.len());
    for session in &file.sessions {
        *seen.entry((session.provider.clone(), session.id.clone())).or_default() += 1;
    }
    let mut dropped: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    for session in &file.sessions {
        let key = (session.provider.clone(), session.id.clone());
        let over = seen.get(&key).copied().unwrap_or(0).saturating_sub(MAX_PER_TITLE);
        let already = dropped.entry(key).or_default();
        if *already < over {
            *already += 1;
            continue;
        }
        kept.push(session.clone());
    }
    file.sessions = kept;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(root: &Path) -> AppPaths {
        AppPaths { config: root.join("config"), cache: root.join("cache") }
    }

    fn session(id: &str, started: i64, elapsed: f64) -> WatchSession {
        let at = DateTime::from_timestamp(started, 0).unwrap_or_default();
        WatchSession {
            provider: "stremio".into(),
            kind: "movie".into(),
            id: id.into(),
            video_id: None,
            season: None,
            number: None,
            name: format!("Film {id}"),
            year: None,
            title: format!("Film {id}"),
            started_at: at,
            ended_at: at,
            elapsed_seconds: elapsed,
            position_from_ms: 0,
            position_to_ms: (elapsed * 1000.) as u64,
            duration_ms: 0,
            finished: false,
            imported_at: None,
            undated: false,
            known_by: Vec::new(),
        }
    }

    #[test]
    fn sessions_append_and_read_back_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        append(&app, session("tt1", 1_700_000_000, 3_600.)).unwrap();
        append(&app, session("tt2", 1_700_003_600, 1_800.)).unwrap();
        let read_back = read(&app);
        assert_eq!(read_back.sessions.len(), 2);
        assert_eq!(read_back.sessions[0].id, "tt1");
        assert!((read_back.sessions[0].hours() - 1.).abs() < 1e-9);
        assert_eq!(read_back.sessions[1].id, "tt2", "the order is the order they happened");
    }

    #[test]
    fn a_missing_or_broken_file_reads_as_no_history() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        assert!(read(&app).sessions.is_empty(), "no file yet");
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(path(&app), b"{ not json").unwrap();
        assert!(read(&app).sessions.is_empty(), "a broken file is not a start-up fault");
    }

    #[test]
    fn a_broken_history_is_set_aside_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(path(&app), b"{ years of history, one missing brace").unwrap();
        append(&app, session("tt1", 1_700_000_000, 3_600.)).unwrap();
        assert_eq!(read(&app).sessions.len(), 1, "the new session is recorded");
        let kept = std::fs::read_dir(&app.config).unwrap().flatten().find(|entry| entry.file_name().to_string_lossy().contains(".bad-"));
        let kept = std::fs::read_to_string(kept.expect("the old file is still there").path()).unwrap();
        assert!(kept.starts_with("{ years of history"), "{kept}");
    }

    #[test]
    fn sessions_written_at_the_same_time_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        std::thread::scope(|scope| {
            for i in 0..8 {
                let app = &app;
                scope.spawn(move || append(app, session(&format!("tt{i}"), 1_700_000_000, 600.)).unwrap());
            }
        });
        assert_eq!(read(&app).sessions.len(), 8);
    }

    #[test]
    fn a_titles_oldest_sessions_go_past_the_cap() {
        let mut file = SessionsFile::default();
        for i in 0..(MAX_PER_TITLE + 5) {
            file.sessions.push(session("tt1", 1_700_000_000 + i as i64, 600.));
        }
        file.sessions.push(session("tt2", 1_700_000_000, 60.));
        cap(&mut file);
        assert_eq!(file.sessions.iter().filter(|session| session.id == "tt1").count(), MAX_PER_TITLE);
        assert_eq!(file.sessions.iter().filter(|session| session.id == "tt2").count(), 1, "another title keeps its own");
        let kept: Vec<i64> = file.sessions.iter().filter(|s| s.id == "tt1").map(|s| s.started_at.timestamp()).collect();
        assert!(!kept.contains(&1_700_000_000), "the oldest left first");
        assert!(kept.contains(&(1_700_000_000 + MAX_PER_TITLE as i64 + 4)), "the newest stayed");
    }

    #[test]
    fn a_rewatch_is_its_own_session() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        append(&app, session("tt1", 1_700_000_000, 7_200.)).unwrap();
        append(&app, session("tt1", 1_710_000_000, 7_100.)).unwrap();
        assert_eq!(read(&app).sessions.len(), 2, "the second viewing does not overwrite the first");
    }
}
