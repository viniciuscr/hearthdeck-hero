//! Settings → Watch → Addons: the stream addons the person adds by URL.
//!
//! They are asked for streams like the linked account's addons, so playback
//! works without a Stremio account. The app ships and suggests none: the list
//! starts empty and holds only what the person pasted. A URL can carry their
//! configuration, so it is a secret (a private file) and no message here quotes
//! one.

use anyhow::Result;

use heronite_data::paths::AppPaths;

/// The saved addon URLs, as normalized (`https`, ending in `/manifest.json`),
/// in the order they were added. The Settings screen shows them masked.
pub fn list(app: &AppPaths) -> Vec<String> {
    heronite_watch_state::addons::read(app)
}

/// Adds an addon by URL (`https://`, `stremio://`, or `http://` on the local
/// network). `false` when it was already in the list; an error says which rule
/// the address broke, never the address.
pub fn add(app: &AppPaths, url: &str) -> Result<bool> {
    heronite_watch_state::addons::add(app, url)
}

/// Removes an addon; `false` when it was not in the list.
pub fn remove(app: &AppPaths, url: &str) -> Result<bool> {
    heronite_watch_state::addons::remove(app, url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facade_round_trips_the_list() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        assert!(list(&app).is_empty());
        assert!(add(&app, "stremio://addon.example.invalid/x").unwrap());
        assert_eq!(list(&app), ["https://addon.example.invalid/x/manifest.json"]);
        assert!(remove(&app, "https://addon.example.invalid/x").unwrap());
        assert!(list(&app).is_empty());
    }
}
