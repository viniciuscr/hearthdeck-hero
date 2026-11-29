//! The Watch page's own configuration, kept beside the space's theme in
//! `console-watch.json` (`docs/WATCH-PAGE.md` §2.4, Phase 4).
//!
//! It rides in [`ConsolePrefs::extra`] — the map upstream already flattens and
//! round-trips — so the shared `ConsoleTheme` gains no fork field, and a theme
//! take (`present`) cannot wipe the choice. Only the Watch file ever holds it;
//! the Games file is never written from here.

use heronite_data::console_theme::{ConsolePrefs, ConsoleTheme};
use serde_json::Value;

/// The key this configuration lives under in `extra`, and that a theme may set
/// in its own `console-theme.json` (`"watchPage": { "style": "poster" }`).
const KEY: &str = "watchPage";
/// Who chose the style: the person, or the theme in use.
const SOURCE: &str = "source";
const SOURCE_USER: &str = "user";
const SOURCE_THEME: &str = "theme";

/// Which arrangement the film page draws. Written as its string, read leniently
/// (an unknown value is Stage), so a file from a newer build still loads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageStyle {
    /// The page as built in Phases 1–3: one column of title / marks / list, one
    /// panel of sections.
    #[default]
    Stage,
    /// A title band across the top, then full-width cards for the details and the
    /// list, the way a cinema screen reads.
    StageWide,
    /// A title band, a tab bar the width of the page, then the list beside the
    /// selected tab's body.
    Tabbed,
    /// The title's wide art across the top, with the title, facts and marks over
    /// it, then the list beside the selected tab's body.
    Marquee,
    /// A large cover-led header, then the list beside the selected tab's body.
    Poster,
    /// The title's wide art behind the page, with the list and the selected
    /// tab's body on a sheet over it.
    Sheet,
}

impl PageStyle {
    pub const ALL: &'static [PageStyle] =
        &[PageStyle::Stage, PageStyle::StageWide, PageStyle::Tabbed, PageStyle::Marquee, PageStyle::Poster, PageStyle::Sheet];

    pub fn as_str(self) -> &'static str {
        match self {
            PageStyle::Stage => "stage",
            PageStyle::StageWide => "stage-wide",
            PageStyle::Tabbed => "tabbed",
            PageStyle::Marquee => "marquee",
            PageStyle::Poster => "poster",
            PageStyle::Sheet => "sheet",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "stage" => Some(PageStyle::Stage),
            "film" => Some(PageStyle::Stage),
            "stage-wide" => Some(PageStyle::StageWide),
            "cinema" => Some(PageStyle::StageWide),
            "tabbed" => Some(PageStyle::Tabbed),
            "marquee" => Some(PageStyle::Marquee),
            "poster" => Some(PageStyle::Poster),
            "sheet" => Some(PageStyle::Sheet),
            _ => None,
        }
    }
}

/// The space's page configuration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageConfig {
    pub style: PageStyle,
}

/// The configuration a space's prefs hold. A missing or unknown value is the
/// default, never an error: a theme file from another build still opens.
pub fn read(prefs: &ConsolePrefs) -> PageConfig {
    let style =
        prefs.extra.get(KEY).and_then(|entry| entry.get("style")).and_then(Value::as_str).and_then(PageStyle::parse).unwrap_or_default();
    PageConfig { style }
}

/// Writes the person's choice into the prefs, keeping every other key `extra`
/// carries (another build's settings survive a round trip).
pub fn write(prefs: &mut ConsolePrefs, config: PageConfig) {
    write_source(prefs, config.style, SOURCE_USER);
}

/// Removes the choice, for a file built fresh from another space's prefs: the
/// Games prefs carry no page choice, and a new Watch file must not inherit one.
pub fn clear(prefs: &mut ConsolePrefs) {
    prefs.extra.remove(KEY);
}

/// The style a theme recommends in its own `console-theme.json`: a fork-owned
/// hint carried in the theme's unknown-key map, so upstream's schema is
/// untouched. An unknown style is ignored.
pub fn recommendation(theme: &ConsoleTheme) -> Option<PageStyle> {
    theme.extra.get(KEY)?.get("style")?.as_str().and_then(PageStyle::parse)
}

/// Removes a theme's Watch hint. Games never carries it, and the "Customised"
/// comparison ignores it.
pub fn strip_hint(theme: &mut ConsoleTheme) {
    theme.extra.remove(KEY);
}

/// Applies the theme now in `prefs` when it is taken in Watch. A theme's hint is
/// a default: a style the person picked is never overwritten, and a style an
/// earlier theme supplied is not left behind when the new theme has none.
pub fn on_theme_taken(prefs: &mut ConsolePrefs) -> Option<PageStyle> {
    let recommended = recommendation(&prefs.theme);
    if source(prefs) == Some(SOURCE_USER) {
        return None;
    }
    match recommended {
        Some(style) => {
            write_source(prefs, style, SOURCE_THEME);
            Some(style)
        }
        None => {
            if source(prefs) == Some(SOURCE_THEME) {
                clear(prefs);
            }
            None
        }
    }
}

/// Drops the person's choice and follows the active theme again, or Stage when
/// it has no recommendation.
pub fn reset(prefs: &mut ConsolePrefs) -> PageConfig {
    clear(prefs);
    on_theme_taken(prefs);
    read(prefs)
}

fn source(prefs: &ConsolePrefs) -> Option<&str> {
    prefs.extra.get(KEY)?.get(SOURCE)?.as_str()
}

fn write_source(prefs: &mut ConsolePrefs, style: PageStyle, source: &str) {
    let mut entry = match prefs.extra.get(KEY) {
        Some(Value::Object(map)) => map.clone(),
        _ => serde_json::Map::new(),
    };
    entry.insert("style".to_owned(), Value::String(style.as_str().to_owned()));
    entry.insert(SOURCE.to_owned(), Value::String(source.to_owned()));
    prefs.extra.insert(KEY.to_owned(), Value::Object(entry));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs() -> ConsolePrefs {
        ConsolePrefs::default()
    }

    #[test]
    fn the_names_a_build_shed_still_read_as_their_successor() {
        assert_eq!(PageStyle::parse("film"), Some(PageStyle::Stage), "the page was called Film before Stage");
        assert_eq!(PageStyle::parse("cinema"), Some(PageStyle::StageWide), "the wide stage was called Cinema");
    }

    #[test]
    fn tabbed_has_its_own_name() {
        assert_eq!(PageStyle::Tabbed.as_str(), "tabbed");
        assert_eq!(PageStyle::parse("tabbed"), Some(PageStyle::Tabbed));
    }

    #[test]
    fn marquee_has_its_own_name() {
        assert_eq!(PageStyle::Marquee.as_str(), "marquee");
        assert_eq!(PageStyle::parse("marquee"), Some(PageStyle::Marquee));
    }

    #[test]
    fn poster_and_sheet_have_their_own_names() {
        assert_eq!(PageStyle::Poster.as_str(), "poster");
        assert_eq!(PageStyle::parse("poster"), Some(PageStyle::Poster));
        assert_eq!(PageStyle::Sheet.as_str(), "sheet");
        assert_eq!(PageStyle::parse("sheet"), Some(PageStyle::Sheet));
    }

    #[test]
    fn a_space_without_a_choice_draws_stage() {
        assert_eq!(read(&prefs()).style, PageStyle::Stage, "no key means the page as it is");
    }

    #[test]
    fn a_choice_survives_the_round_trip() {
        let mut p = prefs();
        write(&mut p, PageConfig { style: PageStyle::Stage });
        assert_eq!(read(&p).style, PageStyle::Stage);
        assert!(p.extra.contains_key(KEY), "the choice is written where the next read finds it");
    }

    #[test]
    fn an_unknown_style_reads_as_film_and_keeps_the_file_loadable() {
        let mut p = prefs();
        p.extra.insert(KEY.to_owned(), serde_json::json!({ "style": "something-newer" }));
        assert_eq!(read(&p).style, PageStyle::Stage, "a newer build's style must not break this one");
    }

    #[test]
    fn writing_keeps_the_other_settings_extra_carries() {
        let mut p = prefs();
        p.extra.insert("fromANewerBuild".to_owned(), serde_json::json!({ "a": 1 }));
        write(&mut p, PageConfig { style: PageStyle::Stage });
        assert_eq!(p.extra["fromANewerBuild"]["a"], 1, "another build's settings survive a round trip");
    }

    #[test]
    fn every_style_has_a_name_and_reads_back() {
        for style in PageStyle::ALL {
            assert_eq!(PageStyle::parse(style.as_str()), Some(*style), "{} does not read back", style.as_str());
        }
    }

    /// The choice lives in `console-watch.json` and nowhere else: after the
    /// space saves it, the Games file still has no such key (`§2.4`, Phase 4).
    #[test]
    fn the_choice_never_reaches_the_games_file() {
        use heronite_data::paths::DataPaths;

        let dir = tempfile::tempdir().unwrap();
        let app = heronite_data::paths::AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));

        // The Games file as it stands, byte for byte, before anything of ours.
        let games_path = app.console_prefs();
        let games_before = std::fs::read(&games_path).ok();

        let mut prefs = super::super::prefs::load(&app);
        write(&mut prefs, PageConfig { style: PageStyle::Stage });
        super::super::prefs::save(&app, &prefs).unwrap();

        let again = super::super::prefs::load(&app);
        assert!(again.extra.contains_key(KEY), "the space's own file keeps the choice");
        assert_eq!(games_before, std::fs::read(&games_path).ok(), "saving the Watch choice rewrote the Games file");
    }

    fn theme(style: Option<&str>) -> ConsoleTheme {
        let mut theme = ConsoleTheme::default();
        if let Some(style) = style {
            theme.extra.insert(KEY.to_owned(), serde_json::json!({ "style": style }));
        }
        theme
    }

    #[test]
    fn a_taken_theme_sets_its_recommendation_until_the_person_picks() {
        let mut p = prefs();
        p.theme = theme(Some("poster"));
        assert_eq!(on_theme_taken(&mut p), Some(PageStyle::Poster));
        assert_eq!(read(&p).style, PageStyle::Poster);

        write(&mut p, PageConfig { style: PageStyle::Sheet });
        p.theme = theme(Some("marquee"));
        assert_eq!(on_theme_taken(&mut p), None, "a person's choice is pinned");
        assert_eq!(read(&p).style, PageStyle::Sheet);
    }

    #[test]
    fn a_theme_without_a_hint_does_not_leave_another_themes_style() {
        let mut p = prefs();
        p.theme = theme(Some("tabbed"));
        on_theme_taken(&mut p);
        assert_eq!(read(&p).style, PageStyle::Tabbed);

        p.theme = theme(None);
        on_theme_taken(&mut p);
        assert_eq!(read(&p).style, PageStyle::Stage, "a theme-supplied style leaves with its theme");
    }

    #[test]
    fn reset_follows_the_theme_again() {
        let mut p = prefs();
        p.theme = theme(Some("poster"));
        write(&mut p, PageConfig { style: PageStyle::Stage });
        assert_eq!(reset(&mut p).style, PageStyle::Poster);
    }

    #[test]
    fn a_person_choice_survives_a_theme_that_has_no_hint() {
        let mut p = prefs();
        write(&mut p, PageConfig { style: PageStyle::Marquee });
        p.theme = theme(None);
        assert_eq!(on_theme_taken(&mut p), None);
        assert_eq!(read(&p).style, PageStyle::Marquee);
    }

    #[test]
    fn an_unknown_recommendation_is_ignored_and_the_hint_strips() {
        let mut t = theme(Some("something-newer"));
        assert_eq!(recommendation(&t), None);
        strip_hint(&mut t);
        assert!(!t.extra.contains_key(KEY));
    }
}
