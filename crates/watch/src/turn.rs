//! One sync at a time.
//!
//! An import, a send and a backfill read and write the same accounts and the same
//! files. Side by side, a mark the import is about to respect can be overtaken by
//! an older one still being sent, and two of them can spend one refresh token. So
//! each takes a turn, whoever started it (a press, a timer, Settings).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use heronite_data::paths::AppPaths;

/// Who wants a turn. One of each kind may wait: it reads the files once its turn
/// comes, so a second one behind it would find nothing left to do.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Kind {
    Send = 0,
    /// The timer's import, which may find that nothing is due.
    Import = 1,
    /// The import a press asks for, which always runs: a line of its own, or a
    /// timer already waiting would swallow it.
    Press = 2,
}

#[derive(Default)]
struct Line {
    turn: Mutex<()>,
    waiting: [AtomicBool; 3],
}

/// Waits for this data folder's turn. `None` when one of the same kind already
/// waits. Blocking: never on the UI thread, and never while holding a turn.
pub(crate) fn take(app: &AppPaths, kind: Kind) -> Option<MutexGuard<'static, ()>> {
    let line = line(app);
    let waiting = &line.waiting[kind as usize];
    if waiting.swap(true, Ordering::AcqRel) {
        return None;
    }
    let turn = line.turn.lock().unwrap_or_else(PoisonError::into_inner);
    // From here on the files are read: something newer needs a turn of its own.
    waiting.store(false, Ordering::Release);
    Some(turn)
}

/// One line per data folder, kept for the life of the process (there is one).
fn line(app: &AppPaths) -> &'static Line {
    static LINES: OnceLock<Mutex<HashMap<PathBuf, &'static Line>>> = OnceLock::new();
    let mut lines = LINES.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner);
    lines.entry(app.config.clone()).or_insert_with(|| Box::leak(Box::default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_works_one_waits_and_the_rest_leave() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let turn = take(&app, Kind::Import).expect("nobody is here");
        let behind = std::thread::spawn({
            let app = app.clone();
            move || take(&app, Kind::Send).is_some()
        });
        while !line(&app).waiting[Kind::Send as usize].load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert!(take(&app, Kind::Send).is_none(), "the one waiting will read what this one brings");
        assert!(!behind.is_finished(), "never two at once, whatever their kind");
        drop(turn);
        assert!(behind.join().unwrap());
        assert!(take(&app, Kind::Send).is_some(), "and the line is free again");
    }
}
