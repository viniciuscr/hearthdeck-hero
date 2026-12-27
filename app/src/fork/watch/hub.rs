//! The Hub's dashboard in the Watch space: what its mosaic leaves out, and what
//! it draws there instead. Games keep every tile of theirs.

use std::collections::HashSet;

use chrono::{Duration, NaiveDate};
use gpui_kit::SharedString;
use heronite_data::console_theme::DashboardWidgets;
use heronite_data::paths::AppPaths;
use heronite_i18n::tr;

use crate::collection::Space;

/// The widgets `space` has something to show in: films and series are not
/// downloaded here, and have no journal.
pub fn widgets(space: Space, theme: &DashboardWidgets) -> DashboardWidgets {
    let games = space == Space::Games;
    // A video has no list to pick from, and no other page to go to.
    let listed = space != Space::Youtube;
    DashboardWidgets {
        downloads: theme.downloads && games,
        journal: theme.journal && games,
        random: theme.random && listed,
        shortcuts: theme.shortcuts && listed,
        ..theme.clone()
    }
}

/// Whether the option `id` of the Customize panel is only the games'.
pub fn option_hidden(space: Space, id: &str) -> bool {
    match id {
        "layouts.dashboard.downloads" | "layouts.dashboard.journal" => space.watches(),
        "layouts.dashboard.random" | "layouts.dashboard.shortcuts" => space == Space::Youtube,
        _ => false,
    }
}

/// The name and the line of the options that read differently in Watch.
pub fn option_words(space: Space, id: &str) -> Option<(&'static str, &'static str)> {
    match id {
        _ if space == Space::Games => None,
        "layouts.dashboard.random" => Some((tr!("Dashboard: a pick from your list"), "")),
        "layouts.dashboard.shortcuts" => Some((tr!("Dashboard: shortcuts"), tr!("Open My list or Statistics."))),
        _ => None,
    }
}

/// The mosaic's titles: the home's first row, then the rows under it, each title
/// once. `pick` has a tile of its own.
pub fn titles(lead: Vec<SharedString>, under: impl Iterator<Item = SharedString>, pick: Option<&SharedString>) -> Vec<SharedString> {
    let mut seen: HashSet<SharedString> = pick.cloned().into_iter().collect();
    lead.into_iter().chain(under).filter(|key| seen.insert(key.clone())).collect()
}

/// Seconds watched on each of the last seven days, the oldest first. It reads the
/// whole session log: not for the UI's thread.
pub fn week(app: &AppPaths, today: NaiveDate) -> [f64; 7] {
    let recap = heronite_watch::stats::last_days(app, today, 7);
    std::array::from_fn(|i| recap.day_seconds(today - Duration::days(6 - i as i64)))
}

#[cfg(test)]
mod tests {
    // By name: gpui has a `test` of its own.
    use super::{option_hidden, titles, widgets, DashboardWidgets, SharedString, Space};

    fn keys(names: &[&str]) -> Vec<SharedString> {
        names.iter().map(|name| SharedString::from(name.to_string())).collect()
    }

    #[test]
    fn the_games_tiles_stay_in_games() {
        let all = DashboardWidgets::default();
        assert_eq!(widgets(Space::Games, &all), all);
        let watch = widgets(Space::Watch, &all);
        assert!(!watch.downloads && !watch.journal);
        assert!(watch.week && watch.random && watch.shortcuts);
        assert!(option_hidden(Space::Watch, "layouts.dashboard.downloads"));
        assert!(!option_hidden(Space::Games, "layouts.dashboard.downloads"));
        assert!(!option_hidden(Space::Watch, "layouts.dashboard.week"));
    }

    #[test]
    fn a_title_takes_one_tile_whatever_rows_hold_it() {
        let under = keys(&["b", "c", "pick", "c", "d"]);
        assert_eq!(titles(keys(&["a", "b"]), under.into_iter(), Some(&"pick".into())), keys(&["a", "b", "c", "d"]));
    }
}
