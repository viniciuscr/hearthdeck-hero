//! The watch history as the person left it: the session log, less what they
//! unmarked since.
//!
//! The log only grows, and a service may be wrong about what was seen (a season
//! ticked in one press). "Not watched" said here is the last word, so everything
//! that counts or passes on the history reads it through this door.

use std::collections::{HashMap, HashSet};

use heronite_data::paths::AppPaths;
use heronite_watch_state::sessions::{self, WatchSession};
use heronite_watch_state::store::{self, MoviesFile};

type Slot = Option<(u32, u32)>;

/// The log without the imported watches the person unmarked. What the player
/// played here stays: that time did pass.
pub(crate) fn sessions(app: &AppPaths) -> Vec<WatchSession> {
    let mut log = sessions::read(app).sessions;
    if log.iter().any(WatchSession::imported) {
        let movies = store::read_movies(app);
        let unmarked = unmarked(&movies);
        log.retain(|session| {
            let slot = session.season.zip(session.number);
            !session.imported() || !unmarked.contains(&(session.id.as_str(), slot))
        });
    }
    log
}

/// The films and episodes marked "not watched". A title may be kept by more than
/// one writer: one that says watched wins, as it does on the title's page.
fn unmarked(movies: &MoviesFile) -> HashSet<(&str, Slot)> {
    let (mut off, mut on) = (HashSet::new(), HashSet::new());
    for record in &movies.progress {
        for id in [Some(record.id.as_str()), record.imdb.as_deref()].into_iter().flatten() {
            if record.finished {
                on.insert((id, None));
            } else if record.unwatched {
                off.insert((id, None));
            }
            for episode in record.episodes.values() {
                let slot = episode.season.zip(episode.number);
                if slot.is_none() {
                    continue;
                }
                if episode.unwatched {
                    off.insert((id, slot));
                } else if episode.finished {
                    on.insert((id, slot));
                }
            }
        }
    }
    off.retain(|at| !on.contains(at));
    off
}

/// Gives a series' imported episodes the length the player measured for it, when
/// it played any: a service tells the broadcast slot, with the advertisements.
pub(crate) fn measured(mut log: Vec<WatchSession>) -> Vec<WatchSession> {
    let mut lengths: HashMap<String, Vec<u64>> = HashMap::new();
    for session in log.iter().filter(|session| session.kind == "series" && !session.imported() && session.duration_ms > 0) {
        lengths.entry(session.id.clone()).or_default().push(session.duration_ms);
    }
    for session in log.iter_mut().filter(|session| session.kind == "series" && session.imported()) {
        if let Some(known) = lengths.get_mut(&session.id) {
            known.sort_unstable();
            session.duration_ms = known[known.len() / 2];
            // One kept without a length is told by having none: say where it is from.
            session.imported_at.get_or_insert(session.ended_at);
        }
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use heronite_data::paths::DataPaths;

    use crate::progress::{set_watched, Mark, MarkTarget};

    const MINUTE: u64 = 60_000;

    fn episode(number: u32, minutes: u64, imported: bool) -> WatchSession {
        let now = Utc::now();
        WatchSession {
            provider: "stremio".into(),
            kind: "series".into(),
            id: "tt1".into(),
            video_id: Some(format!("tt1:1:{number}")),
            season: Some(1),
            number: Some(number),
            name: "A Show".into(),
            year: None,
            title: "A Show".into(),
            started_at: now,
            ended_at: now,
            elapsed_seconds: if imported { 0. } else { 600. },
            position_from_ms: 0,
            position_to_ms: 0,
            duration_ms: minutes * MINUTE,
            finished: true,
            imported_at: imported.then_some(now),
            undated: false,
            known_by: Vec::new(),
        }
    }

    fn mark(app: &AppPaths, number: u32, watched: bool) {
        let video_id = format!("tt1:1:{number}");
        let target = MarkTarget::Episode { video_id: &video_id, season: 1, number };
        let mark = Mark { provider: "stremio", kind: "series", id: "tt1", imdb: Some("tt1"), name: "A Show", year: None, target };
        set_watched(app, &mark, watched).unwrap();
    }

    fn numbers(app: &AppPaths) -> Vec<Option<u32>> {
        sessions(app).iter().map(|session| session.number).collect()
    }

    #[test]
    fn an_unmarked_import_no_longer_counts_and_a_played_one_does() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        sessions::append_all(&app, vec![episode(1, 30, true), episode(2, 30, true), episode(3, 22, false)]).unwrap();
        assert_eq!(numbers(&app), [Some(1), Some(2), Some(3)]);

        mark(&app, 2, false);
        mark(&app, 3, false);
        assert_eq!(numbers(&app), [Some(1), Some(3)], "the import goes, the evening spent stays");

        mark(&app, 2, true);
        assert_eq!(numbers(&app), [Some(1), Some(2), Some(3)], "marked again, it counts again");
    }

    #[test]
    fn an_import_goes_by_the_length_the_player_measured() {
        let log = measured(vec![episode(1, 30, true), episode(2, 0, true), episode(3, 22, false)]);
        assert!(log.iter().all(|session| session.duration_ms == 22 * MINUTE));
        assert_eq!(log[2].seconds(), 600., "what was played counts by the clock");
        assert_eq!(log[1].seconds(), 1_320.);

        let alone = measured(vec![episode(1, 30, true)]);
        assert_eq!(alone[0].duration_ms, 30 * MINUTE, "nothing measured, nothing changed");
    }
}
