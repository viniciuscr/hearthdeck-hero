//! The Watch space's console prefs: its own `console-watch.json`, and the
//! theme a fresh one starts from.
//!
//! The file holds the theme as the Watch space draws it: its own tabs and
//! rails, with the words this space uses. Loading it only *validates* (drops
//! what Watch cannot show), so a tab the person renamed or added is still
//! there on the next start — presentation happens once, when a theme is taken
//! (see [`crate::fork::watch::space_theme`]).

use std::path::{Path, PathBuf};

use heronite_data::console_theme::{presets, ConsolePrefs, ConsoleTheme, FactStyle, SORT_LAST_PLAYED};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_i18n::n_;
use serde_json::Value;

use super::space_theme::{add_anime_tab, present, renew_tabs, validate};
use super::{pages, youtube_prefs};
use crate::collection::Space;

/// The space's own theme: what a fresh Watch and every reset use, and the first
/// the picker offers. (The id of a theme the person saves is made from its name,
/// so this one is not a plain `hearthdeck`.)
const OWN: &str = "hearthdeck-watch";
/// What it was called before it had a name: upstream's base, which no picker
/// lists, so an untouched Watch read "Customised".
const UNNAMED: &str = "classic";

/// Set once a file had its chance at the Anime tab. A theme is presented only
/// when it is taken, so one saved before the tab existed never got it; after
/// this, a tab the person removes stays removed.
const ANIME_TAB: &str = "watchAnimeTab";

fn offer_anime_tab(prefs: &mut ConsolePrefs) {
    if prefs.extra.insert(ANIME_TAB.into(), true.into()).is_none() {
        add_anime_tab(&mut prefs.theme);
    }
}

/// Set once a file's Watch and Shelf tabs became Home and My list: after this, a
/// tab the person calls "Watch" keeps its name.
const NEW_TABS: &str = "watchHomeTabs";

fn offer_new_tabs(prefs: &mut ConsolePrefs) {
    if prefs.extra.insert(NEW_TABS.into(), true.into()).is_none() {
        renew_tabs(&mut prefs.theme);
    }
}

pub fn path(app: &AppPaths) -> PathBuf {
    app.config.join("console-watch.json")
}

/// The space's own theme: upstream's base (rows of covers, cover grids) under a
/// name of ours, so what upstream improves in it still arrives.
pub fn own_theme() -> ConsoleTheme {
    let mut theme = presets::classic();
    name_as_own(&mut theme);
    theme.hero.fact_style = FactStyle::Chips;
    theme
}

fn name_as_own(theme: &mut ConsoleTheme) {
    theme.id = OWN.into();
    theme.name = "Hearthdeck".into();
    theme.author = "Hearthdeck Hero".into();
    theme.description = n_!("Rows of covers over the art of the one in focus.").into();
}

/// The built-in theme `id` names: upstream's, or the space's own.
pub fn preset(id: &str) -> Option<ConsoleTheme> {
    presets::by_id(id).or_else(|| (id == OWN).then(own_theme)).or_else(|| (id == youtube_prefs::OWN).then(youtube_prefs::own_theme))
}

/// The built-in themes `space` offers, the one its reset goes back to first.
/// Worlds is made of its layout, which only games have (`space_theme::layouts_in`).
pub fn built_in(space: Space) -> Vec<ConsoleTheme> {
    let own = space.watches().then(|| reset_theme(space));
    own.into_iter().chain(presets::all().into_iter().filter(|theme| !space.watches() || theme.id != "worlds")).collect()
}

/// The theme `space`'s reset goes back to.
pub fn reset_theme(space: Space) -> ConsoleTheme {
    match space {
        Space::Games => presets::default_theme(),
        Space::Watch => own_theme(),
        Space::Youtube => youtube_prefs::own_theme(),
    }
}

/// Back to the space's own theme. The one reset there is: Settings and Customize
/// both end here.
pub fn reset(prefs: &mut ConsolePrefs) {
    prefs.theme = default_theme();
    pages::forget_layouts(prefs);
    super::page_config::on_theme_taken(prefs);
    prefs.based_on = OWN.into();
    prefs.last_tab = 0;
}

/// Where the file keeps the built-in theme as it was when it was taken: what
/// differs from it is the person's, and the rest follows the theme when a new
/// version of the app improves it.
const THEME_BASE: &str = "watchThemeBase";

/// The look of `theme`: the pages are not part of it.
fn look_of(theme: &ConsoleTheme) -> Value {
    let mut look = serde_json::to_value(theme).unwrap_or_default();
    if let Some(look) = look.as_object_mut() {
        look.remove("tabs");
    }
    look
}

/// Remembers the theme just taken.
pub(super) fn keep_theme_base(prefs: &mut ConsolePrefs) {
    prefs.extra.insert(THEME_BASE.into(), look_of(&prefs.theme));
}

/// Where the theme the person had changed waits after another one was taken.
const CHANGED: &str = "watchThemeChanged";

/// What goes with a theme in the file besides the theme itself.
const WITH_THEME: [&str; 2] = [THEME_BASE, pages::THEME_LAYOUTS];

/// Another theme replaced the changed one of `before`: the picker keeps it as its
/// last entry, so passing by a theme loses nothing.
pub fn keep_changed(prefs: &mut ConsolePrefs, before: &ConsolePrefs) {
    let with: serde_json::Map<String, Value> =
        WITH_THEME.iter().filter_map(|key| Some(((*key).to_owned(), before.extra.get(*key)?.clone()))).collect();
    let kept = serde_json::json!({ "theme": before.theme, "basedOn": before.based_on, "with": with });
    prefs.extra.insert(CHANGED.into(), kept);
}

/// The theme the waiting one started from.
pub fn changed(prefs: &ConsolePrefs) -> Option<&str> {
    prefs.extra.get(CHANGED)?.get("basedOn")?.as_str()
}

/// Takes the waiting theme again, as it was.
pub fn bring_changed_back(prefs: &mut ConsolePrefs) {
    let Some(kept) = prefs.extra.remove(CHANGED) else { return };
    let theme = kept.get("theme").cloned().and_then(|theme| serde_json::from_value(theme).ok());
    let (Some(theme), Some(based_on)) = (theme, kept.get("basedOn").and_then(Value::as_str)) else { return };
    prefs.theme = theme;
    prefs.based_on = based_on.to_owned();
    for key in WITH_THEME {
        match kept.get("with").and_then(|with| with.get(key)) {
            Some(value) => prefs.extra.insert(key.into(), value.clone()),
            None => prefs.extra.remove(key),
        };
    }
}

/// Brings what changed in the built-in theme since it was taken, but where the
/// person changed it too.
fn follow_the_theme(prefs: &mut ConsolePrefs) {
    let Some(base) = preset(&prefs.based_on) else { return };
    let now = look_of(&present(base.normalized(), Space::Watch));
    let then = prefs.extra.get(THEME_BASE).filter(|then| then.get("id") == now.get("id") && **then != now);
    if let (Some(then), Ok(mut mine)) = (then, serde_json::to_value(&prefs.theme)) {
        bring(&mut mine, then, &now);
        match serde_json::from_value(mine) {
            Ok(theme) => prefs.theme = theme,
            Err(error) => log::warn!("watch theme: keeping it as saved: {error}"),
        }
    }
    prefs.extra.insert(THEME_BASE.into(), now);
}

/// Each value of `mine` still as it was in `then` becomes the one of `now`.
fn bring(mine: &mut Value, then: &Value, now: &Value) {
    let (Some(mine), Some(now)) = (mine.as_object_mut(), now.as_object()) else { return };
    for (key, new) in now {
        let old = then.get(key).unwrap_or(&Value::Null);
        match mine.get_mut(key) {
            Some(value) if value.is_object() && new.is_object() => bring(value, old, new),
            Some(value) if value == old => *value = new.clone(),
            Some(_) => {}
            None => {
                mine.insert(key.clone(), new.clone());
            }
        }
    }
}

/// A file from before the theme had a name of its own gets it. What the person
/// changed in it stays, and still counts as a change.
fn name_the_unnamed(prefs: &mut ConsolePrefs) {
    if prefs.based_on != UNNAMED {
        return;
    }
    prefs.based_on = OWN.into();
    if prefs.theme.id == UNNAMED {
        name_as_own(&mut prefs.theme);
    }
    // It was upstream's base as it is: what ours says otherwise since reaches it.
    let mut base = presets::classic();
    name_as_own(&mut base);
    prefs.extra.insert(THEME_BASE.into(), look_of(&present(base.normalized(), Space::Watch)));
}

/// The theme a fresh Watch starts from.
pub fn default_theme() -> ConsoleTheme {
    present(own_theme(), Space::Watch)
}

pub fn load(app: &AppPaths) -> ConsolePrefs {
    let path = path(app);
    let saved = match json_store::read_value(&path) {
        Ok(value) if value.is_object() => serde_json::from_value::<ConsolePrefs>(value).ok(),
        _ => None,
    };
    match saved {
        Some(mut prefs) => {
            prefs.theme = validate(prefs.theme.normalized(), Space::Watch);
            name_the_unnamed(&mut prefs);
            follow_the_theme(&mut prefs);
            // The tabs are written from the pages, which a file from before
            // they were kept apart makes from its tabs, brought up to date first.
            if !pages::kept(&prefs) {
                offer_new_tabs(&mut prefs);
                offer_anime_tab(&mut prefs);
                pages::adopt(&mut prefs);
                // Its catalogues opened A–Z because that is where the games'
                // default order sits among Watch's.
                if prefs.kept_filters.sort == SORT_LAST_PLAYED {
                    prefs.kept_filters.sort = 0;
                }
            }
            pages::compose(&mut prefs);
            prefs
        }
        None => {
            let prefs = defaults(app);
            write(&path, &prefs);
            prefs
        }
    }
}

/// A fresh Watch theme, starting from the Games prefs for the global console
/// options but with its own theme and rails.
pub fn defaults(app: &AppPaths) -> ConsolePrefs {
    let mut prefs = ConsolePrefs::load(app);
    // The Games prefs are copied for their global options, not their `extra`:
    // a fresh Watch file must not inherit a page choice it never made.
    super::page_config::clear(&mut prefs);
    pages::clear(&mut prefs);
    prefs.kept_filters.sort = 0;
    reset(&mut prefs);
    pages::compose(&mut prefs);
    prefs
}

pub fn save(app: &AppPaths, prefs: &ConsolePrefs) -> anyhow::Result<()> {
    json_store::write_indented(&path(app), prefs, b"  ")
}

fn write(path: &Path, prefs: &ConsolePrefs) {
    if let Err(error) = json_store::write_indented(path, prefs, b"  ") {
        log::warn!("writing {}: {error:#}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::theme_rows::Command;
    use heronite_data::console_theme::{Layout, TabSpec};
    use heronite_data::paths::DataPaths;

    fn watch_data() -> crate::console::theme_rows::Data {
        crate::console::theme_rows::Data { space: Space::Watch, ..Default::default() }
    }

    fn app_paths(dir: &Path) -> AppPaths {
        AppPaths::for_data(&DataPaths::at(dir.to_path_buf()))
    }

    #[test]
    fn the_facts_become_chips_unless_the_person_changed_the_theme_there() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut old = defaults(&app);
        old.theme.hero.fact_style = FactStyle::Line;
        keep_theme_base(&mut old);
        save(&app, &old).unwrap();
        assert_eq!(load(&app).theme.hero.fact_style, FactStyle::Chips, "a file from when the line was the default");
        let mut mine = load(&app);
        mine.theme.hero.fact_style = FactStyle::Line;
        save(&app, &mine).unwrap();
        assert_eq!(load(&app).theme.hero.fact_style, FactStyle::Line);
    }

    #[test]
    fn a_changed_theme_waits_in_the_picker_when_another_is_taken() {
        use crate::console::list::Value as Pressed;
        use crate::console::theme_rows::{is_edited_for, run, theme_list, Command};
        let dir = tempfile::tempdir().unwrap();
        let data = watch_data();
        let last = theme_list(&data).len();
        let pick = |prefs: &mut ConsolePrefs, index| {
            run(prefs, &Command::changed("theme.use", Pressed::Choice { options: Vec::new(), index }), &data)
        };

        let mut prefs = defaults(&app_paths(dir.path()));
        assert!(!pick(&mut prefs, last), "nothing waits yet");
        assert!(pick(&mut prefs, 1));
        prefs.theme.background.dim = 77;
        assert!(is_edited_for(Space::Watch, &prefs, &data));
        let mine = prefs.clone();

        // Past two themes and back: the change is where it was left.
        assert!(pick(&mut prefs, 2) && pick(&mut prefs, 3));
        assert_eq!(changed(&prefs), Some(mine.based_on.as_str()));
        assert!(pick(&mut prefs, last));
        assert_eq!((&prefs.theme, &prefs.based_on), (&mine.theme, &mine.based_on));
        assert_eq!(prefs.extra.get(THEME_BASE), mine.extra.get(THEME_BASE), "an update still finds what the person changed");
        assert_eq!(changed(&prefs), None);

        // The reset keeps it too.
        assert!(run(&mut prefs, &Command::new("theme.reset", crate::console::theme_rows::Arg::Press), &data));
        assert!(pick(&mut prefs, last));
        assert_eq!(prefs.theme.background.dim, 77);
    }

    /// A file as it was before the pages were kept apart from the theme.
    fn from_before(app: &AppPaths) -> ConsolePrefs {
        let mut prefs = defaults(app);
        pages::clear(&mut prefs);
        prefs
    }

    #[test]
    fn a_watch_file_keeps_its_tabs_across_loads() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut prefs = from_before(&app);
        prefs.theme.tabs[0].name = "Films".into();
        prefs.theme.tabs.push(TabSpec::new("Games", Layout::Grid, "genre:Drama"));
        save(&app, &prefs).unwrap();

        let again = load(&app);
        assert_eq!(again.theme.tabs[0].name, "Films", "a renamed tab survives the next load");
        let drama = again.theme.tabs.iter().find(|tab| tab.source == "genre:Drama").expect("the added tab is kept");
        assert_eq!(drama.name, "Games", "a tab named like the games is not mistaken for a game file");
    }

    #[test]
    fn a_theme_from_before_anime_gets_its_tab_once() {
        let anime = |prefs: &ConsolePrefs| prefs.theme.tabs.iter().filter(|tab| tab.source == "type:anime").count();
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut old = from_before(&app);
        old.theme.tabs.retain(|tab| tab.source != "type:anime");
        old.extra.remove(ANIME_TAB);
        save(&app, &old).unwrap();

        let mut prefs = load(&app);
        assert_eq!(anime(&prefs), 1, "the tab comes without taking a theme again");
        let off = Command::changed("pages.4", crate::console::list::Value::Toggle(false));
        assert!(pages::apply(&mut prefs, &off, &pages::Panel::default()));
        save(&app, &prefs).unwrap();
        assert_eq!(anime(&load(&app)), 0, "removed stays removed");
    }

    #[test]
    fn a_file_from_before_gets_the_new_tabs_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut old = from_before(&app);
        old.theme.tabs[0].name = "Watch".into();
        old.extra.remove(NEW_TABS);
        save(&app, &old).unwrap();

        assert_eq!(load(&app).theme.tabs[0].name, "Home");
        old.extra.insert(NEW_TABS.into(), true.into());
        save(&app, &old).unwrap();
        assert_eq!(load(&app).theme.tabs[0].name, "Watch", "a name chosen since is the person's");
    }

    #[test]
    fn a_fresh_watch_starts_from_a_preset_it_can_name() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let prefs = load(&app);
        let offered = crate::console::theme_rows::theme_list(&watch_data());
        assert_eq!(offered[0], (prefs.based_on.clone(), "Hearthdeck".to_owned()), "the picker lists what a fresh Watch uses, first");
        assert!(prefs.theme.tabs.iter().any(|tab| tab.source == "type:movie"));
        assert!(prefs.theme.tabs.iter().any(|tab| tab.source == "shelf"));
        assert!(!crate::console::theme_rows::is_edited_for(Space::Watch, &prefs, &watch_data()), "a fresh Watch is not Customised");
    }

    #[test]
    fn a_file_from_before_the_theme_had_a_name_gets_it_and_keeps_its_changes() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut old = defaults(&app);
        old.theme = present(presets::classic(), Space::Watch);
        old.based_on = "classic".into();
        save(&app, &old).unwrap();
        let edited = |prefs: &ConsolePrefs| crate::console::theme_rows::is_edited_for(Space::Watch, prefs, &watch_data());
        let same = load(&app);
        assert_eq!(same.based_on, OWN);
        assert!(!edited(&same));
        assert_eq!(same.theme.hero.fact_style, FactStyle::Chips, "what ours does differently reaches it");

        old.theme.nav.wrap = !old.theme.nav.wrap;
        save(&app, &old).unwrap();
        let changed = load(&app);
        assert_eq!(changed.theme.nav.wrap, old.theme.nav.wrap);
        assert!(edited(&changed), "a change is still one");
    }

    #[test]
    fn a_theme_that_improves_reaches_the_person_and_their_changes_stay() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let mut prefs = defaults(&app);
        let shipped = prefs.theme.clone();
        // As an older version of the app had it: two things were different then.
        prefs.theme.nav.wrap = !shipped.nav.wrap;
        prefs.theme.shelf_limit = shipped.shelf_limit + 5;
        keep_theme_base(&mut prefs);
        // And the person changed one of them, and another.
        prefs.theme.shelf_limit = shipped.shelf_limit + 9;
        prefs.theme.dim_others = !shipped.dim_others;
        save(&app, &prefs).unwrap();

        let again = load(&app).theme;
        assert_eq!(again.nav.wrap, shipped.nav.wrap, "what they left alone follows the theme");
        assert_eq!(again.shelf_limit, shipped.shelf_limit + 9, "what they changed is theirs");
        assert_eq!(again.dim_others, !shipped.dim_others);
    }

    /// The space's file and the Games file are separate: loading the Watch prefs
    /// must never rewrite the other one (`docs/WATCH-PAGE.md` §2.4), which is
    /// what keeps a Watch page setting from reaching Games.
    #[test]
    fn the_watch_prefs_never_rewrite_the_games_file() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        assert_ne!(path(&app), app.console_prefs(), "the two spaces keep different files");
        let games_before = std::fs::read(app.console_prefs()).ok();
        let prefs = load(&app);
        assert!(prefs.theme.tabs.iter().any(|tab| tab.source == "type:movie"), "the space's own tabs are written");
        assert_eq!(games_before, std::fs::read(app.console_prefs()).ok(), "writing console-watch.json touched console.json");
    }
}
