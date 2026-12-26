//! The Watch space's pages: which ones there are, their order, how each is laid
//! out and what it shows.
//!
//! A theme is the look. The pages are the person's, so they are kept beside the
//! theme in `console-watch.json` ([`ConsolePrefs::extra`], like
//! [`super::page_config`]) and the theme's `tabs`, which every console screen
//! reads, are written from them ([`compose`]) after each load and each change.
//! Taking a theme gives the pages its layouts and nothing else, and no change
//! here makes a theme read as changed.
//!
//! The home's rows are not here: `homeRails` in the Watch settings holds them,
//! because the library's refresh asks the sources for them ([`Rails`]).

use heronite_data::console_theme::{ConsolePrefs, Layout, TabSpec, MAX_TABS};
use heronite_i18n::tr;
use heronite_watch::settings::{CONTINUE_RAIL, LIST_RAIL};
use serde_json::{json, Value as Json};

use super::my_list::{List, SOURCE as MY_LIST};
use super::space_theme::made_for;
use crate::console::list::{Row, Value};
use crate::console::theme_rows::{layout_name, Arg, Command, Ctx};
use crate::icons::Icon;

pub const HOME: &str = "all";
/// The pages the space has, in the order a fresh one shows them.
const STANDARD: [&str; 5] = [HOME, MY_LIST, "type:movie", "type:series", "type:anime"];

/// Where [`ConsolePrefs::extra`] holds the pages, My list's lists and the
/// layouts the theme in use gives.
const PAGES: &str = "watchPages";
const LISTS: &str = "watchLists";
pub(super) const THEME_LAYOUTS: &str = "watchThemeLayouts";

#[derive(Clone, Debug, PartialEq)]
struct Page {
    /// What it shows, as a tab's source.
    source: String,
    on: bool,
    /// The person's name for it; empty follows ours.
    name: String,
    /// The person's layout for it; `None` follows the theme's.
    layout: Option<Layout>,
}

impl Page {
    fn new(source: &str, on: bool) -> Self {
        Self { source: source.to_owned(), on, name: String::new(), layout: None }
    }

    fn read(value: &Json) -> Option<Self> {
        let text = |key| value.get(key).and_then(Json::as_str);
        Some(Self {
            source: text("source")?.to_owned(),
            on: value.get("on").and_then(Json::as_bool).unwrap_or(true),
            name: text("name").unwrap_or_default().to_owned(),
            layout: text("layout").and_then(Layout::parse),
        })
    }

    fn write(&self) -> Json {
        json!({ "source": self.source, "on": self.on, "name": self.name, "layout": self.layout.map(Layout::as_str) })
    }

    fn label(&self) -> String {
        if self.name.is_empty() {
            label(&self.source)
        } else {
            self.name.clone()
        }
    }
}

/// One of My list's lists, and whether it is offered.
type Listed = (List, bool);

/// Our name for the page `source` names.
fn label(source: &str) -> String {
    match source {
        HOME => tr!("Home").into(),
        MY_LIST => tr!("My list").into(),
        "type:movie" => tr!("Movies").into(),
        "type:series" => tr!("Series").into(),
        "type:anime" => tr!("Anime").into(),
        other => other.split_once(':').map_or(other, |(_, value)| value).to_owned(),
    }
}

fn kept_pages(prefs: &ConsolePrefs) -> Option<Vec<Page>> {
    Some(prefs.extra.get(PAGES)?.as_array()?.iter().filter_map(Page::read).collect())
}

fn keep_pages(prefs: &mut ConsolePrefs, pages: &[Page]) {
    prefs.extra.insert(PAGES.into(), pages.iter().map(Page::write).collect());
}

fn keep_lists(prefs: &mut ConsolePrefs, lists: &[Listed]) {
    prefs.extra.insert(LISTS.into(), lists.iter().map(|(list, on)| json!({ "id": list.id(), "on": on })).collect());
}

/// The layout the theme in use gives the page: its own, else the one the page
/// was made for.
fn theme_layout(prefs: &ConsolePrefs, source: &str) -> Layout {
    let given = prefs.extra.get(THEME_LAYOUTS).and_then(|layouts| layouts.get(source)?.as_str().and_then(Layout::parse));
    given.filter(|layout| !was_our_default(source, *layout)).unwrap_or_else(|| made_for(source))
}

/// Whether `layout` is what the page was by default once (My list a grid; the
/// catalogues each their own way, in 2.12.0): a file that gives it as the theme's
/// repeats us, not the theme.
fn was_our_default(source: &str, layout: Layout) -> bool {
    matches!(
        (source, layout),
        (MY_LIST, Layout::Grid) | ("type:movie", Layout::Spotlight) | ("type:series", Layout::Shelves) | ("type:anime", Layout::Cinema)
    )
}

/// The pages, the home first and always on. A file from before they were kept
/// apart has them as its theme's tabs.
fn read(prefs: &ConsolePrefs) -> Vec<Page> {
    let mut pages: Vec<Page> = kept_pages(prefs).unwrap_or_else(|| from_tabs(prefs));
    let mut seen = std::collections::HashSet::new();
    pages.retain(|page| seen.insert(page.source.clone()));
    for source in STANDARD {
        if !pages.iter().any(|page| page.source == source) {
            pages.push(Page::new(source, false));
        }
    }
    let home = pages.iter().position(|page| page.source == HOME).unwrap_or(0);
    let mut first = pages.remove(home);
    first.on = true;
    pages.insert(0, first);
    pages
}

/// The pages of a file that only had tabs: what was there stays as it was, and
/// what had been removed is offered, off.
fn from_tabs(prefs: &ConsolePrefs) -> Vec<Page> {
    prefs
        .theme
        .tabs
        .iter()
        .map(|tab| Page {
            source: tab.source.clone(),
            on: true,
            name: if tab.name == label(&tab.source) { String::new() } else { tab.name.clone() },
            // My list was a grid by default then, so a grid is nobody's choice.
            layout: (tab.layout != theme_layout(prefs, &tab.source) && !(tab.source == MY_LIST && tab.layout == Layout::Grid))
                .then_some(tab.layout),
        })
        .collect()
}

/// Writes the theme's tabs from the pages. After every load and every change.
pub fn compose(prefs: &mut ConsolePrefs) {
    let pages = read(prefs);
    prefs.theme.tabs = pages
        .iter()
        .filter(|page| page.on)
        .take(MAX_TABS)
        .map(|page| TabSpec::new(&page.label(), page.layout.unwrap_or_else(|| theme_layout(prefs, &page.source)), &page.source))
        .collect();
    keep_pages(prefs, &pages);
}

/// Whether the file keeps its pages apart from the theme.
pub fn kept(prefs: &ConsolePrefs) -> bool {
    prefs.extra.contains_key(PAGES)
}

/// The results grid the filters open over the page `source` names: how far after the
/// theme's tabs it keeps its place, and what it lists. A catalogue page has its own;
/// any other shares the one of the whole library.
pub fn results_grid(source: &str) -> (usize, &'static str) {
    match source {
        "type:movie" => (1, "type:movie"),
        "type:series" => (2, "type:series"),
        "type:anime" => (3, "type:anime"),
        _ => (0, HOME),
    }
}

/// For a file from before: what its theme gives, so only a layout the person
/// changed is theirs.
pub fn adopt(prefs: &mut ConsolePrefs) {
    if let Some(base) = super::prefs::preset(&prefs.based_on) {
        let layouts = layouts_of(&super::space_theme::present(base, crate::collection::Space::Watch).tabs);
        prefs.extra.insert(THEME_LAYOUTS.into(), layouts);
    }
}

fn layouts_of(tabs: &[TabSpec]) -> Json {
    let mut layouts = serde_json::Map::new();
    for tab in tabs {
        layouts.entry(tab.source.clone()).or_insert_with(|| tab.layout.as_str().into());
    }
    layouts.into()
}

/// Keeps the layouts of the theme just taken (its `tabs` are still its own).
pub fn on_theme_taken(prefs: &mut ConsolePrefs) {
    super::prefs::keep_theme_base(prefs);
    let layouts = layouts_of(&prefs.theme.tabs);
    prefs.extra.insert(THEME_LAYOUTS.into(), layouts);
}

/// Every page back to the theme's layout; which ones show, and where, stays.
pub fn forget_layouts(prefs: &mut ConsolePrefs) {
    if let Some(mut pages) = kept_pages(prefs) {
        pages.iter_mut().for_each(|page| page.layout = None);
        keep_pages(prefs, &pages);
    }
}

/// Drops the pages, for a file made from another space's prefs.
pub fn clear(prefs: &mut ConsolePrefs) {
    for key in [PAGES, LISTS, THEME_LAYOUTS] {
        prefs.extra.remove(key);
    }
}

fn listed(prefs: &ConsolePrefs) -> Vec<Listed> {
    let kept = prefs.extra.get(LISTS).and_then(Json::as_array).map_or(&[][..], Vec::as_slice);
    let kept = kept
        .iter()
        .filter_map(|value| Some((List::by_id(value.get("id")?.as_str()?)?, value.get("on").and_then(Json::as_bool).unwrap_or(true))));
    let mut lists: Vec<Listed> = Vec::new();
    for (list, on) in kept.chain(List::ALL.map(|list| (list, true))) {
        if !lists.iter().any(|(other, _)| *other == list) {
            lists.push((list, on));
        }
    }
    lists
}

/// The lists My list offers, in the person's order. Never empty.
pub fn lists(prefs: &ConsolePrefs) -> Vec<List> {
    let shown: Vec<List> = listed(prefs).into_iter().filter(|(_, on)| *on).map(|(list, _)| list).collect();
    if shown.is_empty() {
        vec![List::Watchlist]
    } else {
        shown
    }
}

/// What the Customize panel edits beside the prefs.
#[derive(Clone, Debug, Default)]
pub struct Panel {
    /// The source of the page behind the panel.
    pub page: String,
    pub rails: Rails,
}

/// One row the home can show.
#[derive(Clone, Debug, PartialEq)]
pub struct Rail {
    pub id: String,
    pub title: String,
    pub on: bool,
}

/// The home's rows as the panel lists them: the ones on in the order the page
/// draws them, then the person's own when off. The rest wait under "Add a row".
/// A row turned off keeps its place here until the panel closes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rails {
    pub shown: Vec<Rail>,
    pub more: Vec<Rail>,
    /// Rows the settings name and this build does not know: kept as they are.
    unknown: Vec<String>,
}

impl Rails {
    /// `ids` is `homeRails`; `offered` every collection a source declares, with
    /// its name.
    pub fn new(ids: &[String], offered: Vec<(String, String)>) -> Self {
        let own =
            [(CONTINUE_RAIL.to_owned(), tr!("Continue watching").to_owned()), (LIST_RAIL.to_owned(), tr!("From your list").to_owned())];
        let mut rails = Self::default();
        let mut known: Vec<(String, String)> = own.into_iter().chain(offered).collect();
        for id in ids {
            // Continue watching is one row, whatever service its id names.
            let wanted = if id.starts_with("continue:") { CONTINUE_RAIL } else { id.as_str() };
            match known.iter().position(|(known, _)| known == wanted) {
                Some(at) => {
                    let (id, title) = known.remove(at);
                    rails.shown.push(Rail { id, title, on: true });
                }
                None if wanted != CONTINUE_RAIL && !rails.shown.iter().any(|rail| rail.id == *id) => rails.unknown.push(id.clone()),
                None => {}
            }
        }
        for (id, title) in known {
            let rail = Rail { on: false, title, id };
            if rail.id == CONTINUE_RAIL || rail.id == LIST_RAIL {
                rails.shown.push(rail);
            } else {
                rails.more.push(rail);
            }
        }
        rails
    }

    /// `homeRails` as it is now.
    pub fn ids(&self) -> Vec<String> {
        self.shown.iter().filter(|rail| rail.on).map(|rail| rail.id.clone()).chain(self.unknown.iter().cloned()).collect()
    }

    /// Applies a command of the panel; whether anything changed.
    pub fn run(&mut self, cmd: &Command) -> bool {
        if let (RAIL_ADD, Arg::Pick(id)) = (cmd.id.as_str(), &cmd.arg) {
            let Some(at) = self.more.iter().position(|rail| rail.id == *id) else { return false };
            let rail = self.more.remove(at);
            self.shown.push(Rail { on: true, ..rail });
            return true;
        }
        let Some(at) = index_of(&cmd.id, RAIL).filter(|at| *at < self.shown.len()) else { return false };
        match &cmd.arg {
            Arg::Value(Value::Toggle(on)) => std::mem::replace(&mut self.shown[at].on, *on) != *on,
            Arg::Move(by) => moved(&mut self.shown, at, *by, 0),
            _ => false,
        }
    }

    /// The rows a fresh home has.
    pub fn reset(&mut self) {
        let ids = [CONTINUE_RAIL.to_owned(), LIST_RAIL.to_owned()];
        let offered = self.shown.drain(..).chain(self.more.drain(..)).filter(|rail| !ids.contains(&rail.id));
        let offered = offered.map(|rail| (rail.id, rail.title)).collect();
        *self = Self { unknown: std::mem::take(&mut self.unknown), ..Self::new(&ids, offered) };
    }
}

/// Moves `v[at]` one place, never above `first`.
fn moved<T>(v: &mut [T], at: usize, by: i32, first: usize) -> bool {
    let Some(to) = at.checked_add_signed(by.signum() as isize).filter(|to| *to >= first && *to < v.len()) else { return false };
    if at < first {
        return false;
    }
    v.swap(at, to);
    true
}

// ---------------------------------------------------------------- The panel.

const RAIL: &str = "rail.";
const RAIL_ADD: &str = "rail.add";
const PAGE: &str = "pages.";
const LIST: &str = "list.";
const LAYOUT: &str = "page.layout";
pub const RESET: &str = "page.reset";

fn index_of(id: &str, prefix: &str) -> Option<usize> {
    id.strip_prefix(prefix)?.parse().ok()
}

/// Whether X lifts the row. The home stays first.
pub fn movable(id: &str) -> bool {
    index_of(id, RAIL).is_some() || index_of(id, LIST).is_some() || index_of(id, PAGE).is_some_and(|at| at > 0)
}

/// Whether the row is one of the home's, which are not in the prefs.
pub fn is_rail(id: &str) -> bool {
    id.starts_with(RAIL)
}

pub fn is_add_rail(id: &str) -> bool {
    id == RAIL_ADD
}

/// "This page": the page behind the panel.
pub fn page_rows(cx: &Ctx) -> Vec<Row> {
    let panel = &cx.data.watch;
    let pages = read(cx.prefs);
    let Some(page) = pages.iter().find(|page| page.source == panel.page) else { return Vec::new() };
    let theme = tr!("The theme's ({layout})", layout = tr(layout_name(theme_layout(cx.prefs, &page.source))));
    let layouts = std::iter::once(theme).chain(Layout::ALL.iter().map(|layout| tr(layout_name(*layout)).to_owned()));
    let at = page.layout.and_then(|layout| Layout::ALL.iter().position(|other| *other == layout)).map_or(0, |at| at + 1);
    let mut rows = vec![Row::header(page.label()), Row::choice(LAYOUT, tr!("Layout"), layouts.map(Into::into).collect(), at)];
    if page.source == HOME {
        rows.push(Row::header(tr!("Rows")));
        rows.extend(panel.rails.shown.iter().enumerate().map(|(i, rail)| Row::toggle(format!("{RAIL}{i}"), rail.title.clone(), rail.on)));
        if !panel.rails.more.is_empty() {
            rows.push(Row::action(RAIL_ADD, tr!("Add a row…")).icon(Icon::Add));
        }
    }
    if page.source == MY_LIST {
        rows.push(Row::header(tr!("Lists")));
        rows.extend(listed(cx.prefs).iter().enumerate().map(|(i, (list, on))| Row::toggle(format!("{LIST}{i}"), list.label(), *on)));
    }
    rows.push(Row::action(RESET, tr!("Reset this page")).icon(Icon::History));
    rows
}

/// "Pages": which ones there are, and their order.
pub fn pages_rows(cx: &Ctx) -> Vec<Row> {
    let pages = read(cx.prefs);
    let full = pages.iter().filter(|page| page.on).count() >= MAX_TABS;
    pages
        .iter()
        .enumerate()
        .map(|(i, page)| {
            let row = Row::toggle(format!("{PAGE}{i}"), page.label(), page.on);
            match (page.source.as_str(), page.on) {
                (HOME, _) => row.desc(tr!("Always first.")).enabled(false),
                (_, false) if full => row.enabled(false),
                _ => row,
            }
        })
        .collect()
}

/// The sheet of "Add a row…".
pub fn rail_picks(rails: &Rails) -> Vec<Row> {
    rails.more.iter().map(|rail| Row::action(rail.id.clone(), rail.title.clone())).collect()
}

/// Applies a command of these rows to the prefs. `false`: it is not one of them.
pub fn apply(prefs: &mut ConsolePrefs, cmd: &Command, panel: &Panel) -> bool {
    let id = cmd.id.as_str();
    if let Some(at) = index_of(id, PAGE) {
        let mut pages = read(prefs);
        match &cmd.arg {
            Arg::Value(Value::Toggle(on)) if at > 0 && at < pages.len() => pages[at].on = *on,
            Arg::Move(by) => {
                moved(&mut pages, at, *by, 1);
            }
            _ => {}
        }
        keep_pages(prefs, &pages);
        return true;
    }
    if let Some(at) = index_of(id, LIST) {
        let mut lists = listed(prefs);
        match &cmd.arg {
            // One list stays: a page of none has nothing to say.
            Arg::Value(Value::Toggle(on)) if at < lists.len() => {
                if *on || lists.iter().filter(|(_, on)| *on).count() > 1 {
                    lists[at].1 = *on;
                }
            }
            Arg::Move(by) => {
                moved(&mut lists, at, *by, 0);
            }
            _ => {}
        }
        keep_lists(prefs, &lists);
        return true;
    }
    if id != LAYOUT && id != RESET {
        return false;
    }
    let mut pages = read(prefs);
    if let Some(page) = pages.iter_mut().find(|page| page.source == panel.page) {
        match &cmd.arg {
            Arg::Value(Value::Choice { index, .. }) => page.layout = index.checked_sub(1).and_then(|at| Layout::ALL.get(at).copied()),
            Arg::Press => page.layout = None,
            _ => {}
        }
    }
    keep_pages(prefs, &pages);
    if id == RESET && panel.page == MY_LIST {
        prefs.extra.remove(LISTS);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection::Space;
    use crate::fork::watch::prefs::{own_theme, reset};
    use crate::fork::watch::space_theme::present;
    use heronite_data::console_theme::presets;

    fn fresh() -> ConsolePrefs {
        let mut prefs = ConsolePrefs::default();
        reset(&mut prefs);
        compose(&mut prefs);
        prefs
    }

    fn sources(prefs: &ConsolePrefs) -> Vec<&str> {
        prefs.theme.tabs.iter().map(|tab| tab.source.as_str()).collect()
    }

    fn take(prefs: &mut ConsolePrefs, theme: heronite_data::console_theme::ConsoleTheme) {
        prefs.theme = present(theme, Space::Watch);
        super::super::page_config::on_theme_taken(prefs);
        compose(prefs);
    }

    fn on(page: &str) -> Panel {
        Panel { page: page.into(), ..Default::default() }
    }

    fn toggle(id: &str, to: bool) -> Command {
        Command::changed(id, Value::Toggle(to))
    }

    #[test]
    fn a_fresh_space_has_every_page() {
        assert_eq!(sources(&fresh()), STANDARD);
    }

    #[test]
    fn a_theme_changes_the_layouts_and_not_the_pages() {
        let mut prefs = fresh();
        assert!(apply(&mut prefs, &toggle("pages.4", false), &on(HOME)));
        assert!(apply(&mut prefs, &Command::new("pages.3", Arg::Move(-1)), &on(HOME)));
        compose(&mut prefs);
        assert_eq!(sources(&prefs), [HOME, MY_LIST, "type:series", "type:movie"]);
        take(&mut prefs, presets::cinema());
        assert_eq!(sources(&prefs), [HOME, MY_LIST, "type:series", "type:movie"], "the pages are the person's");
        assert_eq!(prefs.theme.tabs[0].layout, Layout::Cinema, "the home takes the theme's layout");
    }

    #[test]
    fn a_layout_the_person_chose_outlives_the_theme_and_goes_with_a_reset() {
        let mut prefs = fresh();
        let xbox = Layout::ALL.iter().position(|layout| *layout == Layout::Xbox).unwrap() + 1;
        let choice = |index| Command::changed(LAYOUT, Value::Choice { options: Vec::new(), index });
        apply(&mut prefs, &choice(xbox), &on(HOME));
        take(&mut prefs, presets::cinema());
        assert_eq!(prefs.theme.tabs[0].layout, Layout::Xbox);
        apply(&mut prefs, &choice(0), &on(HOME));
        compose(&mut prefs);
        assert_eq!(prefs.theme.tabs[0].layout, Layout::Cinema, "back to the theme's");
        apply(&mut prefs, &choice(xbox), &on(HOME));
        reset(&mut prefs);
        compose(&mut prefs);
        assert_eq!(prefs.theme.tabs[0].layout, own_theme().tabs[0].layout);
    }

    #[test]
    fn my_list_is_a_carousel_unless_the_person_wants_a_grid() {
        let my_list = |prefs: &ConsolePrefs| prefs.theme.tabs.iter().find(|tab| tab.source == MY_LIST).unwrap().layout;
        let mut prefs = fresh();
        assert_eq!(my_list(&prefs), Layout::Carousel);
        // A file from when the default was a grid.
        prefs.extra.insert(THEME_LAYOUTS.into(), json!({ MY_LIST: "grid" }));
        compose(&mut prefs);
        assert_eq!(my_list(&prefs), Layout::Carousel);
        let grid = Layout::ALL.iter().position(|layout| *layout == Layout::Grid).unwrap() + 1;
        apply(&mut prefs, &Command::changed(LAYOUT, Value::Choice { options: Vec::new(), index: grid }), &on(MY_LIST));
        compose(&mut prefs);
        assert_eq!(my_list(&prefs), Layout::Grid);
    }

    #[test]
    fn the_catalogues_are_grids_unless_the_person_wants_another_look() {
        let layouts = |prefs: &ConsolePrefs| prefs.theme.tabs.iter().skip(2).map(|tab| tab.layout).collect::<Vec<_>>();
        let own = [Layout::Grid; 3];
        let mut prefs = fresh();
        assert_eq!(layouts(&prefs), own);
        // A file from when each had its own look.
        let looks = [("type:movie", Layout::Spotlight), ("type:series", Layout::Shelves), ("type:anime", Layout::Cinema)];
        let looks: serde_json::Map<String, Json> =
            looks.map(|(source, layout)| (source.to_owned(), layout.as_str().into())).into_iter().collect();
        prefs.extra.insert(THEME_LAYOUTS.into(), looks.into());
        compose(&mut prefs);
        assert_eq!(layouts(&prefs), own);
        let shelves = Layout::ALL.iter().position(|layout| *layout == Layout::Shelves).unwrap() + 1;
        apply(&mut prefs, &Command::changed(LAYOUT, Value::Choice { options: Vec::new(), index: shelves }), &on("type:series"));
        compose(&mut prefs);
        assert_eq!(layouts(&prefs), [Layout::Grid, Layout::Shelves, Layout::Grid]);
    }

    #[test]
    fn a_file_with_only_tabs_keeps_them_and_is_offered_the_rest() {
        let mut prefs = fresh();
        clear(&mut prefs);
        prefs.theme.tabs = vec![
            TabSpec::new("Films", Layout::Cinema, HOME),
            TabSpec::new("Drama", Layout::Grid, "genre:Drama"),
            TabSpec::new("Movies", Layout::Grid, "type:movie"),
        ];
        let before = prefs.theme.tabs.clone();
        compose(&mut prefs);
        assert_eq!(prefs.theme.tabs, before);
        let off: Vec<String> = read(&prefs).into_iter().filter(|page| !page.on).map(|page| page.source).collect();
        assert_eq!(off, [MY_LIST, "type:series", "type:anime"]);
    }

    #[test]
    fn the_home_stays_first_and_on() {
        let mut prefs = fresh();
        apply(&mut prefs, &toggle("pages.0", false), &on(HOME));
        apply(&mut prefs, &Command::new("pages.1", Arg::Move(-1)), &on(HOME));
        compose(&mut prefs);
        assert_eq!(sources(&prefs), STANDARD);
        assert!(!movable("pages.0") && movable("pages.1"));
    }

    #[test]
    fn my_list_offers_the_lists_left_on_and_never_none() {
        let mut prefs = fresh();
        assert_eq!(lists(&prefs), List::ALL);
        apply(&mut prefs, &toggle("list.0", false), &on(MY_LIST));
        apply(&mut prefs, &Command::new("list.2", Arg::Move(-1)), &on(MY_LIST));
        assert_eq!(lists(&prefs), [List::Watched, List::Favourites]);
        apply(&mut prefs, &toggle("list.1", false), &on(MY_LIST));
        apply(&mut prefs, &toggle("list.2", false), &on(MY_LIST));
        assert_eq!(lists(&prefs), [List::Favourites], "the last one stays");
        apply(&mut prefs, &Command::new(RESET, Arg::Press), &on(MY_LIST));
        assert_eq!(lists(&prefs), List::ALL);
    }

    fn ids(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn the_rows_keep_their_order_and_every_one_turns_off() {
        let offered = vec![("tmdb:popular:movie".to_owned(), "Popular".to_owned()), ("tmdb:top-rated:movie".to_owned(), "Top".to_owned())];
        let mut rails = Rails::new(&ids(&["tmdb:popular:movie", "continue:other", "later:rail"]), offered);
        assert_eq!(rails.shown.len(), 3, "the person's own rows are always offered: {rails:?}");
        assert_eq!(rails.ids(), ["tmdb:popular:movie", CONTINUE_RAIL, "later:rail"], "an unknown row is not lost");
        assert!(rails.run(&Command::new("rail.1", Arg::Move(-1))));
        assert!(rails.run(&toggle("rail.0", false)));
        assert_eq!(rails.ids(), ["tmdb:popular:movie", "later:rail"], "Continue watching turns off like any other");
        assert!(rails.run(&toggle("rail.0", true)));
        assert_eq!(rails.ids()[0], CONTINUE_RAIL, "and comes back where it was");
        assert!(rails.run(&Command::new(RAIL_ADD, Arg::Pick("tmdb:top-rated:movie".into()))));
        assert!(rails.more.is_empty());
        rails.reset();
        assert_eq!(rails.ids(), [CONTINUE_RAIL, LIST_RAIL, "later:rail"]);
        assert_eq!(rails.more.len(), 2);
    }
}
