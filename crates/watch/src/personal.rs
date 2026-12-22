//! The person's own shelf: what they mean to watch, what they like, and the lists
//! they keep. **Local first**: a toggle is a write to a small file, instant and
//! offline, and the TMDB account slice will mirror these flags rather than own them.
//!
//! The app reads the shelf once into its state and draws from that value; it does
//! not re-read the file per frame (the same rule the TMDB key follows).

use anyhow::Result;
use heronite_data::paths::AppPaths;

pub use heronite_watch_core::personal::{same_title, PersonalLibrary, PersonalList, ShelfTitle};

/// The shelf as stored: empty when the file is missing or unreadable.
pub fn read(app: &AppPaths) -> PersonalLibrary {
    heronite_watch_state::personal::read(app)
}

/// Adds or removes the title, and says where it stands afterwards: `true` = in.
pub fn toggle_watchlist(app: &AppPaths, item: &ShelfTitle) -> Result<bool> {
    change(app, |library| library.toggle_watchlist(item))
}

/// The same for favourites — a separate flag, not a second watchlist.
pub fn toggle_favourite(app: &AppPaths, item: &ShelfTitle) -> Result<bool> {
    change(app, |library| library.toggle_favourite(item))
}

/// Under the shelf's one lock, which an import takes too: a press while one runs is
/// not written over.
fn change(app: &AppPaths, edit: impl FnOnce(&mut PersonalLibrary) -> bool) -> Result<bool> {
    heronite_watch_state::personal::update(app, edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: &str, id: &str) -> ShelfTitle {
        ShelfTitle { provider: "stremio".into(), kind: kind.into(), id: id.into(), name: id.into(), ..ShelfTitle::default() }
    }

    fn app(dir: &std::path::Path) -> AppPaths {
        AppPaths { config: dir.join("config"), cache: dir.join("cache") }
    }

    #[test]
    fn a_toggle_is_written_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let matrix = item("movie", "tt0133093");

        assert!(toggle_watchlist(&app, &matrix).unwrap(), "the first press puts it in");
        assert!(read(&app).watchlisted(&matrix), "and the file says so");
        assert!(!read(&app).favourited(&matrix), "a watchlist entry is not a favourite");

        assert!(!toggle_watchlist(&app, &matrix).unwrap(), "the second press takes it out");
        assert!(!read(&app).watchlisted(&matrix));
    }

    #[test]
    fn presses_and_imports_at_the_same_time_lose_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        std::thread::scope(|scope| {
            scope.spawn(|| (0..40).for_each(|n| assert!(toggle_watchlist(&app, &item("movie", &format!("tt1{n}"))).unwrap())));
            scope.spawn(|| {
                for n in 0..40 {
                    heronite_watch_state::personal::update(&app, |shelf| shelf.add_watchlist(&item("movie", &format!("tt2{n}")))).unwrap();
                }
            });
        });
        assert_eq!(read(&app).watchlist.len(), 80);
    }

    #[test]
    fn the_two_flags_are_independent_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let film = item("movie", "tt1");
        toggle_favourite(&app, &film).unwrap();
        assert!(read(&app).favourited(&film));
        assert!(!read(&app).watchlisted(&film));
    }

    #[test]
    fn a_toggle_keeps_what_a_newer_build_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(heronite_watch_state::personal::path(&app), r#"{"fromTheFuture":7}"#).unwrap();

        toggle_watchlist(&app, &item("movie", "tt1")).unwrap();
        let stored: serde_json::Value = heronite_data::json_store::read(&heronite_watch_state::personal::path(&app)).unwrap();
        assert_eq!(stored["fromTheFuture"], serde_json::Value::from(7), "{stored}");
    }
}
