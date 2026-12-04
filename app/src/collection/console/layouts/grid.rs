//! Grid: every game of the tab in a cover grid, with Show / Sort / Status /
//! Category / Search filters on top, and the Store, System and Genre picked
//! in one chip while there are some (↑ from the first row; Y opens them all
//! in the Filters panel, `super::super::filters`). Its filters are
//! console-only state: they never change the desktop Collection's filters.
//! Show, Sort and Favourites outlast console mode (`Filters::keep_in`).

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::categories::{Categories, UNCATEGORIZED};
use heronite_data::console_theme::{GridPanel, GridPanelArt, KeptFilters, TabSpec, TileShape};
use heronite_data::{CollectionGame, Library};
use heronite_i18n::{n_, tr};

use super::super::super::CollectionView;
use super::super::choices::Pick;
use super::super::hero::{clip, HeroSize};
use super::super::sources::keys;
use super::super::tile::label_room;
use crate::collection::data::played_ago;
use crate::collection::view_filters::category_label;
use crate::collection::Space;
use crate::console::kit::{self, u};
use crate::console::look;
use crate::console::motion::{self, Axis, Glide, Goal};
use crate::console::{Btn, Hint, Pad};
use crate::fork::watch::sources as watch_sources;
use crate::icons::Icon;
use crate::theme;

pub(crate) const GAP: f32 = 18.;
pub(crate) const SIDE: f32 = 46.;
pub(crate) const PAD: f32 = 10.;

pub(crate) struct Nav {
    /// Focused filter chip (`None` = the grid has the focus).
    pub toolbar: Option<usize>,
    pub index: usize,
    pub filters: Filters,
    pub scroll: Glide,
    pub reveal: bool,
    /// The filters changed: back to the top at once.
    pub restart: bool,
    pub cols: usize,
    /// The title the focus is on, by key. A page landing rebuilds the list; the
    /// focus follows the **title**, never the index, so what the person is on
    /// does not change under them.
    anchor: super::FocusAnchor,
    /// The order the grid last drew. A page landing appends to it instead of
    /// sorting the whole list again while the person scrolls (`DrawnOrder`).
    order: super::DrawnOrder,
    /// The view that order was built for (the search and the filters): any
    /// change of them is a new list, which sorts in full.
    order_for: Option<(String, Filters)>,
}

impl Default for Nav {
    fn default() -> Self {
        Self {
            toolbar: None,
            index: 0,
            filters: Filters::default(),
            scroll: Glide::new(Axis::Y),
            reveal: false,
            restart: false,
            cols: 6,
            anchor: super::FocusAnchor::default(),
            order: super::DrawnOrder::default(),
            order_for: None,
        }
    }
}

impl Nav {
    /// Records the tile the focus moved to (`keys[i]`): what a later rebuild
    /// follows.
    fn anchor_at(&mut self, keys: &[SharedString], i: usize) {
        self.anchor.record(keys, i);
    }

    /// Puts the focus back on the title it was on, when the rebuilt list still
    /// holds it; otherwise the index is only clamped. Called before the grid
    /// draws, never by a press: a press sets both the index and the anchor.
    fn follow_anchor(&mut self, keys: &[SharedString]) {
        self.anchor.follow(keys, &mut self.index);
        self.index = self.index.min(keys.len().saturating_sub(1));
    }
}

/// What a Grid shows (its chips and the Filters panel edit it).
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Filters {
    /// Index in [`SHOW`].
    pub show: usize,
    /// Only the favourites (on top of `show`).
    pub favourites: bool,
    /// Index in [`SORT`].
    pub sort: usize,
    /// 0 = any, else the library's status `status - 1`.
    pub status: usize,
    /// Index in [`category_options`].
    pub category: usize,
    /// 0 = any, else the smart category `group - 1` (`CollectionView::smart_groups`).
    /// At most one of `category` and `group` is set: the Category chip and
    /// row go through the manual choices, then the smart ones.
    pub group: usize,
    /// Watch: 0 all, 1 films, 2 series.
    pub kind: usize,
    /// The store, system and genre picked, by the name the Filters panel
    /// lists (`None` = any; see `super::super::choices`). The genre is the
    /// games' and the Watch grid's alike.
    pub store: Option<String>,
    pub system: Option<String>,
    pub genre: Option<String>,
    /// Watch: the chosen provider, by value, for the same reason as `genre`.
    pub provider: Option<String>,
}

impl Filters {
    /// Where the Category choice is among the `category_n` manual choices
    /// ("any" included) followed by the smart categories.
    pub(crate) fn category_pick(&self, category_n: usize) -> usize {
        if self.group > 0 {
            category_n + self.group - 1
        } else {
            self.category
        }
    }

    /// Sets the Category choice to `pick` (see [`category_pick`](Self::category_pick)).
    pub(crate) fn set_category_pick(&mut self, pick: usize, category_n: usize) {
        if pick < category_n {
            (self.category, self.group) = (pick, 0);
        } else {
            (self.category, self.group) = (0, pick - category_n + 1);
        }
    }

    /// Puts the part kept for the next time console mode starts in `k`.
    pub(crate) fn keep_in(&self, k: &mut KeptFilters) {
        (k.show, k.sort, k.favourites) = (self.show, self.sort, self.favourites);
    }

    /// The filters a grid starts with: the kept ones (a value out of range,
    /// from an edited file, reads as the first), any status and category.
    pub(crate) fn from_kept(k: KeptFilters) -> Self {
        let pick = |v: usize, n: usize| if v < n { v } else { 0 };
        Self { show: pick(k.show, SHOW.len()), sort: pick(k.sort, WATCH_SORT.len()), favourites: k.favourites, ..Self::default() }
    }
}

impl Default for Filters {
    /// Every game, the one played last first.
    fn default() -> Self {
        Self {
            show: 0,
            favourites: false,
            sort: heronite_data::console_theme::SORT_LAST_PLAYED,
            status: 0,
            category: 0,
            group: 0,
            // Fork-Seam: F-008 — Watch's filters, all "any" to start.
            kind: 0,
            store: None,
            system: None,
            genre: None,
            provider: None,
        }
    }
}

pub(crate) const SHOW: [&str; 3] = [n_!("All games"), n_!("Installed"), n_!("Not installed")];
/// The orders of `Filters::sort`; the last one is by the day the game
/// entered the library, newest first.
pub(crate) const SORT: [&str; 4] = [n_!("A\u{2013}Z"), n_!("Last played"), n_!("Most played"), n_!("Recently added")];
/// The Watch grid's orders, in the order `fork/watch/filters.rs` reads them:
/// `Popular` keeps the order the feed sent (a catalogue tab must not re-sort what
/// the person is scrolling), then the three sorts a title can be ordered by.
pub(crate) const WATCH_SORT: [&str; 4] = [n_!("Popular"), n_!("A\u{2013}Z"), n_!("Newest"), n_!("Recently watched")];

/// A Watch tab's chips: media type, sort, genre, provider and search
/// (Fork-Seam: F-008; the games' chips come from [`Chip`], which has no fixed
/// count).
const WATCH_CHIPS: usize = 5;
/// The steps of the Show chip (`show`, `favourites`): all, installed,
/// favourites, not installed.
const SHOW_STEPS: [(usize, bool); 4] = [(0, false), (1, false), (0, true), (2, false)];
/// A chip of the filter bar.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Chip {
    Show,
    Sort,
    Status,
    Category,
    /// The Store, System and Genre picked in the Filters panel, together;
    /// only while one is.
    More,
    Search,
}

impl Chip {
    /// The chips of the bar over `f`.
    fn all(f: &Filters) -> Vec<Chip> {
        let mut v = vec![Chip::Show, Chip::Sort, Chip::Status, Chip::Category];
        if f.store.is_some() || f.system.is_some() || f.genre.is_some() {
            v.push(Chip::More);
        }
        v.push(Chip::Search);
        v
    }
}

/// The Category chip's values: any, each category, then the games in none
/// (only "any" while there are no categories).
pub(crate) fn category_options(cats: &Categories) -> Vec<Option<String>> {
    let mut v = vec![None];
    if !cats.is_empty() {
        v.extend(cats.names().map(|n| Some(n.to_string())));
        v.push(Some(UNCATEGORIZED.to_string()));
    }
    v
}

pub(crate) fn status_options(lib: &Library) -> Vec<SharedString> {
    std::iter::once(SharedString::from(tr!("Any status")))
        .chain(lib.statuses.iter().map(|s| SharedString::from(heronite_data::status::status_label(&s.name).to_string())))
        .collect()
}

impl Nav {
    /// Filters that show the games of a shelf of `kind` (`installed`,
    /// `favourites`, `status:<id>` with its index in the library's
    /// `status`...), the most recently played first, from the top.
    pub(super) fn show_like(&mut self, kind: &str, status: Option<usize>) {
        self.filters = Filters {
            show: usize::from(kind == "installed"),
            favourites: kind == "favourites",
            sort: 1,
            status: status.map_or(0, |i| i + 1),
            category: 0,
            group: 0,
            // Fork-Seam: F-008 — a shelf keeps no Watch filter either.
            kind: 0,
            ..Filters::default()
        };
        self.index = 0;
        self.toolbar = None;
        self.anchor.clear();
        self.restart = true;
    }

    /// Fork-Seam: F-008 — the keys of a Watch grid, in the order
    /// `fork/watch/filters.rs` applies (best search matches first).
    fn watch_keys(&self, games: &[std::sync::Arc<CollectionGame>], search: &str, fixed_kind: Option<&str>) -> Vec<SharedString> {
        let f = &self.filters;
        let folded = heronite_data::fuzzy::fold(search.trim());
        let tokens = heronite_data::fuzzy::tokens(&folded);
        let mut games: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        crate::fork::watch::filters::retain_and_sort(&mut games, f.kind, f.genre.as_deref(), f.provider.as_deref(), f.sort, fixed_kind);
        if !tokens.is_empty() {
            // Same search as the desktop Collection; stable, so the sort orders ties.
            let mut scored: Vec<(i32, &CollectionGame)> =
                games.into_iter().filter_map(|g| heronite_data::collection::search_score(g, &tokens).map(|s| (s, g))).collect();
            scored.sort_by_key(|s| std::cmp::Reverse(s.0));
            games = scored.into_iter().map(|(_, g)| g).collect();
        }
        keys(games)
    }

    /// `group`: the name of the smart category picked, shown in the Category chip.
    /// `watch` and `fixed_kind`: a Watch tab's own chips (Fork-Seam: F-008).
    fn chips(
        &self,
        lib: &Library,
        cats: &Categories,
        search: &str,
        group: Option<&str>,
        watch: bool,
        fixed_kind: Option<&str>,
    ) -> Vec<(SharedString, SharedString)> {
        let f = &self.filters;
        if watch {
            let kind = match fixed_kind {
                Some("movie") => tr!("Movies"),
                Some("series") => tr!("Series"),
                _ => match f.kind {
                    1 => tr!("Movies"),
                    2 => tr!("Series"),
                    _ => tr!("All"),
                },
            };
            let genre = f.genre.clone().unwrap_or_else(|| tr!("Any genre").to_string());
            let provider = f.provider.clone().unwrap_or_else(|| tr!("Any provider").to_string());
            // The chip names the order the grid applies (`WATCH_SORT`, the same
            // list the pad cycles): Popular is the feed's own order.
            let sort = WATCH_SORT.get(f.sort).copied().unwrap_or(WATCH_SORT[0]);
            return vec![
                (tr!("Media type").into(), kind.into()),
                (tr!("Sort").into(), tr(sort).into()),
                (tr!("Genre").into(), genre.into()),
                (tr!("Provider").into(), provider.into()),
                (tr!("Search").into(), if search.is_empty() { "\u{2014}".into() } else { search.to_string().into() }),
            ];
        }
        let status = status_options(lib);
        let category = match (group, category_options(cats).get(f.category).cloned().flatten()) {
            (Some(name), _) => name.to_string(),
            (None, None) => tr!("Any category").to_string(),
            (None, Some(name)) => category_label(&name),
        };
        let show = match (f.show, f.favourites) {
            (0, true) => tr!("Favourites").to_string(),
            (s, true) => format!("{} \u{b7} {}", heronite_i18n::tr(SHOW[s]), tr!("Favourites")),
            (s, false) => heronite_i18n::tr(SHOW[s]).to_string(),
        };
        let more: Vec<&str> = [&f.store, &f.system, &f.genre].into_iter().flatten().map(String::as_str).collect();
        Chip::all(f)
            .into_iter()
            .map(|chip| match chip {
                Chip::Show => (tr!("Show").into(), show.clone().into()),
                Chip::Sort => (tr!("Sort").into(), heronite_i18n::tr(SORT[f.sort]).into()),
                Chip::Status => (tr!("Status").into(), status.get(f.status).cloned().unwrap_or_default()),
                Chip::Category => (tr!("Category").into(), category.clone().into()),
                Chip::More => (tr!("Filters").into(), more.join(" \u{b7} ").into()),
                Chip::Search => (tr!("Search").into(), if search.is_empty() { "\u{2014}".into() } else { search.to_string().into() }),
            })
            .collect()
    }
}

/// Width of the rail of letters on the right edge, design px.
const RAIL: f32 = 30.;

/// The letters of the rail: `#` (digits and symbols), then A to Z.
fn rail_letters() -> impl Iterator<Item = char> {
    std::iter::once('#').chain('A'..='Z')
}

/// The rail letter of a game's [`sort_key`](CollectionGame::sort_key): its
/// first letter without accents, `#` for digits and symbols (they sort
/// before A).
pub(super) fn letter_of(key: &str) -> char {
    let first = key.trim_start().chars().next().unwrap_or('#');
    heronite_data::fuzzy::fold(first.encode_utf8(&mut [0; 4]))
        .chars()
        .next()
        .filter(char::is_ascii_alphabetic)
        .map_or('#', |c| c.to_ascii_uppercase())
}

/// Where LT / RT land among games sorted A–Z whose letters are `letters`:
/// the first game of the next letter, or of the previous one (of the
/// current one when the focus is not on its first game). Stays put at the ends.
pub(super) fn jump_letter(letters: &[char], i: usize, forward: bool) -> usize {
    let n = letters.len();
    if n == 0 {
        return 0;
    }
    let i = i.min(n - 1);
    if forward {
        return (i + 1..n).find(|&j| letters[j] != letters[i]).unwrap_or(n - 1);
    }
    let mut j = i;
    if j > 0 && letters[j - 1] != letters[i] {
        j -= 1;
    }
    let l = letters[j];
    while j > 0 && letters[j - 1] == l {
        j -= 1;
    }
    j
}

/// Steps a Watch chip through "any" and the list's values: `None` → the first →
/// … → the last → `None`. The selection is kept by **value**, so a page that
/// adds a genre does not change which one is chosen.
fn cycle_watch_value(current: &mut Option<String>, values: &[String]) {
    let at = current.as_ref().and_then(|chosen| values.iter().position(|value| value == chosen));
    *current = match at {
        None => values.first().cloned(),
        Some(last) => values.get(last + 1).cloned(),
    };
}

/// Width of the game panel for a window `vw` design px wide.
fn panel_width(vw: f32) -> f32 {
    (vw * 0.31).round().min(380.)
}

/// Watch titles sort by year descending: their release date is ISO or a year.
/// A "label  value" line of the facts under the art.
pub(super) fn fact(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .gap(u(12.))
        .child(div().flex_none().w(u(112.)).text_color(theme::text_dim()).child(label.into()))
        .child(div().flex_1().min_w_0().truncate().text_color(theme::text_primary()).child(value.into()))
}

/// A small label over its value (the facts of the wheel's panel).
pub(super) fn fact_cell(label: impl Into<SharedString>, value: impl IntoElement) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(u(2.))
        .child(div().text_size(u(12.)).text_color(theme::text_dim()).child(label.into()))
        .child(value)
}

/// "~12 h" for HowLongToBeat's hours.
fn hours_text(hours: f64) -> String {
    let text = if hours < 10. { format!("{hours:.1}").trim_end_matches(".0").to_string() } else { format!("{hours:.0}") };
    tr!("~{hours} h", hours = text).to_string()
}

impl CollectionView {
    /// The keys the Grid of a tab shows now (also for the layouts that reuse its filters).
    pub(crate) fn grid_keys(&mut self, tab: usize, spec: &TabSpec) -> Vec<SharedString> {
        let Some(lib) = self.lib.clone() else { return Vec::new() };
        // Every copy, so a filter that only one copy of a game passes
        // ("Installed", a store's smart category) still shows that copy.
        let games = self.console_copies(&spec.source);
        let filters = self.tab_nav(tab).grid.filters.clone();
        let search = self.console.search.clone();
        // Fork-Seam: F-008 — a Watch grid is filtered and ordered by the fork's
        // own rules (`fork/watch/filters.rs`); a game grid by the upstream ones.
        let fresh = if self.space == Space::Watch {
            let fixed_kind = spec.source.strip_prefix("type:");
            let keys = self.tab_nav(tab).grid.watch_keys(&games, &search, fixed_kind);
            self.collapse_keys(&lib, keys)
        } else {
            let keys = self.filtered_keys(&filters, &games, &lib);
            self.collapse_keys(&lib, keys)
        };
        // The library is loaded again on every page landing, mark and sync: a
        // title already drawn keeps its place and what arrived joins at the end,
        // so the grid cannot re-sort itself under the person scrolling. A new
        // search or filter set is a new list and sorts in full (`DrawnOrder`).
        let nav = &mut self.tab_nav(tab).grid;
        let wanted = (search, nav.filters.clone());
        if nav.order_for.as_ref() != Some(&wanted) {
            nav.order.reset();
            nav.order_for = Some(wanted);
        }
        nav.order.arrange(fresh)
    }

    /// LT / RT jump by letter: the theme asks for it and the games are
    /// sorted A–Z (not a search, which orders by match).
    fn grid_letters(&self, tab: usize) -> bool {
        look::theme().layouts.jump_letters
            && self.console.search.is_empty()
            && self.console.tab_navs.get(tab).is_none_or(|n| n.grid.filters.sort == 0)
    }

    fn grid_cols(&self, window: &Window, panel: bool, rail: bool) -> usize {
        let (tw, _) = self.console_tile_size();
        let vw = super::body_width(window);
        let taken = if panel { panel_width(vw) + SIDE } else { 0. } + if rail { RAIL } else { 0. };
        (((vw - 2. * SIDE - taken + GAP) / (tw + GAP)).floor() as usize).max(2)
    }

    pub(super) fn render_grid(&mut self, tab: usize, spec: &TabSpec, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(lib) = self.lib.clone() else { return div().into_any_element() };
        let panel = look::theme().layouts.grid_panel == GridPanel::Right;
        let rail = self.grid_letters(tab);
        let cols = self.grid_cols(window, panel, rail);
        let keys = self.grid_keys(tab, spec);
        // A catalog tab keeps its pages coming: the first, the next as the
        // grid's last visible row nears the end of what is loaded (the wheel and
        // the pad both move that), or the search in the box.
        if let Some(kind) = crate::collection::watch_catalog::feed_kind(&spec.source) {
            // The chips and rows the panel draws come from the provider, so the
            // tabs ask what it declares before paging.
            self.watch_catalogs_ensure(cx);
            let query = self.console.search.trim().to_owned();
            if query.is_empty() {
                self.watch_feed_clear_search(kind, cx);
                let (_, th) = self.console_tile_size();
                let line_h = th + GAP + label_room();
                let rows_total = keys.len().div_ceil(cols.max(1));
                let offset = self.tab_nav(tab).grid.scroll.handle().offset().y;
                let seen = super::in_sight(offset, line_h, crate::ui::content_size(window).height);
                self.watch_feed_advance(kind, *seen.end(), rows_total, cx);
            } else {
                self.watch_feed_search(kind, query, cx);
            }
        }
        let search = self.console.search.clone();
        let group = self.console.tab_navs.get(tab).map_or(0, |n| n.grid.filters.group);
        let group = group.checked_sub(1).and_then(|i| self.smart_groups.groups.get(i)).map(|g| g.name.clone());
        let cats = std::mem::take(&mut self.categories);
        let watch = self.space == crate::collection::Space::Watch;
        let fixed_kind = spec.source.strip_prefix("type:");
        let nav = &mut self.tab_nav(tab).grid;
        let chips = nav.chips(&lib, &cats, &search, group.as_deref(), watch, fixed_kind);
        self.categories = cats;
        let nav = &mut self.tab_nav(tab).grid;
        nav.cols = cols;
        if nav.restart {
            nav.restart = false;
            nav.anchor.clear();
            // The view is the person's again: the sort is applied in full, even
            // when it is the same sort picked again.
            nav.order.reset();
            nav.order_for = None;
            nav.scroll.reset();
        }
        nav.follow_anchor(&keys);
        let grid_focus = nav.toolbar.is_none();
        let (_, th) = self.console_tile_size();
        let nav = &mut self.tab_nav(tab).grid;
        if nav.reveal && !keys.is_empty() {
            nav.reveal = false;
            // The focused row in sight with a part of the next one.
            nav.scroll.go(Goal::Reveal { ix: nav.index / cols, margin: th * 0.35 });
        }
        // What the next frame follows if a page lands between them.
        nav.anchor_at(&keys, nav.index);
        let (index, toolbar) = (nav.index, nav.toolbar);
        let focused = keys.get(index).cloned();
        self.console_focus_game(focused.clone(), cx);

        let bar =
            div().flex().items_center().gap(u(12.)).px(u(SIDE)).pb(u(16.)).children(chips.iter().enumerate().map(|(i, (label, value))| {
                let on = toolbar == Some(i);
                // A click changes the chip (A).
                let click = self.console_click(move |this, window, cx| {
                    this.tab_nav(tab).grid.toolbar = Some(i);
                    this.console_pad(Pad::A, window, cx);
                });
                kit::row_base(on)
                    .on_mouse_down(MouseButton::Left, click)
                    .min_h(u(46.))
                    .px(u(18.))
                    .when(!on, |d| d.bg(kit::ink(0.07)))
                    .child(
                        div()
                            .text_size(u(14.))
                            .text_color(if on { theme::console_on_focus() } else { theme::text_muted() })
                            .child(label.clone()),
                    )
                    .child(div().text_size(u(16.)).font_weight(theme::W_BOLD).max_w(u(260.)).truncate().child(value.clone()))
            }));
        let game = focused.as_ref().and_then(|k| lib.get(k)).cloned();
        // The focused game's name and facts over the grid, where it is in
        // the list at the right end.
        let title_line = game.as_ref().filter(|_| !panel).map(|g| {
            let facts = look::theme().hero.facts.then(|| self.console_fact_line(g, self.console_facts(g), 15.).flex_none());
            let about = div()
                .relative()
                .flex()
                .items_center()
                .gap(u(18.))
                .min_w_0()
                .child(kit::title(g.title.clone(), 28.).min_w_0().truncate())
                .children(facts);
            div()
                .flex()
                .items_center()
                .gap(u(14.))
                .h(u(44.))
                .px(u(SIDE))
                .pb(u(6.))
                .child(div().flex_1().min_w_0().overflow_hidden().child(motion::enter_from(
                    SharedString::from(format!("lib-title-{}", g.key)),
                    about,
                    240,
                    10.,
                    0.,
                    0.3,
                )))
                .child(div().flex_none().text_size(u(15.)).text_color(theme::text_muted()).child(tr!(
                    "{index} of {total}",
                    index = index + 1,
                    total = keys.len()
                )))
        });
        let body = if keys.is_empty() {
            match crate::collection::watch_catalog::feed_kind(&spec.source) {
                Some(kind) => self.watch_catalog_empty(kind),
                None => {
                    kit::empty(Icon::FaSearch, tr!("No games match"), tr!("Change the filters above or the search (Y).")).into_any_element()
                }
            }
        } else {
            let scroller = self.grid_scroller(tab, &keys, cols, grid_focus, window);
            let current = game.as_ref().map_or('#', |g| letter_of(&g.sort_key));
            // A page landing appends to the grid; nothing is announced over it
            // (the notice this used to draw only pulled the eye off the covers).
            div()
                .relative()
                .flex()
                .flex_1()
                .min_h_0()
                .child(div().flex().flex_1().min_h_0().child(scroller.flex_1().min_w_0()).when(rail, |d| d.child(letter_rail(current))))
                .into_any_element()
        };
        let list = div().flex().flex_col().flex_1().min_w_0().child(div().flex_none().children(title_line)).child(body);
        let side = game.filter(|_| panel && !keys.is_empty()).map(|g| {
            let w = panel_width(super::body_width(window));
            self.grid_panel(&g, w, window)
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(bar)
            .child(div().flex().flex_1().min_h_0().child(list).children(side.map(|p| div().flex_none().mr(u(SIDE)).pb(u(14.)).child(p))))
            .into_any_element()
    }

    /// The scrolling rows of covers; only those on screen (and around the
    /// focus) hold tiles, the others are empty boxes of the same height.
    fn grid_scroller(&mut self, tab: usize, keys: &[SharedString], cols: usize, grid_focus: bool, window: &Window) -> Stateful<Div> {
        let (tw, th) = self.console_tile_size();
        let line_h = th + GAP + label_room();
        let nav = &self.tab_nav(tab).grid;
        let index = nav.index;
        let glide = nav.scroll.clone();
        let scroll = glide.handle().clone();
        let mut grid =
            div().id(("console-grid", tab)).flex().flex_col().overflow_y_scroll().track_scroll(&scroll).px(u(SIDE - PAD)).pb(u(24.));
        let seen = super::in_sight(scroll.offset().y, line_h, crate::ui::content_size(window).height);
        for (r, chunk) in keys.chunks(cols).enumerate() {
            let near = seen.start().saturating_sub(1) <= r && r <= *seen.end();
            let visible = seen.contains(&r) || r.abs_diff(index / cols) <= 1;
            let mut line = div().flex_none().flex().gap(u(GAP)).h(u(line_h)).px(u(PAD)).pt(u(PAD));
            if near || r.abs_diff(index / cols) <= 1 {
                for (c, key) in chunk.iter().enumerate() {
                    let j = r * cols + c;
                    let target = key.clone();
                    let click = self.cover_click(move |this| {
                        let nav = &mut this.tab_nav(tab).grid;
                        let moved = nav.toolbar.is_some() || nav.index != j;
                        (nav.toolbar, nav.index, nav.reveal) = (None, j, true);
                        nav.anchor.hold(&target);
                        moved
                    });
                    let on = grid_focus && j == index;
                    let tile = self.console_tile(key, tw, th, on, visible, window).on_mouse_down(MouseButton::Left, click);
                    // The mouse over a cover moves the focus there (the grid stays still).
                    let tile = if on {
                        tile
                    } else {
                        // No reveal: the grid does not scroll under the pointer.
                        let hover = key.clone();
                        tile.on_mouse_move(self.cover_hover(move |this| {
                            let nav = &mut this.tab_nav(tab).grid;
                            let moved = nav.toolbar.is_some() || nav.index != j;
                            (nav.toolbar, nav.index) = (None, j);
                            nav.anchor.hold(&hover);
                            moved
                        }))
                    };
                    line = line.child(tile);
                }
            }
            grid = grid.child(line);
        }
        grid.child(glide.driver())
    }

    /// The focused game on the right of the grid: its picture (background or
    /// wide cover), name, facts, when it was last played (watched, in Watch),
    /// the time to beat (the time to finish, for a film or a series), genres,
    /// overview.
    fn grid_panel(&mut self, g: &CollectionGame, w: f32, window: &Window) -> AnyElement {
        let theme = look::theme();
        let watch = self.space == crate::collection::Space::Watch;
        let dash = || "\u{2014}".to_string();
        let key = SharedString::from(g.key.clone());
        let h = (w * 9. / 16.).round();
        let art = match theme.layouts.grid_panel_art {
            GridPanelArt::Background => self.console_wide_art(&key, w, h, 200, window),
            GridPanelArt::Wide => self.console_shaped_art(&key, TileShape::Landscape, w, h, 200, window).0,
        };
        let size = HeroSize { title: 26., logo: (w, 64.), max_w: w, overview: 0 };
        let name = self.console_name(g, size, window);
        let last = match self.console_last_played(g).as_deref().and_then(played_ago) {
            Some(ago) => ago,
            None if watch => tr!("Not watched yet").to_string(),
            None => tr!("Never").to_string(),
        };
        // HowLongToBeat knows games: on a film the cached answer would be a
        // game's, so Watch shows the length the merged metadata gives, or the
        // catalogue's until that answer arrives. A series' length is one
        // episode's; the whole show is the binge row under it.
        let length = if watch {
            let finish = self.watch_card_runtime(g).unwrap_or_else(dash);
            fact(watch_sources::length_label(g), finish)
        } else {
            let beat = self.wiki.hltb(&g.title, &g.game.title).map(|h| h.main_story).filter(|h| *h > 0.).map_or_else(dash, hours_text);
            fact(tr!("Time to beat"), beat)
        };
        let binge = watch.then(|| self.watch_card_binge(g)).flatten().map(|time| fact(tr!("Time to binge"), time));
        let genres = if watch {
            let list = self.watch_card_genres(g);
            if list.is_empty() {
                dash()
            } else {
                list.join(", ")
            }
        } else if g.details.genres.is_empty() {
            dash()
        } else {
            g.details.genres.join(", ")
        };
        let overview = theme.hero.overview.then(|| self.console_overview(&g.key)).flatten();
        let panel = div()
            .relative()
            .w(u(w))
            .flex()
            .flex_col()
            .gap(u(12.))
            .child(
                div()
                    .flex_none()
                    .w(u(w))
                    .h(u((w * 9. / 16.).round()))
                    .rounded(u(14.))
                    .overflow_hidden()
                    .bg(kit::ink(0.07))
                    .shadow(kit::shadow(0.45, 14., 30.))
                    .children(art.map(|s| img(s).size_full().object_fit(ObjectFit::Cover))),
            )
            .child(name)
            .when(theme.hero.facts, |d| d.child(self.console_fact_line(g, self.console_facts(g), 14.).flex_wrap().gap(u(10.))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(5.))
                    .text_size(u(13.5))
                    .child(fact(if watch { tr!("Last watched") } else { tr!("Last played") }, last))
                    .child(length)
                    .children(binge)
                    .child(fact(tr!("Genre"), genres)),
            )
            .children(overview.map(|o| {
                motion::fade_in(
                    SharedString::from(format!("grid-about-{}", g.key)),
                    kit::body_text(clip(&o, 260)).text_size(u(13.5)).line_height(u(20.)).line_clamp(4),
                    260,
                )
            }));
        motion::enter_from(SharedString::from(format!("grid-panel-{}", g.key)), panel, 280, 0., 10., 0.3)
    }

    pub(super) fn grid_pad(&mut self, tab: usize, spec: &TabSpec, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(lib) = self.lib.clone() else { return false };
        let nav = &self.tab_nav(tab).grid;
        let chips = Chip::all(&nav.filters);
        let chip = nav.toolbar.map(|i| chips[i.min(chips.len() - 1)]);
        // A on Sort, Status or Category lists their values; on the Store,
        // System and Genre picked, the Filters panel.
        let pick = match chip {
            Some(Chip::Sort) => Some(Pick::Sort),
            Some(Chip::Status) => Some(Pick::Status),
            Some(Chip::Category) => Some(Pick::Category),
            _ => None,
        };
        if pad == Pad::A && chip == Some(Chip::More) {
            self.open_console_filters(window, cx);
            return true;
        }
        if let Some(pick) = pick.filter(|_| pad == Pad::A) {
            let restart = |this: &mut Self, tab: usize| {
                let nav = &mut this.tab_nav(tab).grid;
                nav.index = 0;
                nav.restart = true;
            };
            self.open_pick(pick, tab, &spec.source, restart, window, cx);
            return true;
        }
        let keys = self.grid_keys(tab, spec);
        let wrap = look::theme().nav.wrap;
        let by_letter = self.grid_letters(tab);
        let watch = self.space == crate::collection::Space::Watch;
        // The Watch chips (media type, sort, genre, provider) act on the Watch
        // filters; the genre and provider lists are the tab's own, the same the
        // filter applies.
        let watch_values = watch.then(|| {
            let games = self.console_games(&spec.source);
            (watch_sources::genres(&games), watch_sources::providers(&games))
        });
        let nav = &mut self.tab_nav(tab).grid;
        let cols = nav.cols.max(1);
        let before = (nav.filters.show, nav.filters.favourites);
        if let Some(chip) = nav.toolbar {
            if let Some((genres, providers)) = watch_values.as_ref() {
                match pad {
                    Pad::Left => nav.toolbar = Some(chip.saturating_sub(1)),
                    Pad::Right => nav.toolbar = Some((chip + 1).min(WATCH_CHIPS - 1)),
                    Pad::Down if !keys.is_empty() => nav.toolbar = None,
                    Pad::A => {
                        let f = &mut nav.filters;
                        match chip {
                            // A fixed-kind tab (Movies / Series) has no type to choose.
                            0 if !spec.source.starts_with("type:") => f.kind = (f.kind + 1) % 3,
                            1 => f.sort = (f.sort + 1) % WATCH_SORT.len(),
                            2 => cycle_watch_value(&mut f.genre, genres),
                            3 => cycle_watch_value(&mut f.provider, providers),
                            _ => {
                                self.console_search(window, cx);
                                return true;
                            }
                        }
                    }
                    Pad::X => {
                        let f = &mut nav.filters;
                        match chip {
                            0 => f.kind = 0,
                            1 => f.sort = 0,
                            2 => f.genre = None,
                            3 => f.provider = None,
                            _ => self.console.search.clear(),
                        }
                    }
                    _ => return false,
                }
                if !matches!(pad, Pad::Left | Pad::Right | Pad::Down) {
                    let nav = &mut self.tab_nav(tab).grid;
                    nav.index = 0;
                    nav.restart = true;
                    self.keep_grid_filters(tab, before);
                }
                return true;
            }
        }
        if let (Some(at), Some(chip)) = (nav.toolbar, chip) {
            match pad {
                Pad::Left => nav.toolbar = Some(at.min(chips.len() - 1).saturating_sub(1)),
                Pad::Right => nav.toolbar = Some((at + 1).min(chips.len() - 1)),
                Pad::Down if !keys.is_empty() => nav.toolbar = None,
                Pad::A => {
                    let f = &mut nav.filters;
                    match chip {
                        Chip::Show => {
                            let at = SHOW_STEPS.iter().position(|s| *s == (f.show, f.favourites)).map_or(0, |i| i + 1);
                            (f.show, f.favourites) = SHOW_STEPS[at % SHOW_STEPS.len()];
                        }
                        _ => {
                            self.console_search(window, cx);
                            return true;
                        }
                    }
                }
                Pad::X => {
                    let f = &mut nav.filters;
                    match chip {
                        Chip::Show => (f.show, f.favourites) = (0, false),
                        Chip::Sort => f.sort = 0,
                        Chip::Status => f.status = 0,
                        Chip::Category => (f.category, f.group) = (0, 0),
                        Chip::More => (f.store, f.system, f.genre) = (None, None, None),
                        Chip::Search => self.console.search.clear(),
                    }
                }
                Pad::Y => {
                    self.open_console_filters(window, cx);
                    return true;
                }
                _ => return false,
            }
            if !matches!(pad, Pad::Left | Pad::Right | Pad::Down) {
                let nav = &mut self.tab_nav(tab).grid;
                nav.index = 0;
                nav.restart = true;
                self.keep_grid_filters(tab, before);
            }
            return true;
        }
        let n = keys.len();
        let i = nav.index.min(n.saturating_sub(1));
        match pad {
            Pad::Left | Pad::Right => nav.index = super::step(i, n, pad.dir(), wrap),
            Pad::Up if i < cols => nav.toolbar = Some(0),
            Pad::Up => nav.index = i - cols,
            Pad::Down => nav.index = (i + cols).min(n.saturating_sub(1)),
            Pad::RT | Pad::LT if by_letter => {
                let letters: Vec<char> = keys.iter().map(|k| lib.get(k).map_or('#', |g| letter_of(&g.sort_key))).collect();
                nav.index = jump_letter(&letters, i, pad == Pad::RT);
            }
            Pad::ScrollDown | Pad::RT => nav.index = (i + cols * 3).min(n.saturating_sub(1)),
            Pad::ScrollUp | Pad::LT => nav.index = i.saturating_sub(cols * 3),
            Pad::A | Pad::X => {
                if let Some(k) = keys.get(i) {
                    self.console_activate(k.clone(), pad, window, cx);
                }
                return true;
            }
            Pad::Y => {
                self.open_console_filters(window, cx);
                return true;
            }
            _ => return false,
        }
        nav.anchor_at(&keys, nav.index);
        nav.reveal = true;
        true
    }

    pub(super) fn grid_hints(&self, tab: usize, _spec: &TabSpec) -> Vec<Hint> {
        if let Some((nav, at)) = self.console.tab_navs.get(tab).and_then(|n| Some((&n.grid, n.grid.toolbar?))) {
            let chips = Chip::all(&nav.filters);
            // Sort, Status and Category list their values.
            let a = match chips[at.min(chips.len() - 1)] {
                Chip::Sort | Chip::Status | Chip::Category => tr!("Choose"),
                _ => tr!("Change"),
            };
            let mut h = vec![
                crate::console::hint(Btn::A, a),
                crate::console::hint(Btn::X, tr!("Reset")),
                crate::console::hint(Btn::Y, tr!("Search")),
            ];
            h.extend(self.console_tab_hints());
            return h;
        }
        let mut h = self.console_cover_hints();
        if self.grid_letters(tab) {
            h.insert(h.len() - self.console_tab_hints().len(), crate::console::hint(Btn::LT, tr!("Letter")));
        }
        h
    }
}

/// The letters down the right edge, the current one lit.
fn letter_rail(current: char) -> Div {
    div().flex_none().w(u(RAIL)).h_full().flex().flex_col().py(u(6.)).children(rail_letters().map(|l| {
        let on = l == current;
        div().flex_1().min_h_0().flex().items_center().justify_center().child(
            div()
                .w(u(20.))
                .h(u(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .text_size(u(11.))
                .font_weight(theme::W_BOLD)
                .when(on, |d| d.bg(theme::console_focus()).text_color(theme::console_on_focus()))
                .when(!on, |d| d.text_color(theme::text_dim()))
                .child(l.to_string()),
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` above brings gpui's own `test` macro.
    use core::prelude::v1::test;

    /// Show, Sort and Favourites outlast console mode; Status, Category,
    /// Store, System and Genre start from "any"; a value out of range reads
    /// as the first.
    #[test]
    fn kept_filters_round_trip() {
        let f = Filters { show: 1, sort: 3, favourites: true, status: 3, category: 2, genre: Some("RPG".into()), ..Filters::default() };
        // The carousel's part stays as it was.
        let mut k = KeptFilters { carousel: 2, ..KeptFilters::default() };
        f.keep_in(&mut k);
        assert_eq!(k, KeptFilters { show: 1, sort: 3, favourites: true, carousel: 2 });
        assert_eq!(Filters::from_kept(k), Filters { status: 0, category: 0, genre: None, ..f.clone() });
        assert_eq!(Filters::from_kept(KeptFilters::default()), Filters::default());
        let odd = Filters::from_kept(KeptFilters { show: 9, sort: 7, ..KeptFilters::default() });
        assert_eq!((odd.show, odd.sort), (0, 0));
    }

    #[test]
    fn letters_ignore_accents_and_group_symbols() {
        assert_eq!(letter_of("Álvaro"), 'A');
        assert_eq!(letter_of("  zelda"), 'Z');
        assert_eq!(letter_of("1942"), '#');
        assert_eq!(letter_of("!Hola"), '#');
        assert_eq!(letter_of(""), '#');
    }

    #[test]
    fn letter_jumps_land_on_the_first_game_of_a_letter() {
        let l = ['#', 'A', 'A', 'B', 'B', 'B', 'C'];
        assert_eq!(jump_letter(&l, 1, true), 3);
        assert_eq!(jump_letter(&l, 4, true), 6);
        assert_eq!(jump_letter(&l, 6, true), 6);
        assert_eq!(jump_letter(&l, 5, false), 3);
        assert_eq!(jump_letter(&l, 3, false), 1);
        assert_eq!(jump_letter(&l, 2, false), 1);
        assert_eq!(jump_letter(&l, 1, false), 0);
        assert_eq!(jump_letter(&l, 0, false), 0);
        assert_eq!(jump_letter(&[], 0, true), 0);
    }

    /// A page landing rebuilds the list. The focus follows the **title** it was
    /// on, so an item that arrives above the viewport cannot move the person's
    /// place; a title that left only clamps the index.
    #[test]
    fn a_rebuilt_list_keeps_the_focused_title() {
        let keys = |ids: &[&str]| ids.iter().map(|id| SharedString::from(*id)).collect::<Vec<_>>();
        let mut nav = Nav::default();

        nav.anchor_at(&keys(&["tt1", "tt2", "tt3"]), 1);
        nav.index = 1;
        // Two titles landed above the one the person is on.
        nav.follow_anchor(&keys(&["tt9", "tt8", "tt1", "tt2", "tt3"]));
        assert_eq!(nav.index, 3, "the focus is still on tt2");

        // The focused title left the list: only the index is clamped.
        nav.index = 4;
        nav.follow_anchor(&keys(&["tt9", "tt8"]));
        assert_eq!(nav.index, 1);

        // A filter change clears the anchor, so the next list starts at its top.
        nav.anchor.clear();
        nav.index = 0;
        nav.follow_anchor(&keys(&["tt9", "tt8"]));
        assert_eq!(nav.index, 0);
    }

    /// A Watch filter is the **name**, not a slot in a list: a page that adds a
    /// genre sorted before the chosen one must not change the filter.
    #[test]
    fn a_watch_filter_cycles_by_value() {
        let values = ["Action", "Drama", "Horror"].map(str::to_owned);
        let mut chosen = None;
        cycle_watch_value(&mut chosen, &values);
        assert_eq!(chosen.as_deref(), Some("Action"));

        // The page lands a genre sorted before the chosen one.
        let grown = ["Aardvark", "Action", "Drama", "Horror"].map(str::to_owned);
        assert_eq!(chosen.as_deref(), Some("Action"), "the choice is a name, not an index");
        cycle_watch_value(&mut chosen, &grown);
        assert_eq!(chosen.as_deref(), Some("Drama"));
        cycle_watch_value(&mut chosen, &grown);
        assert_eq!(chosen.as_deref(), Some("Horror"));
        cycle_watch_value(&mut chosen, &grown);
        assert_eq!(chosen, None, "after the last value the chip returns to any");
    }

    /// The Category choice goes through "any", the manual categories and
    /// "Uncategorized" (4 here), then the smart ones; only one kind is set.
    #[test]
    fn the_category_choice_runs_through_manual_then_smart() {
        let mut f = Filters { category: 2, ..Default::default() };
        assert_eq!(f.category_pick(4), 2);
        f.set_category_pick(4, 4);
        assert_eq!((f.category, f.group), (0, 1), "the first smart category");
        assert_eq!(f.category_pick(4), 4);
        f.set_category_pick(5, 4);
        assert_eq!((f.category, f.group), (0, 2));
        f.set_category_pick(3, 4);
        assert_eq!((f.category, f.group), (3, 0), "back to a manual one");
    }
}
