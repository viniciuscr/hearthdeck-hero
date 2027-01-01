//! A console theme through a space. The theme keeps its look — colours,
//! background, tiles, fonts, layout — while the content structure (menu, tabs,
//! shelves) is restricted to what that space can show. Upstream presets stay
//! untouched.
//!
//! Two steps, and the difference between them is what keeps the Watch editor
//! honest:
//!
//! - [`validate`] runs on every load and after every change. It only
//!   **removes** what the space cannot show — game tab sources in Watch, the
//!   Watch tab and rails in Games, the shell-level menu entries — so it is
//!   idempotent and can never undo an edit.
//! - [`present`] runs when a theme is **taken** (selected, imported, reset, or
//!   the space's first run). It validates, then adds the tabs and rails the
//!   space needs to be usable (My list, Movies, Series, Anime),
//!   It never renames or reorders what the theme already
//!   brought (but for the space's own old names, [`renew_tabs`]), and it keeps **one** tab of everything: the presets carry two
//!   (`Home` and `Library`), and in a space of films the second is the games'
//!   library grid under another name, where `Movies` and `Series` are what a
//!   person pages.

use heronite_data::console_theme::{ConsoleTheme, Layout, MenuItemSpec, ShelfSpec, TabSpec, TileShape};
use heronite_i18n::tr;

use super::my_list::SOURCE;
use super::videos;
use crate::collection::Space;

/// The words the upstream presets use for a home of games. A space of films
/// keeps the tab and its layout and reads `Home` instead.
const GAME_WORDS: [&str; 2] = ["All games", "Games"];

/// What the space itself called its first page and the person's list before they
/// were Home and My list, in every language it was written in.
const OLD_HOME: [&str; 10] = ["Watch", "Ansehen", "Ver", "Regarder", "視聴する", "Obejrzyj", "Assistir", "Смотреть", "İzle", "观看"];
const OLD_LIST: [&str; 5] = ["Shelf", "Regal", "Estantería", "Étagère", "Estante"];

/// The tabs under their names of today: Home, then My list right after it as a
/// carousel. Only a tab still carrying the space's own old name changes; one the
/// person named is theirs, layout and place included.
pub(super) fn renew_tabs(theme: &mut ConsoleTheme) {
    for tab in &mut theme.tabs {
        if tab.source == "all" && OLD_HOME.contains(&tab.name.as_str()) {
            tab.name = tr!("Home").to_string();
        }
    }
    if let Some(at) = theme.tabs.iter().position(|tab| tab.source == SOURCE && OLD_LIST.contains(&tab.name.as_str())) {
        theme.tabs.remove(at);
        add_my_list(theme);
    }
}

/// Puts My list after the home (first, when the theme has none).
fn add_my_list(theme: &mut ConsoleTheme) {
    let at = theme.tabs.iter().position(|tab| tab.source == "all").map_or(0, |home| home + 1);
    theme.tabs.insert(at, my_list_tab());
}

fn my_list_tab() -> TabSpec {
    TabSpec::new(tr!("My list"), made_for(SOURCE), SOURCE)
}

/// The layout a page of ours has while neither the theme nor the person says
/// another. A catalogue is a grid: it is where one searches and explores.
pub(super) fn made_for(source: &str) -> Layout {
    match source {
        "all" => Layout::Shelves,
        SOURCE => Layout::Carousel,
        _ => Layout::Grid,
    }
}

/// The theme with what `space` cannot show removed. Idempotent: applying it to
/// its own result changes nothing, so it may run on every load.
pub fn validate(mut theme: ConsoleTheme, space: Space) -> ConsoleTheme {
    match space {
        Space::Games => {
            // The space switch is shell-level; the theme keeps pages only.
            // `collection` is a page (the shell prepends it in every space and
            // skips a theme's copy), and upstream's presets carry it.
            theme.menu.items.retain(|item| !matches!(item.item.as_str(), "watch" | "games"));
            // A Watch theme's tabs and rails are not games'.
            theme.tabs.retain(|tab| !tab.source.starts_with("type:") && tab.source != "shelf" && !videos::is_own(&tab.source));
            keep_shelves(&mut theme, |kind| !kind.starts_with("provider:") && !videos::is_own(kind));
            // A Watch hint does not belong in the games' copy.
            super::page_config::strip_hint(&mut theme);
            theme
        }
        Space::Watch => {
            watch_menu(&mut theme);
            theme.tabs = theme.tabs.iter().filter_map(watch_tab).collect();
            // Two `favourites` tabs become one My list.
            let mut shelf = false;
            theme.tabs.retain(|tab| {
                if tab.source != "shelf" {
                    return true;
                }
                let first = !shelf;
                shelf = true;
                first
            });
            if theme.tabs.is_empty() {
                theme.tabs.push(watch_home());
            }
            for tab in &mut theme.tabs {
                if tab.source == "all" && GAME_WORDS.contains(&tab.name.as_str()) {
                    tab.name = tr!("Home").to_string();
                }
            }
            // The first page is the rails Settings lists: a theme's game shelves
            // would be a second, invisible owner of the same screen. An
            // extension's shelf is the one a theme may add here (F-025): it names
            // titles the person's own rails cannot (`ext:<id>.<shelf>`), and the
            // extension's own switch (Settings → Extensions) hides it wherever it
            // is drawn.
            theme.shelves.retain(|shelf| heronite_data::console_theme::parse_ext_ref(&shelf.kind).is_some());
            // For the same reason no page has rows of its own.
            theme.tabs.iter_mut().for_each(|tab| tab.shelves = None);
            no_worlds(&mut theme);
            theme
        }
        Space::Youtube => {
            watch_menu(&mut theme);
            theme.tabs.retain(|tab| videos::has_source(&tab.source));
            for tab in &mut theme.tabs {
                if tab.source == "all" && GAME_WORDS.contains(&tab.name.as_str()) {
                    tab.name = tr!("Home").to_string();
                }
            }
            if theme.tabs.is_empty() {
                theme.tabs.push(watch_home());
            }
            keep_shelves(&mut theme, |kind| videos::has_shelf(kind) || heronite_data::console_theme::parse_ext_ref(kind).is_some());
            no_worlds(&mut theme);
            super::page_config::strip_hint(&mut theme);
            theme
        }
    }
}

/// The theme's rows, and those a tab has of its own, that the space can show.
fn keep_shelves(theme: &mut ConsoleTheme, can_show: impl Fn(&str) -> bool) {
    let rows = theme.tabs.iter_mut().filter_map(|tab| tab.shelves.as_mut()).chain(std::iter::once(&mut theme.shelves));
    for shelves in rows {
        shelves.retain(|shelf| can_show(&shelf.kind));
    }
}

/// The layouts a tab of `space` can have. Worlds picks a system or a genre of games, so only they have it.
pub fn layouts_in(space: Space) -> &'static [Layout] {
    match Layout::ALL.split_last() {
        Some((Layout::Worlds, others)) if space != Space::Games => others,
        _ => Layout::ALL,
    }
}

/// A page of what is watched that came as Worlds takes the layout it has of its own.
fn no_worlds(theme: &mut ConsoleTheme) {
    for tab in theme.tabs.iter_mut().filter(|tab| tab.layout == Layout::Worlds) {
        tab.layout = made_for(&tab.source);
    }
}

/// The menu of a space of things to watch.
fn watch_menu(theme: &mut ConsoleTheme) {
    // Statistics is the Watch recap here, so the menu keeps its entry.
    theme
        .menu
        .items
        .retain(|item| matches!(item.item.as_str(), "statistics" | "customize" | "settings" | "desktop" | "power" | "separator"));
    // Inserted at the top in reverse, so the menu reads statistics, customize.
    for needed in ["customize", "statistics"] {
        if !theme.menu.items.iter().any(|item| item.item == needed) {
            theme.menu.items.insert(0, MenuItemSpec::new(needed));
        }
    }
}

/// What makes a theme YouTube's: a grid of everything to filter, a search of all of YouTube, its rows,
/// and covers as wide as a video's picture.
fn present_videos(theme: &mut ConsoleTheme) {
    if !theme.tabs.iter().any(|tab| tab.layout == Layout::Grid) {
        theme.tabs.push(TabSpec::new(tr!("Videos"), Layout::Grid, "all"));
    }
    for tab in &mut theme.tabs {
        if tab.layout == Layout::Grid && tab.name == "Library" {
            tab.name = tr!("Videos").to_string();
        }
    }
    if !theme.tabs.iter().any(|tab| tab.source == videos::SEARCH) {
        theme.tabs.push(TabSpec::new(tr!("Search"), Layout::Grid, videos::SEARCH));
    }
    // A theme made here has its own; one of games brings at most "Continue watching".
    if !theme.shelves.iter().any(|shelf| videos::is_own(&shelf.kind)) {
        let mut shelves: Vec<ShelfSpec> =
            ["recent", videos::NEW, videos::CHANNELS].into_iter().map(|kind| ShelfSpec::new(kind, true)).collect();
        shelves.extend(theme.shelves.drain(..).filter(|shelf| shelf.kind != "recent"));
        theme.shelves = shelves;
    }
    theme.tiles.shape = TileShape::Landscape;
}

/// The theme ready for `space`: [`validate`], then the structure the space
/// needs to be usable. Applied when a theme is taken, never on load.
pub fn present(theme: ConsoleTheme, space: Space) -> ConsoleTheme {
    let mut theme = validate(theme, space);
    match space {
        Space::Games => return theme,
        Space::Youtube => {
            present_videos(&mut theme);
            return theme;
        }
        Space::Watch => {}
    }
    renew_tabs(&mut theme);
    // The presets carry two tabs of everything — `Home` and `Library`, the
    // latter a grid of the whole library. In a space of films that second page
    // is the catalogues' job (`Movies`, `Series`), so the theme keeps only its
    // first: the home, whose rails this space draws. This runs when a theme is
    // *taken*, not in `validate`: a second tab of everything a person adds by
    // hand survives the next load.
    theme.tabs = one_tab_of_everything(theme.tabs);
    // The catalogues are how a person finds something to watch; a theme that
    // brings neither gets them.
    for (source, name) in [("type:movie", tr!("Movies")), ("type:series", tr!("Series"))] {
        if !theme.tabs.iter().any(|tab| tab.source == source) {
            theme.tabs.push(TabSpec::new(name, made_for(source), source));
        }
    }
    if !theme.tabs.iter().any(|tab| tab.source == "shelf") {
        add_my_list(&mut theme);
    }
    // Anime comes last, after the other catalogues (docs/WATCH-ANIME.md).
    add_anime_tab(&mut theme);
    // No shelves: Settings → Watch → Home owns the first page's rails, and a
    // theme brought here has none of them.
    theme
}

/// Adds the Anime tab when the theme has none.
pub(super) fn add_anime_tab(theme: &mut ConsoleTheme) {
    if !theme.tabs.iter().any(|tab| tab.source == "type:anime") {
        theme.tabs.push(TabSpec::new(tr!("Anime"), made_for("type:anime"), "type:anime"));
    }
}

/// The tab the space starts from when a theme has none it can draw.
fn watch_home() -> TabSpec {
    TabSpec::new(tr!("Home"), Layout::Shelves, "all")
}

/// `tabs` keeping only the first of the theme's `all` tabs. In Watch the first
/// is the theme's home — the page whose rails the space draws — and the second
/// is the games' Library grid under another name.
fn one_tab_of_everything(tabs: Vec<TabSpec>) -> Vec<TabSpec> {
    let mut kept = false;
    tabs.into_iter()
        .filter(|tab| {
            if tab.source != "all" {
                return true;
            }
            let first = !kept;
            kept = true;
            first
        })
        .collect()
}

/// A tab as the Watch space can show it (`None`: it cannot).
///
/// The theme's words and layout are kept: only the sources Watch cannot
/// resolve are dropped, and a `favourites` tab becomes My list, a carousel
/// whatever the theme's layout for it was.
fn watch_tab(tab: &TabSpec) -> Option<TabSpec> {
    let source = tab.source.as_str();
    if source == "favourites" {
        return Some(my_list_tab());
    }
    let keep = matches!(source, "all" | "type:movie" | "type:series" | "type:anime" | "shelf")
        || source.starts_with("genre:")
        || source.starts_with("store:");
    keep.then(|| tab.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::console_theme::presets;

    #[test]
    fn every_theme_is_usable_for_videos_and_a_load_changes_nothing() {
        let own = super::super::youtube_prefs::own_theme();
        for preset in presets::all().into_iter().chain([own]) {
            let theme = present(preset.clone().normalized(), Space::Youtube);
            assert!(theme.tabs.iter().any(|tab| tab.layout == Layout::Grid), "{} has no grid to filter", preset.id);
            assert!(theme.tabs.iter().all(|tab| videos::has_source(&tab.source)), "{}", preset.id);
            let kinds: Vec<&str> = theme.shelves.iter().map(|shelf| shelf.kind.as_str()).collect();
            assert_eq!(kinds, ["recent", "new", "channels"], "{}", preset.id);
            assert_eq!(validate(theme.clone().normalized(), Space::Youtube), theme, "{}", preset.id);
        }
    }

    #[test]
    fn the_videos_shelves_do_not_reach_the_games() {
        let games = validate(present(presets::classic(), Space::Youtube), Space::Games);
        assert!(games.shelves.iter().all(|shelf| !videos::is_own(&shelf.kind)));
    }

    #[test]
    fn a_preset_gets_one_tab_per_watch_source() {
        let theme = present(presets::cinema(), Space::Watch);
        assert_eq!(theme.tabs.iter().filter(|tab| tab.source == "all").count(), 1, "the preset's home, not its Library grid");
        assert_eq!(theme.tabs.iter().filter(|tab| tab.source == "type:movie").count(), 1);
        assert_eq!(theme.tabs.iter().filter(|tab| tab.source == "type:series").count(), 1);
        assert_eq!(theme.tabs.iter().filter(|tab| tab.source == "shelf").count(), 1);
        assert_eq!(theme.tabs.iter().filter(|tab| tab.source == "type:anime").count(), 1, "the Anime tab comes too");
        assert!(theme.shelves.is_empty(), "the first page's rails are Settings', not a theme's");
    }

    #[test]
    fn a_theme_of_many_tabs_still_gets_the_spaces_own() {
        let tab = TabSpec::new("Anime", Layout::Grid, "type:anime");
        assert_eq!(watch_tab(&tab), Some(tab.clone()), "validate keeps it");
        let mut full = presets::cinema();
        full.tabs = (0..12).map(|n| TabSpec::new(&format!("Genre {n}"), Layout::Grid, &format!("genre:{n}"))).collect();
        let theme = present(full, Space::Watch);
        assert_eq!(theme.tabs.len(), 16, "its twelve, and ours: {:?}", theme.tabs);
        for source in ["shelf", "type:movie", "type:series", "type:anime"] {
            assert!(theme.tabs.iter().any(|tab| tab.source == source), "{source}");
        }
    }

    #[test]
    fn worlds_is_a_layout_of_games() {
        assert!(layouts_in(Space::Games).contains(&Layout::Worlds));
        for space in [Space::Watch, Space::Youtube] {
            assert!(!layouts_in(space).contains(&Layout::Worlds), "{space:?}: it is looked for at the end of the list");
        }
    }

    #[test]
    fn a_tabs_own_rows_are_the_spaces_too() {
        let row = |kind: &str| ShelfSpec::new(kind, true);
        let mut theme = presets::classic();
        theme.tabs = vec![TabSpec::new("Home", Layout::Worlds, "all")];
        theme.tabs[0].shelves = Some(vec![row("recent"), row("provider:top-movies"), row(videos::CHANNELS), row("installed")]);
        let rows = |space| {
            let tab = validate(theme.clone(), space).tabs.remove(0);
            (tab.layout, tab.shelves.map(|rows| rows.into_iter().map(|row| row.kind).collect::<Vec<_>>()))
        };
        let kinds = |kinds: &[&str]| Some(kinds.iter().map(|kind| kind.to_string()).collect::<Vec<String>>());
        assert_eq!(rows(Space::Games), (Layout::Worlds, kinds(&["recent", "installed"])));
        assert_eq!(rows(Space::Watch), (Layout::Shelves, None), "Settings has the home's rows, and nothing here has a system");
        assert_eq!(rows(Space::Youtube), (Layout::Shelves, kinds(&["recent", videos::CHANNELS])));
    }

    #[test]
    fn my_list_comes_right_after_the_home() {
        let mut bare = presets::cinema();
        bare.tabs.retain(|tab| tab.source == "all");
        let theme = present(bare, Space::Watch);
        let sources: Vec<&str> = theme.tabs.iter().map(|tab| tab.source.as_str()).collect();
        assert_eq!(sources, ["all", "shelf", "type:movie", "type:series", "type:anime"]);
        assert_eq!(theme.tabs[1].layout, Layout::Carousel);
    }

    #[test]
    fn a_saved_theme_takes_the_new_names_unless_the_person_chose_theirs() {
        let mut old = presets::cinema();
        old.tabs = vec![
            TabSpec::new("Assistir", Layout::Cinema, "all"),
            TabSpec::new("Movies", Layout::Grid, "type:movie"),
            TabSpec::new("Estante", Layout::Shelves, "shelf"),
        ];
        renew_tabs(&mut old);
        let tabs: Vec<(&str, Layout, &str)> = old.tabs.iter().map(|tab| (tab.name.as_str(), tab.layout, tab.source.as_str())).collect();
        assert_eq!(
            tabs,
            [("Home", Layout::Cinema, "all"), ("My list", Layout::Carousel, "shelf"), ("Movies", Layout::Grid, "type:movie")],
            "the home keeps the theme's layout"
        );

        let mut named = presets::cinema();
        named.tabs = vec![TabSpec::new("Films", Layout::Cinema, "all"), TabSpec::new("Mine", Layout::Shelves, "shelf")];
        let before = named.tabs.clone();
        renew_tabs(&mut named);
        assert_eq!(named.tabs, before);
    }

    #[test]
    fn a_presets_layouts_reach_watch() {
        let theme = present(presets::living_room(), Space::Watch);
        assert_eq!(theme.tabs[0].layout, Layout::Xbox, "the Series X home is the theme's");
        let cinema = present(presets::cinema(), Space::Watch);
        assert_eq!(cinema.tabs[0].layout, Layout::Cinema);
        // The catalogues the space adds are grids; the preset's Library grid — a
        // second tab of everything — does not follow the theme there.
        let layout = |source: &str| cinema.tabs.iter().find(|tab| tab.source == source).map(|tab| tab.layout);
        for source in ["type:movie", "type:series", "type:anime"] {
            assert_eq!(layout(source), Some(Layout::Grid));
        }
        assert!(!cinema.tabs.iter().any(|tab| tab.layout == Layout::Grid && tab.source == "all"));
    }

    #[test]
    fn a_theme_brings_one_tab_of_everything_and_the_catalogues() {
        for preset in presets::all() {
            let theme = present(preset.clone(), Space::Watch);
            assert_eq!(
                theme.tabs.iter().filter(|tab| tab.source == "all").count(),
                1,
                "{} brings more than one tab of everything: {:?}",
                preset.id,
                theme.tabs
            );
            assert!(theme.tabs.iter().any(|tab| tab.source == "type:movie"), "{} loses Movies", preset.id);
            assert!(theme.tabs.iter().any(|tab| tab.source == "type:series"), "{} loses Series", preset.id);
            assert!(theme.tabs.iter().any(|tab| tab.source == "shelf"), "{} loses the Shelf", preset.id);
        }
    }

    /// Only taking a theme trims the second tab of everything: a load must not
    /// undo a tab the person added by hand.
    #[test]
    fn a_second_tab_of_everything_survives_a_load() {
        let mut theme = present(presets::classic(), Space::Watch);
        theme.tabs.push(TabSpec::new("Everything", Layout::Grid, "all"));
        let loaded = validate(theme, Space::Watch);
        assert_eq!(loaded.tabs.iter().filter(|tab| tab.source == "all").count(), 2, "validate removes what Watch cannot draw, not an edit");
    }

    #[test]
    fn validate_is_idempotent_and_keeps_edits() {
        let mut theme = present(presets::classic(), Space::Watch);
        theme.tabs[0].name = "Films".into();
        theme.tabs[1].source = "genre:Drama".into();
        let once = validate(theme.clone(), Space::Watch);
        let twice = validate(once.clone(), Space::Watch);
        assert_eq!(once, twice, "validating a validated theme changes nothing");
        assert_eq!(once.tabs[0].name, "Films", "a name the person chose is not rewritten");
        assert_eq!(once.tabs[1].source, "genre:Drama");
    }

    #[test]
    fn watch_projection_keeps_the_theme_look() {
        let mut theme = presets::cinema();
        theme.colors.background = "#112233".into();
        theme.interface.label = "My channel".into();
        let projected = present(theme, Space::Watch);
        assert_eq!(projected.colors.background, "#112233");
        assert_eq!(projected.interface.label, "My channel");
    }

    #[test]
    fn a_shelf_tab_does_not_reach_the_games() {
        let mut theme = presets::classic();
        theme.tabs.push(TabSpec::new("Shelf", Layout::Shelves, "shelf"));
        theme.shelves.push(ShelfSpec { kind: "provider:top-movies".into(), on: true, title: "Top movies".into() });
        let games = validate(theme, Space::Games);
        assert!(games.tabs.iter().all(|tab| tab.source != "shelf"));
        assert!(games.shelves.iter().all(|shelf| !shelf.kind.starts_with("provider:")));
    }

    #[test]
    fn the_upstream_home_word_is_read_as_home() {
        let mut theme = presets::cinema();
        let named = theme.tabs.iter().any(|tab| tab.name == "All games");
        assert!(named, "Cinema's home tab is the case this covers");
        let watch = validate(theme.clone(), Space::Watch);
        let home = watch.tabs.iter().position(|tab| tab.source == "all").expect("the home tab");
        assert_eq!(watch.tabs[home].name, "Home");
        // A name the person chose stays (the home tab is not always the first:
        // a tab this space cannot show is dropped before it).
        let at = theme.tabs.iter().position(|tab| tab.source == "all").expect("the preset's home tab");
        theme.tabs[at].name = "Films".into();
        let watched = validate(theme, Space::Watch);
        let home = watched.tabs.iter().find(|tab| tab.source == "all").expect("the home tab");
        assert_eq!(home.name, "Films");
    }

    #[test]
    fn the_watch_menu_carries_statistics_because_it_is_the_recap_there() {
        for theme in [presets::minimal(), presets::classic(), presets::cinema()] {
            let watch = present(theme, Space::Watch);
            assert!(watch.menu.items.iter().any(|item| item.item == "statistics"), "☰ → Statistics opens the recap in Watch");
            assert!(watch.menu.items.iter().any(|item| item.item == "customize"));
        }
        // Whatever order a theme had, statistics comes before customize when added.
        let mut theme = presets::classic();
        theme.menu.items.retain(|item| item.item == "settings");
        let watch = present(theme, Space::Watch);
        let at = |item: &str| watch.menu.items.iter().position(|entry| entry.item == item).unwrap_or(usize::MAX);
        assert!(at("statistics") < at("customize"), "the menu reads item by item: {:?}", watch.menu.items);
    }

    #[test]
    fn a_theme_brings_no_rails_to_watch() {
        let mut theme = presets::classic();
        theme.shelves.push(ShelfSpec { kind: "provider:top-movies".into(), on: true, title: "Top movies".into() });
        let watch = present(theme, Space::Watch);
        assert!(watch.shelves.is_empty(), "Settings → Watch → Home owns the first page");
    }

    #[test]
    fn a_theme_may_bring_an_extensions_shelf_to_watch() {
        let mut theme = presets::classic();
        theme.shelves.push(ShelfSpec { kind: "provider:top-movies".into(), on: true, title: "Top movies".into() });
        theme.shelves.push(ShelfSpec { kind: "ext:cinema-plus.continue".into(), on: true, title: String::new() });
        theme.shelves.push(ShelfSpec { kind: "ext:cinema-plus.new".into(), on: false, title: "New".into() });
        let watch = present(theme, Space::Watch);
        let kinds: Vec<&str> = watch.shelves.iter().map(|shelf| shelf.kind.as_str()).collect();
        assert_eq!(
            kinds,
            ["ext:cinema-plus.continue", "ext:cinema-plus.new"],
            "an extension's shelf is the one the theme may place here; switched-off ones are kept for the switch, the home leaves them out"
        );
    }

    #[test]
    fn two_favourites_tabs_become_one_shelf() {
        let mut theme = presets::cinema();
        theme.tabs.push(TabSpec::new("Favourites", Layout::Grid, "favourites"));
        let watch = validate(theme, Space::Watch);
        assert_eq!(watch.tabs.iter().filter(|tab| tab.source == "shelf").count(), 1);
    }

    #[test]
    fn a_watch_style_hint_never_reaches_the_games() {
        let mut theme = presets::classic();
        theme.extra.insert("watchPage".into(), serde_json::json!({ "style": "poster" }));
        let watch = validate(theme.clone(), Space::Watch);
        assert!(watch.extra.contains_key("watchPage"), "the film page keeps the theme's hint");
        let games = validate(theme, Space::Games);
        assert!(!games.extra.contains_key("watchPage"), "the games' copy never carries it");
    }

    #[test]
    fn a_theme_with_no_usable_tab_gets_a_home() {
        let mut theme = presets::classic();
        theme.tabs = vec![TabSpec::new("Installed games", Layout::Grid, "installed")];
        let watch = validate(theme, Space::Watch);
        assert_eq!(watch.tabs.len(), 1);
        assert_eq!(watch.tabs[0].source, "all");
    }
}
