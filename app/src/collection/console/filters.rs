//! Y on any tab: the Filters panel along the right edge, the search field
//! on top (focused when it opens), then what the Library grid shows: Show
//! (with Favourites only and Sort), then "Filter by" Status, Category
//! (manual categories, then smart ones), Store, System and Genre, each listed
//! when it has a choice to make. ◀ ▶ step a value; A on one with a list
//! opens all its values (`super::choices`). Every change shows at once
//! behind it, in the tab's own list when it filters one (a Grid, a Wheel:
//! [`filters_own_list`]), else the theme's first Grid tab, else (a
//! theme without one, like Minimal) a grid of the results over the tab that
//! B closes (`ConsoleUi::results`). A types the search on the on-screen
//! keyboard, a physical keyboard types into the field directly; X resets
//! everything; B or Y closes. Show, Sort and Favourites are kept for the
//! next time console mode starts (`console.json`'s `keptFilters`). In a
//! theme without a Grid, the results grid is not open then, so its Show
//! also moves the Carousel's pill, and the pill moves it back.
//!
//! In Watch the same panel carries the fork's rows (`watch_panel`, F-008): a
//! catalogue tab lists the provider's catalogs, orders and filters, every
//! other tab the media type, the sort, the genre and the provider.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec};
use heronite_data::CollectionGame;
use heronite_i18n::{n_, tr};

use super::super::CollectionView;
use super::choices::Pick;
use super::layouts::{self, Filters, SHOW, WATCH_SORT};
use crate::collection::Space;
use crate::console::kit::{self, u};
use crate::console::osk::{Osk, OskEvent};
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, look, motion, Btn, Hint, Pad};
use crate::fork::watch::sources as watch_sources;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The labels of the Grid's `SHOW`, short enough for a third of the panel.
const SHOW_LABELS: [&str; 3] = [n_!("All"), n_!("Installed"), n_!("Not installed")];

/// The catalogue filters a Watch tab keeps, in this order: what a console person
/// browses by. The rest a source declares (length, language, adult, a show's
/// status, a network, a country) stay on its own screens; a console panel is a
/// panel, not a form. Season and format are how anime is browsed (AniList
/// declares them); a source without them shows none.
const KEY_FILTERS: [&str; 5] = ["genre", "year", "season", "format", "rating"];

/// The indices of [`KEY_FILTERS`] in a catalogue's own filter list, in that
/// order; a source that declares none of them shows none.
fn key_filter_indices(filters: &[heronite_watch::catalog::CatalogFilter]) -> Vec<usize> {
    KEY_FILTERS.iter().filter_map(|id| filters.iter().position(|filter| filter.id == *id)).collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Search,
    /// The provider's catalogs (a catalog tab).
    Catalog,
    /// One of the filters the source declares (a catalog tab), by index.
    Filter(usize),
    Show,
    /// A Watch tab's sort (`WATCH_SORT`); a game tab's is `Pick(Pick::Sort)`.
    Sort,
    Favourites,
    /// A game filter with a list of values (`super::choices`).
    Pick(Pick),
    /// Watch: 0 all, 1 films, 2 series.
    Kind,
    Genre,
    Provider,
}

/// The Filters panel body: its rows in draw order, where each focusable item
/// sits among them (for the scroll), and the count shown in the header.
pub(super) struct FilterBody {
    pub children: Vec<AnyElement>,
    pub places: Vec<(Item, usize)>,
    pub count: SharedString,
}

/// The panel's focus (index in [`CollectionView::filter_items`]) and its
/// scroll, for a tall interface where the rows do not all fit.
#[derive(Default)]
pub(super) struct FiltersNav {
    focus: usize,
    scroll: ScrollHandle,
    /// The focus moved: bring it into view on the next render.
    reveal: bool,
}

/// Layouts whose tab's list the Filters panel filters in place (with the
/// Grid's filtering, `grid_keys`, on that tab's filters). The others show a
/// fixed choice of games (Spotlight's recent row, Cinema's row and shelves,
/// the Carousel's own pills, the Dashboard, Xbox's groups): the panel drives
/// the Library grid for them.
pub(super) fn filters_own_list(layout: Layout) -> bool {
    matches!(layout, Layout::Grid | Layout::Wheel)
}

impl CollectionView {
    /// What the filters drive: the tab's own list when it is one they can
    /// filter (a Grid, a Wheel), else the theme's first Grid tab, else one
    /// past the theme's tabs (the results grid over the tab).
    pub(super) fn filters_target(&self) -> (usize, TabSpec) {
        let (tab, spec) = self.console_tab_spec();
        if filters_own_list(spec.layout) {
            return (tab, spec);
        }
        let theme = look::theme();
        // Fork-Seam: F-008 — the Watch filters are about the whole library: a
        // result grid over `all`, even when the tab underneath is a rail or a
        // type.
        if self.space == Space::Watch {
            return (theme.tabs.len(), TabSpec::new("", Layout::Grid, "all"));
        }
        match theme.tabs.iter().position(|t| t.layout == Layout::Grid) {
            Some(i) => (i, theme.tabs[i].clone()),
            // The tab's games, in a grid.
            None => (theme.tabs.len(), TabSpec { layout: Layout::Grid, ..spec }),
        }
    }

    /// Opens the panel with the search field focused.
    pub(super) fn open_console_filters(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.console.filters = Some(FiltersNav::default());
        cx.notify();
    }

    /// The filters changed: the target grid from its first game, in sight.
    pub(super) fn console_show_filtered(&mut self) {
        let (target, _) = self.filters_target();
        let nav = &mut self.tab_nav(target).grid;
        nav.index = 0;
        nav.toolbar = None;
        nav.restart = true;
        self.tab_nav(target).wheel.restart_list();
        if target >= look::theme().tabs.len() {
            self.console.results = true;
        } else if target != self.console.tab {
            self.console.tab = target;
            self.console.tab_dir = 1.;
        }
    }

    /// The target's filters as they are (a grid not shown yet starts from
    /// the kept ones).
    fn target_filters(&self, target: usize) -> Filters {
        self.console.tab_navs.get(target).map_or_else(|| Filters::from_kept(self.console.kept_filters), |n| n.grid.filters.clone())
    }

    pub(super) fn filter_items(&self) -> Vec<Item> {
        // Fork-Seam: F-008 — a Watch tab lists its own fields.
        if self.space == Space::Watch {
            let (_, spec) = self.filters_target();
            let games = self.console_games(&spec.source);
            let mut v = vec![Item::Search];
            if let Some(kind) = crate::collection::watch_catalog::feed_kind(&spec.source) {
                // A catalog tab is browsed by what the provider declares: its
                // catalogs, the orders it can page by, and the key filters a
                // console browses by (genre, year, rating) — none of which a search
                // carries (TMDB's `/search` takes no discover filters), so the
                // panel keeps only the field while one is typed.
                if self.console.search.trim().is_empty() && !self.watch_catalogs_of(kind).is_empty() {
                    v.push(Item::Catalog);
                    if let Some((_, descriptor)) = self.watch_descriptor(kind) {
                        if descriptor.sorts.len() > 1 {
                            v.push(Item::Sort);
                        }
                        v.extend(key_filter_indices(&descriptor.filters).into_iter().map(Item::Filter));
                    }
                }
                return v;
            }
            if spec.source.strip_prefix("type:").is_none() {
                v.push(Item::Kind);
            }
            v.push(Item::Sort);
            if !watch_sources::genres(&games).is_empty() {
                v.push(Item::Genre);
            }
            if !watch_sources::providers(&games).is_empty() {
                v.push(Item::Provider);
            }
            return v;
        }
        let (target, spec) = self.filters_target();
        let f = self.target_filters(target);
        let mut v = vec![Item::Search, Item::Show, Item::Favourites, Item::Pick(Pick::Sort)];
        v.extend(Pick::FILTERS.into_iter().filter(|p| self.pick_shown(*p, &f, &spec.source)).map(Item::Pick));
        v
    }

    pub(super) fn focused_filter(&self) -> Option<Item> {
        let items = self.filter_items();
        self.console.filters.as_ref().map(|n| items[n.focus.min(items.len() - 1)])
    }

    /// `false` closes the panel.
    pub(super) fn filters_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let items = self.filter_items();
        let Some(nav) = self.console.filters.as_mut() else { return false };
        let i = nav.focus.min(items.len() - 1);
        match pad {
            Pad::B | Pad::Y | Pad::Start => return false,
            // The right stick and Page Up / Down step the focus too.
            Pad::Up | Pad::Down | Pad::ScrollUp | Pad::ScrollDown => {
                nav.focus = layouts::step(i, items.len(), pad.dir(), false);
                // A hover does not scroll the rows under the pointer.
                nav.reveal = !pointer::hovering();
                return true;
            }
            Pad::A if items[i] == Item::Search => {
                self.filters_keyboard(window, cx);
                return true;
            }
            _ => {}
        }
        let (target, spec) = self.filters_target();
        // Fork-Seam: F-008 — a catalogue tab changes the feed, not the local
        // filter indices: the provider decides which catalogs, orders and
        // filters exist.
        if self.space == Space::Watch {
            if let Some(kind) = crate::collection::watch_catalog::feed_kind(&spec.source) {
                // A opens the list of every value (the picker); ◀ ▶ step it.
                if pad == Pad::A && matches!(items[i], Item::Catalog | Item::Sort | Item::Filter(_)) {
                    self.open_watch_pick(items[i], window, cx);
                    return true;
                }
                let cycling = matches!(pad, Pad::Left | Pad::Right);
                let catalogs = self.watch_catalogs_of(kind);
                if cycling && !catalogs.is_empty() && matches!(items[i], Item::Catalog | Item::Sort | Item::Filter(_)) {
                    let source = self.watch_feed_source(kind);
                    let current = self.watch_feed_catalog(kind);
                    let sort = self.watch_feed_sort(kind);
                    let filters = self.watch_feed_filters(kind);
                    let descriptor = self.watch_descriptor(kind);
                    let step = |at: usize, total: usize| layouts::step(at, total, pad.dir(), false);
                    match items[i] {
                        Item::Catalog => {
                            let at = catalogs.iter().position(|(id, catalog)| *id == source && catalog.id == current).unwrap_or(0);
                            let (chosen_source, chosen) = catalogs[step(at, catalogs.len())].clone();
                            let mut kept: Vec<(String, String)> =
                                filters.into_iter().filter(|(id, _)| chosen.filters.iter().any(|filter| filter.id == *id)).collect();
                            // A catalog that cannot be asked without a filter
                            // (Cinemeta's `year`) takes its first value, or its
                            // chip would browse nothing.
                            for filter in &chosen.filters {
                                if filter.required && !kept.iter().any(|(id, _)| *id == filter.id) {
                                    if let Some(value) = filter.values.first() {
                                        kept.push((filter.id.clone(), value.clone()));
                                    }
                                }
                            }
                            let order = if chosen.sorts.contains(&sort) { sort } else { chosen.sorts.first().copied().unwrap_or_default() };
                            self.watch_feed_select(kind, chosen_source, chosen.id, order, kept, cx);
                            return true;
                        }
                        Item::Sort => {
                            if let Some(sorts) =
                                descriptor.as_ref().map(|(_, descriptor)| descriptor.sorts.clone()).filter(|sorts| sorts.len() > 1)
                            {
                                let at = sorts.iter().position(|order| *order == sort).unwrap_or(0);
                                self.watch_feed_select(kind, source, current, sorts[step(at, sorts.len())], filters, cx);
                                return true;
                            }
                        }
                        Item::Filter(index) => {
                            if let Some(filter) = descriptor.as_ref().and_then(|(_, descriptor)| descriptor.filters.get(index)).cloned() {
                                let chosen = filters.iter().find(|(id, _)| *id == filter.id).map(|(_, value)| value.as_str());
                                // A required filter has no empty state; an optional
                                // one has "All" before its values.
                                let (at, total) = crate::collection::watch_catalog::filter_steps(&filter, chosen);
                                let next = step(at, total);
                                let mut kept: Vec<(String, String)> = filters.into_iter().filter(|(id, _)| *id != filter.id).collect();
                                if let Some(value) = crate::collection::watch_catalog::filter_at(&filter, next) {
                                    kept.push((filter.id.clone(), value.to_owned()));
                                }
                                self.watch_feed_select(kind, source, current, sort, kept, cx);
                                return true;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if let (Pad::A, Item::Pick(p)) = (pad, items[i]) {
            self.open_pick(p, target, &spec.source, |this, _| this.console_show_filtered(), window, cx);
            return true;
        }
        let before = (self.tab_nav(target).grid.filters.clone(), self.console.search.clone());
        if pad == Pad::X {
            self.console.search.clear();
        }
        let mut f = before.0.clone();
        // ◀ ▶ stop at the ends; A goes round.
        let turn = |v: usize, n: usize| match pad {
            Pad::A => (v + 1) % n,
            _ => layouts::step(v, n, pad.dir(), false),
        };
        // The Watch genre and provider lists are the tab's own, the same the
        // grid applies (`fork/watch/filters.rs`).
        let watch_games = if self.space == Space::Watch { self.console_games(&spec.source) } else { Vec::new() };
        let genres = watch_sources::genres(&watch_games);
        let providers = watch_sources::providers(&watch_games);
        match (pad, items[i]) {
            (Pad::X, _) => f = Filters::default(),
            (Pad::Left | Pad::Right, Item::Show) => f.show = layouts::step(f.show, SHOW.len(), pad.dir(), false),
            (Pad::A, Item::Show) => f.show = (f.show + 1) % SHOW.len(),
            (Pad::Left | Pad::Right | Pad::A, Item::Favourites) => f.favourites = !f.favourites,
            (Pad::Left | Pad::Right, Item::Pick(p)) => self.step_pick(p, &mut f, &spec.source, pad.dir()),
            // Fork-Seam: F-008 — the Watch rows. A opens the list of every value;
            // ◀ ▶ step it.
            (Pad::A, Item::Sort | Item::Genre | Item::Provider) => {
                self.open_watch_pick(items[i], window, cx);
                return true;
            }
            (Pad::Left | Pad::Right, Item::Sort) => f.sort = layouts::step(f.sort, WATCH_SORT.len(), pad.dir(), false),
            (Pad::Left | Pad::Right | Pad::A, Item::Kind) => f.kind = turn(f.kind, 3),
            (Pad::Left | Pad::Right, Item::Genre) => {
                let at = f.genre.as_ref().and_then(|chosen| genres.iter().position(|genre| genre == chosen)).map_or(0, |i| i + 1);
                f.genre = turn(at, genres.len() + 1).checked_sub(1).and_then(|i| genres.get(i).cloned());
            }
            (Pad::Left | Pad::Right, Item::Provider) => {
                let at =
                    f.provider.as_ref().and_then(|chosen| providers.iter().position(|provider| provider == chosen)).map_or(0, |i| i + 1);
                f.provider = turn(at, providers.len() + 1).checked_sub(1).and_then(|i| providers.get(i).cloned());
            }
            _ => return true,
        }
        if (&f, &self.console.search) != (&before.0, &before.1) {
            self.tab_nav(target).grid.filters = f;
            self.keep_grid_filters(target, (before.0.show, before.0.favourites));
            self.console_show_filtered();
        }
        true
    }

    /// The on-screen keyboard over the panel for the search.
    fn filters_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = if self.space == Space::Watch { tr!("Search titles") } else { tr!("Search games") };
        let osk = cx.new(|_| Osk::new(placeholder, &self.console.search));
        let sub = cx.subscribe_in(&osk, window, |this, _, ev: &OskEvent, _, cx| {
            if let OskEvent::Done(text) = ev {
                let text = text.trim().to_string();
                if text != this.console.search {
                    this.console.search = text;
                    this.console_show_filtered();
                }
            }
            this.close_console_overlay(cx);
        });
        self.open_console_overlay(&osk, sub, cx);
    }

    /// A physical key while the search field has the focus types into it
    /// (Backspace on an empty field, Esc, Enter and the arrows stay presses).
    pub(super) fn filters_type(&mut self, ks: &Keystroke, cx: &mut Context<Self>) -> bool {
        let m = &ks.modifiers;
        if self.console.overlay.is_some() || self.focused_filter() != Some(Item::Search) || m.control || m.alt || m.platform {
            return false;
        }
        match ks.key.as_str() {
            "backspace" if !self.console.search.is_empty() => {
                self.console.search.pop();
            }
            "space" => self.console.search.push(' '),
            "backspace" | "enter" | "escape" | "tab" => return false,
            _ => match ks.key_char.as_deref() {
                Some(s) if !s.is_empty() && s.chars().all(|c| !c.is_control()) => self.console.search.push_str(s),
                _ => return false,
            },
        }
        self.console_show_filtered();
        cx.notify();
        true
    }

    pub(super) fn filters_hints(&self) -> Vec<Hint> {
        let mut h = match self.focused_filter() {
            Some(Item::Search) => vec![hint(Btn::A, tr!("Type"))],
            Some(Item::Favourites) => vec![hint(Btn::A, tr!("Change"))],
            Some(Item::Pick(_)) => vec![hint(Btn::A, tr!("Choose")), hint(Btn::LeftRight, tr!("Change"))],
            // Fork-Seam: F-008 — the Watch rows with a list open the picker on A.
            Some(Item::Catalog | Item::Sort | Item::Filter(_) | Item::Genre | Item::Provider) if self.space == Space::Watch => {
                vec![hint(Btn::A, tr!("Choose")), hint(Btn::LeftRight, tr!("Change"))]
            }
            _ => vec![hint(Btn::LeftRight, tr!("Change"))],
        };
        h.push(hint(Btn::X, tr!("Reset all")));
        h.push(hint(Btn::B, tr!("Done")));
        h
    }

    pub(super) fn render_console_filters(&mut self) -> Option<AnyElement> {
        let focus = self.focused_filter()?;
        let lib = self.lib.clone()?;
        let (target, spec) = self.filters_target();
        let items = self.filter_items();
        let search = self.console.search.clone();
        let tint = |on: bool| -> Hsla {
            if on {
                theme::console_on_focus().into()
            } else {
                theme::text_muted().into()
            }
        };
        let at = items.iter().position(|i| *i == focus).unwrap_or(0);
        let placeholder = if self.space == Space::Watch { tr!("Search titles") } else { tr!("Search games") };
        let field = kit::row_base(focus == Item::Search)
            .on_hover_pads(clicks(&items, at, Item::Search, &[]))
            .on_pads(clicks(&items, at, Item::Search, &[Pad::A]))
            .when(focus != Item::Search, |d| d.bg(kit::ink(0.07)))
            .child(div().relative().child(icon(Icon::FaSearch, u(18.), tint(focus == Item::Search))))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(u(17.))
                    .when(search.is_empty(), |d| d.opacity(0.6))
                    .child(if search.is_empty() { SharedString::from(placeholder) } else { format!("{search}\u{2502}").into() }),
            );
        // Fork-Seam: F-008 — Watch tabs supply their own rows to the shared panel.
        let FilterBody { children, places, count } = if self.space == Space::Watch {
            self.watch_filters_body(focus, &items, target, &spec, field.into_any_element())
        } else {
            let to = |item: Item, then: &[Pad]| -> Vec<Pad> { clicks(&items, at, item, then) };
            // What each "Show" choice lists: a game with copies once, by a copy it keeps.
            let games = self.console_copies(&spec.source);
            let count = |f: &dyn Fn(&CollectionGame) -> bool| {
                self.collapse_copies(&lib, games.iter().map(|g| g.as_ref()).filter(|g| f(g)).collect::<Vec<&CollectionGame>>()).len()
            };
            let counts = [count(&|_| true), count(&|g| g.installed), count(&|g| !g.installed)];
            let shown = self.grid_keys(target, &spec).len();
            let f = self.tab_nav(target).grid.filters.clone();
            let show: Vec<(SharedString, Option<usize>)> =
                SHOW_LABELS.iter().zip(counts).map(|(l, n)| (SharedString::from(heronite_i18n::tr(l)), Some(n))).collect();
            let row = |item: Item, label: &str, ic: Icon, value: AnyElement| {
                let on = focus == item;
                kit::row_base(on)
                    .on_hover_pads(to(item, &[]))
                    .on_pads(to(item, &[Pad::A]))
                    .child(div().relative().child(icon(ic, u(20.), tint(on))))
                    .child(div().relative().flex_1().min_w_0().truncate().text_size(u(17.)).child(label.to_string()))
                    .child(div().relative().child(value))
                    .into_any_element()
            };
            // A filter with a list: `‹ value ›`, faded while it lets every game through.
            let pick_row = |p: Pick| {
                let item = Item::Pick(p);
                let on = focus == item;
                let values = self.pick_values(p, &spec.source);
                let i = self.pick_index(p, &f, &values);
                let value = kit::choice_clickable(
                    self.pick_text(p, &f, &values),
                    on,
                    // A name picked that the games no longer have: ◀ clears it.
                    i > 0 || p.active(&f),
                    i + 1 < values.len(),
                    120.,
                    to(item, &[Pad::Left]),
                    to(item, &[Pad::Right]),
                )
                .when(!on && p != Pick::Sort && !p.active(&f), |d| d.opacity(0.6));
                row(item, p.label(), p.icon(), value.into_any_element())
            };

            // The body's children, and where each item is among them (for the scroll).
            let mut children: Vec<AnyElement> = vec![field.into_any_element()];
            let mut places: Vec<(Item, usize)> = vec![(Item::Search, 0)];
            places.push((Item::Show, children.len()));
            children.push(kit::caption(tr!("Show")).into_any_element());
            children.push(
                segments(&show, f.show, focus == Item::Show, |k| to(Item::Show, &pointer::along(f.show, k, Pad::Left, Pad::Right)))
                    .on_hover_pads(to(Item::Show, &[]))
                    .into_any_element(),
            );
            places.push((Item::Favourites, children.len()));
            children.push(row(
                Item::Favourites,
                tr!("Favourites only"),
                Icon::Star,
                kit::toggle_pill(f.favourites, focus == Item::Favourites).into_any_element(),
            ));
            places.push((Item::Pick(Pick::Sort), children.len()));
            children.push(pick_row(Pick::Sort));
            let filters: Vec<Pick> = items.iter().filter_map(|i| if let Item::Pick(p) = i { Some(*p) } else { None }).skip(1).collect();
            if !filters.is_empty() {
                // The first filter brings its caption into view with it.
                places.push((Item::Pick(filters[0]), children.len()));
                children.push(kit::caption(tr!("Filter by")).into_any_element());
            }
            for p in filters.iter().copied() {
                if places.iter().all(|(i, _)| *i != Item::Pick(p)) {
                    places.push((Item::Pick(p), children.len()));
                }
                children.push(pick_row(p));
            }
            let count = tr!("{shown} of {total} games", shown, total = counts[0]).into();
            FilterBody { children, places, count }
        };
        let nav = self.console.filters.as_mut()?;
        if std::mem::take(&mut nav.reveal) {
            if let Some((_, child)) = places.iter().find(|(i, _)| *i == focus) {
                nav.scroll.scroll_to_item(*child);
            }
        }
        let body = div()
            .id("console-filters-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&nav.scroll)
            .flex()
            .flex_col()
            .gap(u(6.))
            // Room for the focus pill's edge and glow, which the scroll clips.
            .p(u(4.))
            .children(children);
        let head = div()
            .flex()
            .flex_none()
            .items_end()
            .justify_between()
            .gap(u(12.))
            .px(u(12.))
            .child(kit::title(tr!("Filters"), 30.))
            .child(div().pb(u(3.)).flex_none().text_size(u(15.)).text_color(theme::text_muted()).child(count));
        let panel = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(u(470.))
            .flex()
            .flex_col()
            .gap(u(10.))
            .px(u(14.))
            .pt(u(26.))
            .pb(u(64.))
            .bg(theme::console_sidebar())
            .border_l_1()
            .border_color(kit::ink(0.08))
            .shadow(kit::shadow(0.5, 0., 40.))
            .eats_clicks()
            .child(head)
            .child(body);
        // A click beside the panel closes it.
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_pads([Pad::B])
                .child(motion::enter("console-filters", panel, 280, 40., 0.))
                .into_any_element(),
        )
    }
}

/// The presses a click on one panel row makes: ↑ ↓ to it from the focused row,
/// then `then`.
pub(super) fn clicks(items: &[Item], at: usize, item: Item, then: &[Pad]) -> Vec<Pad> {
    let Some(j) = items.iter().position(|i| *i == item) else { return Vec::new() };
    let mut pads = pointer::along(at, j, Pad::Up, Pad::Down);
    pads.extend_from_slice(then);
    pads
}

/// One choice among a few side by side (Show), with an optional count each;
/// the chosen one is lit, with the focus pill while its row has the focus.
/// `click(i)`: the presses a click on option `i` makes.
pub(super) fn segments(options: &[(SharedString, Option<usize>)], current: usize, focused: bool, click: impl Fn(usize) -> Vec<Pad>) -> Div {
    div().flex().gap(u(4.)).p(u(4.)).rounded(u(16.)).bg(kit::ink(0.06)).children(options.iter().enumerate().map(|(i, (label, count))| {
        let on = i == current;
        let lit = on && focused;
        let color: Hsla = if lit {
            theme::console_on_focus().into()
        } else if on {
            kit::strong()
        } else {
            theme::text_muted().into()
        };
        div()
            .on_pads(click(i))
            .relative()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(u(6.))
            .h(u(46.))
            .px(u(8.))
            .rounded(u(12.))
            .when(lit, |d| d.child(kit::focus_pill(12.)))
            .when(on && !focused, |d| d.bg(kit::ink(0.14)))
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .truncate()
                    .text_size(u(15.))
                    .font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR })
                    .text_color(color)
                    .child(label.clone()),
            )
            .children(count.map(|n| {
                div().relative().flex_none().text_size(u(13.)).text_color(Hsla { a: color.a * 0.65, ..color }).child(n.to_string())
            }))
    }))
}

#[cfg(test)]
mod tests {
    use super::{filters_own_list, key_filter_indices};
    use heronite_data::console_theme::Layout;

    #[test]
    fn the_wheel_and_the_grid_are_filtered_in_place() {
        assert!(filters_own_list(Layout::Grid) && filters_own_list(Layout::Wheel));
        for l in [Layout::Spotlight, Layout::Cinema, Layout::Carousel, Layout::Shelves, Layout::Dashboard, Layout::Xbox] {
            assert!(!filters_own_list(l), "{l:?}");
        }
    }

    #[test]
    fn a_catalogue_keeps_only_the_key_filters() {
        use heronite_watch::catalog::CatalogFilter;
        let filter = |id: &str| CatalogFilter { id: id.to_owned(), label: id.to_owned(), values: vec!["a".to_owned()], required: false };
        // TMDB's order: length, genre, adult, rating, year, status.
        let tmdb = ["length", "genre", "adult", "rating", "year", "status"].map(filter);
        assert_eq!(key_filter_indices(&tmdb), [1, 4, 3], "genre, year, rating — the order the panel draws");
        // Simkl's: network, country, genre, year.
        let simkl = ["network", "country", "genre", "year"].map(filter);
        assert_eq!(key_filter_indices(&simkl), [2, 3], "the ones it has, in the panel's order");
        assert!(key_filter_indices(&[filter("network")]).is_empty(), "a source with none of them shows none");
    }
}
