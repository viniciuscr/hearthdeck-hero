//! Keeps films and series out of the games' automatic metadata fill.
//!
//! A status set on a title lands in the games' own overlay
//! (`local_library/library.json`), and from there the idle fill takes the title
//! for a game that lacks metadata and searches the game sources for it. An entry
//! can say that it only holds a status ([`STATUS_ONLY_KEY`]), and the fill then
//! leaves it alone: this says so on every entry that is a title. Nothing is
//! removed, so the status stays.

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::models::LocalMetaFile;
use heronite_data::paths::DataPaths;
use heronite_data::status::STATUS_ONLY_KEY;
use heronite_watch_core::title::IMPORTED_ADDON;
use serde_json::Value;

/// The runners the projection gives its records: no game store uses them.
const TITLE_RUNNERS: [&str; 2] = ["stremio", IMPORTED_ADDON];

/// Marks the titles in the games' overlay as status-only; says how many were
/// not yet. Writes only when there is one. Blocking: call it off the UI thread.
pub fn leave_titles_out_of_the_fill(games: &DataPaths) -> Result<usize> {
    let on = Value::Bool(true);
    json_store::update_if_changed::<LocalMetaFile, _>(&games.local_meta(), |file| {
        let mut marked = 0;
        for meta in file.games.values_mut().filter(|meta| TITLE_RUNNERS.contains(&meta.runner.as_str())) {
            if meta.extra.get(STATUS_ONLY_KEY) != Some(&on) {
                meta.extra.insert(STATUS_ONLY_KEY.into(), on.clone());
                marked += 1;
            }
        }
        Ok(marked)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn titles_are_marked_once_and_games_are_not() {
        let dir = tempfile::tempdir().unwrap();
        let games = DataPaths::at(dir.path());
        let entry = |name: &str, runner: &str| json!({ "appName": name, "runner": runner, "title": name, "completionStatusId": "on-hold" });
        let file = json!({ "games": {
            "tt1": entry("tt1", "stremio"),
            "tt2": entry("tt2", IMPORTED_ADDON),
            "rom": entry("rom", "sideload"),
        }});
        json_store::write(&games.local_meta(), &file).unwrap();

        assert_eq!(leave_titles_out_of_the_fill(&games).unwrap(), 2);
        let after: Value = json_store::read(&games.local_meta()).unwrap();
        assert_eq!(after["games"]["tt1"][STATUS_ONLY_KEY], true);
        assert_eq!(after["games"]["tt2"][STATUS_ONLY_KEY], true);
        assert_eq!(after["games"]["tt1"]["completionStatusId"], "on-hold", "the status stays");
        assert!(after["games"]["rom"].get(STATUS_ONLY_KEY).is_none(), "a game is still filled");
        assert_eq!(leave_titles_out_of_the_fill(&games).unwrap(), 0, "nothing left to mark");
    }

    #[test]
    fn a_missing_overlay_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let games = DataPaths::at(dir.path());
        assert_eq!(leave_titles_out_of_the_fill(&games).unwrap(), 0);
        assert!(!games.local_meta().exists());
    }
}
