//! The YouTube space's console prefs: its own `console-youtube.json`, and the theme a
//! fresh one starts from. Its tabs and shelves are the theme's, edited in Customize as
//! the games' are.

use std::path::PathBuf;

use heronite_data::console_theme::{presets, ConsolePrefs, ConsoleTheme, FactStyle, KeptFilters, TileShape, TileTitles};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_i18n::n_;

use super::space_theme::{present, validate};
use super::{page_config, pages};
use crate::collection::Space;

/// The space's own theme, and the one its reset goes back to.
pub const OWN: &str = "hearthdeck-youtube";

fn path(app: &AppPaths) -> PathBuf {
    app.config.join("console-youtube.json")
}

/// Upstream's base with wide covers, which is what a video's picture is, and the name
/// always under them.
pub fn own_theme() -> ConsoleTheme {
    let mut theme = presets::classic();
    theme.id = OWN.into();
    theme.name = "Hearthdeck".into();
    theme.author = "Hearthdeck Hero".into();
    theme.description = n_!("A row for each channel over the picture of the video in focus.").into();
    theme.hero.fact_style = FactStyle::Chips;
    theme.tiles.shape = TileShape::Landscape;
    theme.tiles.titles = TileTitles::Always;
    theme
}

/// Back to the space's own theme.
pub fn reset(prefs: &mut ConsolePrefs) {
    prefs.theme = present(own_theme(), Space::Youtube);
    prefs.based_on = OWN.into();
    prefs.last_tab = 0;
}

pub fn load(app: &AppPaths) -> ConsolePrefs {
    let saved = json_store::read_value(&path(app)).ok().filter(|value| value.is_object());
    if let Some(mut prefs) = saved.and_then(|value| serde_json::from_value::<ConsolePrefs>(value).ok()) {
        prefs.theme = validate(prefs.theme.normalized(), Space::Youtube);
        return prefs;
    }
    // The games' for the options of the whole console, and nothing of their screens.
    let mut prefs = ConsolePrefs::load(app);
    page_config::clear(&mut prefs);
    pages::clear(&mut prefs);
    prefs.kept_filters = KeptFilters { sort: 0, ..KeptFilters::default() };
    reset(&mut prefs);
    prefs
}

pub fn save(app: &AppPaths, prefs: &ConsolePrefs) -> anyhow::Result<()> {
    json_store::write_indented(&path(app), prefs, b"  ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;

    #[test]
    fn the_tabs_and_shelves_a_person_made_are_there_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        std::fs::create_dir_all(&app.config).unwrap();
        let mut prefs = load(&app);
        assert_eq!(prefs.based_on, OWN);
        let sources: Vec<&str> = prefs.theme.tabs.iter().map(|tab| tab.source.as_str()).collect();
        assert_eq!(sources, ["all", "all", crate::fork::watch::videos::SEARCH]);
        prefs.theme.tabs[0].source = "genre:Some Channel".into();
        prefs.theme.shelves.retain(|shelf| shelf.kind != "recent");
        save(&app, &prefs).unwrap();
        assert_eq!(load(&app).theme, prefs.theme);
    }
}
