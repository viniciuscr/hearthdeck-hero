//! The words upstream's screens say about games, as the Watch space says them.

use heronite_data::console_theme::ConsoleTheme;
use heronite_i18n::{n_, tr};

use crate::collection::Space;

/// `games`, `titles` or `videos`, for the space the console shows now: the drawing here
/// has no view at hand.
fn of_space(games: &'static str, titles: &'static str, videos: &'static str) -> &'static str {
    match crate::console::themes::active_space() {
        Space::Games => games,
        Space::Watch => titles,
        Space::Youtube => videos,
    }
}

/// Everything a tab holds.
pub fn all() -> &'static str {
    of_space(tr!("All games"), tr!("All titles"), tr!("All videos"))
}

/// The head of a synopsis.
pub fn about() -> &'static str {
    of_space(tr!("About this game"), tr!("About"), tr!("About"))
}

/// The on-screen keyboard's head.
pub fn search() -> &'static str {
    of_space(tr!("Search games"), tr!("Search titles"), tr!("Search videos"))
}

/// What the theme picker says of `theme`: the presets are described by their games.
pub fn description(space: Space, theme: &ConsoleTheme) -> &str {
    if space == Space::Games {
        return &theme.description;
    }
    match theme.id.as_str() {
        "hub" => n_!("A dashboard first: what you watch, the week and a pick from your list; the menu always at hand."),
        "cinema" => n_!("The art full screen with its logo, a row of large covers and your other rows below it."),
        "pulse" => n_!("Icons on top, the art and logo, a wide Play button and the title's page below."),
        "arcade" => n_!("A wheel of covers over the art, in neon colours, like an arcade cabinet."),
        _ => &theme.description,
    }
}

#[cfg(test)]
mod tests {
    use super::{description, Space};
    use heronite_data::console_theme::presets;

    #[test]
    fn no_theme_speaks_of_games_in_watch() {
        for theme in crate::fork::watch::prefs::built_in(Space::Watch) {
            let words = description(Space::Watch, &theme).to_lowercase();
            assert!(!words.contains("game") && !words.contains("play,"), "{}: {words}", theme.id);
        }
        for theme in presets::all() {
            assert_eq!(description(Space::Games, &theme), theme.description);
        }
    }
}
