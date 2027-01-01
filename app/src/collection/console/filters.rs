//! The Filters panel (Y on any tab). In Watch the same panel carries the fork's
//! rows (`watch_panel`, F-008): a catalogue tab lists the provider's catalogs,
//! orders and filters, every other tab the media type, the sort, the genre and
//! the provider.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec, SORT_SERIES_RELEASE};
use heronite_data::CollectionGame;
use heronite_i18n::{n_, tr};

use super::super::CollectionView;
use super::choices::Pick;
use super::layouts::{self, Filters, SHOW, WATCH_SORT};
use super::ConsoleUi;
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
/// browses by. The original language is one of them: a year alone brings every
/// country's titles. The rest a source declares (length, adult, a show's
/// status, a network, a country) stay on its own screens; a console panel is a
/// panel, not a form. The type (films or series) splits an anime list, and season
/// and format are how anime is browsed (AniList declares them); a source without
/// them shows none.
const KEY_FILTERS: [&str; 7] = ["type", "genre", "year", "language", "season", "format", "rating"];

/// The indices of [`KEY_FILTERS`] in a catalogue's own filter list, in that
/// order; a source that declares none of them shows none.
fn key_filter_indices(filters: &[heronite_watch::catalog::CatalogFilter]) -> Vec<usize> {
    KEY_FILTERS.iter().filter_map(|id| filters.iter().position(|filter| filter.id == *id)).collect()
}

pub(super) enum Results {
    Search,
    /// View all and a search from the Worlds picker both open a temporary
    /// grid over the current tab, leaving the library as it was.
    Scoped {
        origin: TabSpec,
        previous_search: String,
        previous_grid: Box<layouts::GridNav>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Series,
    Search,
    /// The provider's catalogs (a catalog tab).
    Catalog,
    /// One of the filters the source declares (a catalog tab), by index.
    Filter(usize),
    Shelf,
    Show,
    /// A Watch tab's sort (`WATCH_SORT`); a game tab's is `Pick(Pick::Sort)`.
    Sort,
    Favourites,
    /// A game filter with a list of values (`super::choices`).
    Pick(Pick),
    /// Watch: which list of My list.
    List,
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

#[derive(Default)]
pub(super) struct FiltersNav {
    focus: usize,
    /// An optional main row above the Library controls. Search still opens on the text field.
    row: Option<TabSpec>,
    // Cancel a search opened from the picker if no filter was changed.
    preview: bool,
    scroll: ScrollHandle,
    /// The focus moved: bring it into view on the next render.
    reveal: bool,
}

pub(super) fn filters_own_list(layout: Layout) -> bool {
    matches!(layout, Layout::Grid | Layout::Wheel)
}

fn target_for(tab: usize, spec: TabSpec, tabs: &[TabSpec], scoped: bool) -> (usize, TabSpec) {
    if scoped || spec.layout == Layout::Worlds {
        return (tab, TabSpec { layout: Layout::Grid, ..spec });
    }
    if filters_own_list(spec.layout) {
        return (tab, spec);
    }
    // F-035: a search of YouTube is asked for on its own page.
    match tabs.iter().position(|t| t.layout == Layout::Grid && t.source != crate::fork::watch::videos::SEARCH) {
        Some(i) => (i, tabs[i].clone()),
        None => (tabs.len(), TabSpec { layout: Layout::Grid, ..spec }),
    }
}

impl ConsoleUi {
    pub(super) fn results_origin_changed(&self, tabs: &[TabSpec], rows: &[heronite_data::console_theme::ShelfSpec]) -> bool {
        let Some(Results::Scoped { origin, .. }) = &self.results else { return false };
        let computed = self.tab_navs.get(self.tab).and_then(|nav| nav.grid.filters.shelf.as_ref());
        tabs.get(self.tab).is_none_or(|tab| tab.name != origin.name || tab.layout != origin.layout || tab.source != origin.source)
            || computed.is_some_and(|(kind, _)| {
                !rows.iter().any(|s| s.on && (s.kind == kind.as_ref() || (s.kind == "statuses" && kind.starts_with("status:"))))
            })
    }

    pub(super) fn close_filters(&mut self) {
        if self.filters.take().is_some_and(|panel| panel.preview) {
            self.close_results();
        }
    }

    pub(super) fn close_results(&mut self) {
        if let Some(Results::Scoped { previous_search, previous_grid, .. }) = self.results.take() {
            self.search = previous_search;
            if let Some(nav) = self.tab_navs.get_mut(self.tab) {
                nav.grid = *previous_grid;
            }
        }
    }
}

impl CollectionView {
    pub(super) fn viewing_scoped_grid(&self) -> bool {
        matches!(self.console.results, Some(Results::Scoped { .. }))
    }

    pub(super) fn filters_target(&self) -> (usize, TabSpec) {
        let (tab, spec) = self.console_tab_spec();
        let scoped = self.viewing_scoped_grid();
        // Fork-Seam: F-008 — and My list's carousel, which its grid's filters rule.
        if !scoped && ((spec.layout == Layout::Carousel && self.is_my_list(&spec)) || self.on_video_search()) {
            return (tab, spec);
        }
        // Fork-Seam: F-008 — the Watch filters are about the whole library: a
        // result grid over `all`, even when the tab underneath is a rail; under a
        // catalogue page, over its catalogue.
        if self.space == Space::Watch && !scoped && !filters_own_list(spec.layout) {
            let (after, source) = crate::fork::watch::pages::results_grid(&spec.source);
            return (look::theme().tabs.len() + after, TabSpec::new("", Layout::Grid, source));
        }
        target_for(tab, spec, &look::theme().tabs, scoped)
    }

    pub(super) fn open_scoped_grid(&mut self, origin: TabSpec, filters: Filters) {
        let previous_grid = Box::new(std::mem::take(&mut self.tab_nav(self.console.tab).grid));
        self.console.results = Some(Results::Scoped { origin, previous_grid, previous_search: std::mem::take(&mut self.console.search) });
        self.tab_nav(self.console.tab).grid.filters = filters;
    }

    /// Opens the panel with the search field focused.
    pub(super) fn open_console_filters(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let (tab, spec) = self.console_tab_spec();
        // The fork's spaces have no series to sort a row by.
        let row = (self.space == Space::Games
            && self.console.results.is_none()
            && self.console.tab_navs.get(tab).is_some_and(|n| n.can_sort_row(spec.layout)))
        .then(|| spec.clone());
        let preview = spec.layout == Layout::Worlds && !self.console.worlds.open() && self.console.results.is_none();
        if preview {
            self.open_scoped_grid(spec, self.console.world_filters());
        }
        self.console.filters = Some(FiltersNav { focus: usize::from(row.is_some()), row, preview, ..Default::default() });
        cx.notify();
    }

    /// The filters changed: the target grid from its first game, in sight.
    pub(super) fn console_show_filtered(&mut self) {
        if let Some(panel) = &mut self.console.filters {
            panel.preview = false;
            if panel.row.take().is_some() {
                panel.focus = panel.focus.saturating_sub(1);
            }
        }
        let (target, _) = self.filters_target();
        let nav = &mut self.tab_nav(target).grid;
        nav.index = 0;
        nav.toolbar = None;
        nav.restart = true;
        self.tab_nav(target).wheel.restart_list();
        self.tab_nav(target).carousel.restart_list();
        if self.console.worlds.open() && !self.viewing_scoped_grid() {
            self.console.worlds.show_games();
        } else if target >= look::theme().tabs.len() {
            self.console.results = Some(Results::Search);
        } else if target != self.console.tab {
            self.console.tab = target;
            self.console.tab_dir = 1.;
        }
    }

    fn target_filters(&self, target: usize) -> Filters {
        self.console.tab_navs.get(target).map_or_else(|| Filters::from_kept(&self.console.kept_filters), |n| n.grid.filters.clone())
    }

    pub(super) fn filter_items(&self) -> Vec<Item> {
        // F-035: videos have the fields of Watch that say something of a video.
        if self.on_video_search() {
            return self.video_search_items();
        }
        if self.space == Space::Youtube {
            let (target, spec) = self.filters_target();
            let mut items = vec![Item::Search];
            items.extend((spec.source == "all" || spec.source.starts_with("genre:")).then_some(Item::Kind));
            items.push(Item::Sort);
            let channels = !spec.source.starts_with("genre:") && !watch_sources::genres(&self.watch_tab_games(target, &spec)).is_empty();
            items.extend(channels.then_some(Item::Genre));
            return items;
        }
        // Fork-Seam: F-008 — a Watch tab lists its own fields.
        if self.space == Space::Watch {
            let (target, spec) = self.filters_target();
            let games = self.watch_tab_games(target, &spec);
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
            if spec.source == crate::fork::watch::my_list::SOURCE {
                v.push(Item::List);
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
        let mut v = Vec::new();
        if self.console.filters.as_ref().is_some_and(|panel| panel.row.is_some()) {
            v.push(Item::Series);
        }
        v.push(Item::Search);
        if f.shelf.is_some() {
            v.push(Item::Shelf);
        }
        v.extend([Item::Show, Item::Favourites, Item::Pick(Pick::Sort)]);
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
            Pad::Left | Pad::Right | Pad::A | Pad::X if items[i] == Item::Series => {
                let Some(spec) = nav.row.as_ref() else { return true };
                let on = self.console.kept_filters.series_in(spec);
                let next = pad == Pad::Right || (pad == Pad::A && !on);
                if on != next {
                    let spec = spec.clone();
                    self.tab_nav(self.console.tab).row_focus = self.console.art_want.clone();
                    self.keep_console_filters(|k| k.set_series_in(&spec, next));
                }
                return true;
            }
            _ => {}
        }
        let (target, spec) = self.filters_target();
        // F-035: the rows of YouTube's search.
        if let (Pad::A | Pad::Left | Pad::Right, Some((_, values, at))) = (pad, self.video_search_row(items[i])) {
            if pad == Pad::A {
                self.open_watch_pick(items[i], window, cx);
            } else {
                self.video_search_pick(items[i], layouts::step(at, values.len(), pad.dir(), false));
            }
            return true;
        }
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
            self.video_search_reset_all();
        }
        let mut f = before.0.clone();
        // ◀ ▶ stop at the ends; A goes round.
        let turn = |v: usize, n: usize| match pad {
            Pad::A => (v + 1) % n,
            _ => layouts::step(v, n, pad.dir(), false),
        };
        // The Watch genre and provider lists are the tab's own, the same the
        // grid applies (`fork/watch/filters.rs`).
        let watch_games = if self.space.watches() { self.watch_tab_games(target, &spec) } else { Vec::new() };
        let genres = watch_sources::genres(&watch_games);
        let providers = watch_sources::providers(&watch_games);
        match (pad, items[i]) {
            // Watch's first order is the one its titles come in.
            (Pad::X, _) if self.space.watches() => f = Filters { sort: 0, ..Filters::default() },
            (Pad::X, _) => f = Filters::default(),
            (Pad::A, Item::Shelf) => f.clear_shelf(),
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
            (Pad::Left | Pad::Right | Pad::A, Item::List) => f.choose_list(turn(f.list, self.watch_lists().len())),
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
        let placeholder = crate::fork::watch::words::search();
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
            Some(Item::Series) => return vec![hint(Btn::A, tr!("Change")), hint(Btn::X, tr!("Default order")), hint(Btn::B, tr!("Done"))],
            Some(Item::Search) => vec![hint(Btn::A, tr!("Type"))],
            Some(Item::Shelf) => vec![hint(Btn::A, tr!("Clear"))],
            Some(Item::Favourites) => vec![hint(Btn::A, tr!("Change"))],
            Some(Item::Pick(_)) => vec![hint(Btn::A, tr!("Choose")), hint(Btn::LeftRight, tr!("Change"))],
            // Fork-Seam: F-008 — the Watch rows with a list open the picker on A.
            Some(Item::Catalog | Item::Sort | Item::Filter(_) | Item::Genre | Item::Provider) if self.space.watches() => {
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
        let placeholder = crate::fork::watch::words::search();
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
        let FilterBody { children, places, count } = if self.space.watches() {
            self.watch_filters_body(focus, &items, target, &spec, field.into_any_element())
        } else {
            let to = |item: Item, then: &[Pad]| -> Vec<Pad> { clicks(&items, at, item, then) };
            // What each "Show" choice lists: a game with copies once, by a copy it keeps.
            let f = self.tab_nav(target).grid.filters.clone();
            let games = self.grid_copies(target, &spec.source, &f, true);
            let count = |f: &dyn Fn(&CollectionGame) -> bool| {
                self.collapse_copies(&lib, games.iter().map(|g| g.as_ref()).filter(|g| f(g)).collect::<Vec<&CollectionGame>>()).len()
            };
            let counts = [count(&|_| true), count(&|g| g.installed), count(&|g| !g.installed)];
            let shown = self.grid_keys(target, &spec).len();
            let tally = tr!("{shown} of {total} games", shown, total = counts[0]);
            let show: Vec<(SharedString, Option<usize>)> =
                SHOW_LABELS.iter().zip(counts).map(|(l, n)| (SharedString::from(heronite_i18n::tr(l)), Some(n))).collect();
            let row = |item: Item, label: &str, ic: Icon, value: AnyElement| {
                let on = focus == item;
                kit::row_base(on)
                    .on_hover_pads(to(item, &[]))
                    .on_pads(to(item, &[Pad::A]))
                    .child(div().relative().child(icon(ic, u(20.), tint(on))))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .when(item != Item::Series, |d| d.truncate())
                            .text_size(u(17.))
                            .child(label.to_string()),
                    )
                    .child(div().relative().child(value))
                    .into_any_element()
            };
            // A filter with a list: `‹ value ›`, faded while it lets every game through.
            let pick_row = |p: Pick| {
                let item = Item::Pick(p);
                let on = focus == item;
                let values = self.pick_values(p, &spec.source, &f);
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
            let mut children: Vec<AnyElement> = Vec::new();
            let mut places: Vec<(Item, usize)> = Vec::new();
            if let Some(tab) = self.console.filters.as_ref().and_then(|panel| panel.row.as_ref()) {
                places.push((Item::Series, children.len()));
                children.push(kit::caption(format!("{} · {}", super::tab_label(tab), tr!("Sort"))).truncate().into_any_element());
                children.push(row(
                    Item::Series,
                    heronite_i18n::tr(layouts::SORT[SORT_SERIES_RELEASE]),
                    Icon::ViewList,
                    kit::toggle_pill(self.console.kept_filters.series_in(tab), focus == Item::Series).into_any_element(),
                ));
                // The game count and the controls below it belong to the search target, which can be a different tab.
                let target_name = if target < look::theme().tabs.len() { super::tab_label(&spec) } else { tr!("Library").into() };
                children.push(kit::caption(format!("{target_name} · {tally}")).truncate().into_any_element());
            }
            places.push((Item::Search, children.len()));
            children.push(field.into_any_element());
            if let Some((_, title)) = &f.shelf {
                places.push((Item::Shelf, children.len()));
                children.push(row(
                    Item::Shelf,
                    title,
                    Icon::ViewList,
                    icon(Icon::Close, u(18.), tint(focus == Item::Shelf)).into_any_element(),
                ));
            }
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
            let count = tally.into();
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
            // With a row's own sort above, the count is by the controls it belongs to.
            .when(nav.row.is_none(), |head| {
                head.child(div().pb(u(3.)).flex_none().text_size(u(15.)).text_color(theme::text_muted()).child(count))
            });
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
    use super::{key_filter_indices, target_for, ConsoleUi, Layout, Results, TabSpec};

    #[test]
    fn a_catalogue_keeps_only_the_key_filters() {
        use heronite_watch::catalog::CatalogFilter;
        let filter = |id: &str| CatalogFilter { id: id.to_owned(), label: id.to_owned(), values: vec!["a".to_owned()], required: false };
        let tmdb = ["length", "genre", "adult", "rating", "language", "year", "status"].map(filter);
        assert_eq!(key_filter_indices(&tmdb), [1, 5, 4, 3], "genre, year, language, rating — the order the panel draws");
        // Simkl's: network, country, genre, year.
        let simkl = ["network", "country", "genre", "year"].map(filter);
        assert_eq!(key_filter_indices(&simkl), [2, 3], "the ones it has, in the panel's order");
        assert!(key_filter_indices(&[filter("network")]).is_empty(), "a source with none of them shows none");
    }

    #[test]
    fn a_picker_search_is_temporary_even_if_the_panel_closes_unchanged() {
        for preview in [true, false] {
            let mut ui = ConsoleUi::default();
            ui.tab_navs.push(Default::default());
            ui.tab_navs[0].grid.index = 4;
            ui.results = Some(Results::Scoped {
                origin: TabSpec::new("Worlds", Layout::Worlds, "installed"),
                previous_search: "other tab".into(),
                previous_grid: Box::new(std::mem::take(&mut ui.tab_navs[0].grid)),
            });
            ui.filters = Some(super::FiltersNav { preview, ..Default::default() });
            ui.search = "picker only".into();
            ui.close_filters();
            assert!(ui.filters.is_none());
            assert_eq!(ui.results.is_none(), preview);
            if !preview {
                assert_eq!(ui.search, "picker only");
                ui.close_results();
            }
            assert_eq!(ui.search, "other tab");
            assert_eq!(ui.tab_navs[0].grid.index, 4);
        }
    }

    #[test]
    fn temporary_results_restore_search_grid_and_saved_filters_on_exit() {
        let origin = TabSpec::new("Collection", Layout::Shelves, "favourites");
        let mut console = ConsoleUi::default();
        console.tab_navs.push(Default::default());
        console.kept_filters.show = 2;
        console.kept_filters.sort = heronite_data::console_theme::SORT_SERIES_RELEASE;
        console.tab_navs[0].grid.filters = super::Filters::from_kept(&console.kept_filters);
        console.tab_navs[0].grid.index = 9;
        console.tab_navs[0].grid.filters.favourites = true;
        console.results = Some(Results::Scoped {
            previous_grid: Box::new(std::mem::take(&mut console.tab_navs[0].grid)),
            origin: origin.clone(),
            previous_search: "library query".into(),
        });
        console.search = "shelf query".into();
        assert!(!console.results_origin_changed(std::slice::from_ref(&origin), &[]));
        console.tab_navs[0].grid.filters.shelf = Some(("recent".into(), "Recent".into()));
        assert!(console.results_origin_changed(std::slice::from_ref(&origin), &[]));
        let enabled = [heronite_data::console_theme::ShelfSpec::new("recent", true)];
        assert!(!console.results_origin_changed(std::slice::from_ref(&origin), &enabled));
        let mut customized = origin.clone();
        customized.shelves = Some(enabled.to_vec());
        assert!(!console.results_origin_changed(&[customized], &enabled));
        console.tab_navs[0].grid.filters.shelf = Some(("status:played".into(), "Played".into()));
        let statuses = [heronite_data::console_theme::ShelfSpec::new("statuses", true)];
        assert!(!console.results_origin_changed(&[origin], &statuses));
        assert!(console.results_origin_changed(&[TabSpec::new("Collection", Layout::Shelves, "installed")], &enabled));
        assert!(console.results_origin_changed(&[], &enabled));
        console.close_results();
        assert_eq!(console.search, "library query");
        assert_eq!(console.kept_filters.show, 2);
        assert_eq!(console.kept_filters.sort, heronite_data::console_theme::SORT_SERIES_RELEASE);
        assert_eq!(console.tab_navs[0].grid.filters.sort, console.kept_filters.sort);
        assert_eq!(console.tab_navs[0].grid.index, 9);
        assert!(console.tab_navs[0].grid.filters.favourites);
        assert!(console.results.is_none());
    }

    #[test]
    fn every_layout_routes_the_sort_picker_to_its_existing_game_list() {
        let library = TabSpec::new("Library", Layout::Grid, "all");
        for &layout in Layout::ALL {
            let tab = TabSpec::new("Favourites", layout, "favourites");
            let tabs = [tab.clone(), library.clone()];
            let (i, target) = target_for(0, tab.clone(), &tabs, false);
            match layout {
                Layout::Grid | Layout::Wheel => assert_eq!((i, target), (0, tab)),
                Layout::Worlds => assert_eq!((i, target.layout, target.source), (0, Layout::Grid, tab.source)),
                Layout::Cinema | Layout::Carousel | Layout::Shelves | Layout::Xbox | Layout::Dashboard | Layout::Spotlight => {
                    assert_eq!((i, target), (1, library.clone()));
                    let (i, results) = target_for(0, tab.clone(), &tabs[..1], false);
                    assert_eq!((i, results.layout, results.source), (1, Layout::Grid, tab.source));
                }
            }
        }
    }

    #[test]
    fn view_all_keeps_the_origin_even_with_an_unrelated_grid_tab() {
        for layout in [Layout::Cinema, Layout::Shelves] {
            let source = TabSpec::new("PS2", layout, "platform:PlayStation 2");
            let library = TabSpec::new("Library", Layout::Grid, "installed");
            let tabs = [source.clone(), library.clone()];
            for theme in [&tabs[..], &tabs[..1]] {
                let (i, grid) = target_for(0, source.clone(), theme, true);
                assert_eq!((i, grid.layout, grid.source), (0, Layout::Grid, source.source.clone()));
            }
            assert_eq!(target_for(0, source.clone(), &tabs, false), (1, library));
            assert_eq!(target_for(0, source, &tabs[..1], false).0, 1);
        }
    }
}
