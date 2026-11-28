//! Y on any tab: the Filters panel along the right edge, the search field
//! on top (focused when it opens), then what the Library grid shows: Show,
//! Sort, Favourites only, Status and Category (manual categories, then
//! smart ones). Every change shows at once
//! behind it, in the tab's own list when it filters one (a Grid, a Wheel:
//! [`filters_own_list`]), else the theme's first Grid tab, else (a
//! theme without one, like Minimal) a grid of the results over the tab that
//! B closes (`ConsoleUi::results`). A types the search on the on-screen
//! keyboard, a physical keyboard types into the field directly; X resets
//! everything; B or Y closes. Show, Sort and Favourites are kept for the
//! next time console mode starts (`console.json`'s `keptFilters`). In a
//! theme without a Grid, the results grid is not open then, so its Show
//! also moves the Carousel's pill, and the pill moves it back.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::{Layout, TabSpec};
use heronite_data::CollectionGame;
use heronite_i18n::{n_, tr};

use super::super::CollectionView;
use super::layouts::{self, category_options, status_options, Filters, SHOW};
use crate::collection::Space;
use crate::console::kit::{self, u};
use crate::console::osk::{Osk, OskEvent};
use crate::console::pointer::{self, Clickable};
use crate::console::{hint, look, motion, Btn, Hint, Pad};
use crate::fork::watch::sources as watch_sources;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// The labels of the Grid's `SHOW` and `SORT` (A–Z, last played, most
/// played), short enough for a third of the panel.
const SHOW_LABELS: [&str; 3] = [n_!("All"), n_!("Installed"), n_!("Not installed")];
const SORT: [&str; 3] = [n_!("Title"), n_!("Last played"), n_!("Playtime")];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Search,
    /// The provider's catalogs (a catalog tab).
    Catalog,
    /// One of the filters the source declares (a catalog tab), by index.
    Filter(usize),
    Show,
    Sort,
    Favourites,
    Status,
    Category,
    Kind,
    Genre,
    Provider,
}

/// The panel's focus (index in [`CollectionView::filter_items`]).
#[derive(Default)]
pub(super) struct FiltersNav {
    focus: usize,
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
        if self.space == Space::Watch {
            // The Watch filters are about the whole library: a result grid
            // over `all`, even when the tab underneath is a rail or a type.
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
        super::watch_panel::filter_panel_opened();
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

    pub(super) fn filter_items(&self) -> Vec<Item> {
        if self.space == Space::Watch {
            let (_, spec) = self.filters_target();
            let games = self.console_games(&spec.source);
            let mut v = vec![Item::Search];
            if let Some(kind) = crate::collection::watch_catalog::feed_kind(&spec.source) {
                // A catalog tab is browsed by what the provider declares: its
                // catalogs, the orders it can page by, and its own filters — none
                // of which a search carries (TMDB's `/search` takes no discover
                // filters), so the panel keeps only the field while one is typed.
                if self.console.search.trim().is_empty() && !self.watch_catalogs_of(kind).is_empty() {
                    v.push(Item::Catalog);
                    let descriptor = self.watch_descriptor(kind);
                    if descriptor.as_ref().is_some_and(|(_, descriptor)| descriptor.sorts.len() > 1) {
                        v.push(Item::Sort);
                    }
                    if let Some((_, descriptor)) = descriptor.as_ref() {
                        for index in 0..descriptor.filters.len() {
                            v.push(Item::Filter(index));
                        }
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
        let mut v = vec![Item::Search, Item::Show, Item::Sort, Item::Favourites];
        if self.lib.as_ref().is_some_and(|l| !l.statuses.is_empty()) {
            v.push(Item::Status);
        }
        if category_options(&self.categories).len() > 1 || !self.smart_groups.is_empty() {
            v.push(Item::Category);
        }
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
            Pad::Up | Pad::Down => {
                nav.focus = layouts::step(i, items.len(), pad.dir(), false);
                return true;
            }
            Pad::A if items[i] == Item::Search => {
                self.filters_keyboard(window, cx);
                return true;
            }
            _ => {}
        }
        let status_n = self.lib.as_ref().map_or(0, |l| l.statuses.len()) + 1;
        let category_n = category_options(&self.categories).len();
        let pick_n = category_n + self.smart_groups.groups.len();
        let (target, spec) = self.filters_target();
        let watch_games = if self.space == Space::Watch { self.console_games(&spec.source) } else { Vec::new() };
        let genres = watch_sources::genres(&watch_games);
        let providers = watch_sources::providers(&watch_games);
        let genre_n = genres.len() + 1;
        let provider_n = providers.len() + 1;
        // A catalog tab changes the feed, not the local filter indices: the
        // provider decides which catalogs, orders and filters exist.
        if self.space == Space::Watch {
            if let Some(kind) = crate::collection::watch_catalog::feed_kind(&spec.source) {
                let cycling = matches!(pad, Pad::Left | Pad::Right | Pad::A);
                let catalogs = self.watch_catalogs_of(kind);
                if cycling && !catalogs.is_empty() && matches!(items[i], Item::Catalog | Item::Sort | Item::Filter(_)) {
                    let source = self.watch_feed_source(kind);
                    let current = self.watch_feed_catalog(kind);
                    let sort = self.watch_feed_sort(kind);
                    let filters = self.watch_feed_filters(kind);
                    let descriptor = self.watch_descriptor(kind);
                    let step = |at: usize, total: usize| {
                        if pad == Pad::A {
                            (at + 1) % total
                        } else {
                            layouts::step(at, total, pad.dir(), false)
                        }
                    };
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
        let before = (self.tab_nav(target).grid.filters.clone(), self.console.search.clone());
        if pad == Pad::X {
            self.console.search.clear();
        }
        let f = &mut self.tab_nav(target).grid.filters;
        // ◀ ▶ stop at the ends; A goes round.
        let turn = |v: &mut usize, n: usize| {
            *v = match pad {
                Pad::A => (*v + 1) % n,
                _ => layouts::step(*v, n, pad.dir(), false),
            }
        };
        match (pad, items[i]) {
            (Pad::X, _) => *f = Filters::default(),
            (Pad::Left | Pad::Right | Pad::A, Item::Show) => turn(&mut f.show, SHOW.len()),
            (Pad::Left | Pad::Right | Pad::A, Item::Sort) => turn(&mut f.sort, SORT.len()),
            (Pad::Left | Pad::Right | Pad::A, Item::Status) => turn(&mut f.status, status_n),
            (Pad::Left | Pad::Right | Pad::A, Item::Category) => {
                let mut pick = f.category_pick(category_n);
                turn(&mut pick, pick_n);
                f.set_category_pick(pick, category_n);
            }
            (Pad::Left | Pad::Right | Pad::A, Item::Favourites) => f.favourites = !f.favourites,
            (Pad::Left | Pad::Right | Pad::A, Item::Kind) => turn(&mut f.kind, 3),
            (Pad::Left | Pad::Right | Pad::A, Item::Genre) => {
                let at = f.genre.as_ref().and_then(|chosen| genres.iter().position(|genre| genre == chosen)).map_or(0, |i| i + 1);
                let mut next = at;
                turn(&mut next, genre_n);
                f.genre = next.checked_sub(1).and_then(|i| genres.get(i).cloned());
            }
            (Pad::Left | Pad::Right | Pad::A, Item::Provider) => {
                let at =
                    f.provider.as_ref().and_then(|chosen| providers.iter().position(|provider| provider == chosen)).map_or(0, |i| i + 1);
                let mut next = at;
                turn(&mut next, provider_n);
                f.provider = next.checked_sub(1).and_then(|i| providers.get(i).cloned());
            }
            _ => return true,
        }
        if (self.tab_nav(target).grid.filters.clone(), self.console.search.clone()) != before {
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
        if self.space == Space::Watch {
            let mut h = match self.focused_filter() {
                Some(Item::Search) => vec![hint(Btn::A, tr!("Media type"))],
                _ => vec![hint(Btn::LeftRight, tr!("Change"))],
            };
            h.push(hint(Btn::X, tr!("Reset all")));
            h.push(hint(Btn::B, tr!("Done")));
            return h;
        }
        let mut h = match self.focused_filter() {
            Some(Item::Search) => vec![hint(Btn::A, tr!("Type"))],
            Some(Item::Favourites) => vec![hint(Btn::A, tr!("Change"))],
            _ => vec![hint(Btn::LeftRight, tr!("Change"))],
        };
        h.push(hint(Btn::X, tr!("Reset all")));
        h.push(hint(Btn::B, tr!("Done")));
        h
    }

    pub(super) fn render_console_filters(&mut self) -> Option<AnyElement> {
        if self.space == Space::Watch {
            return self.render_watch_filters();
        }
        let focus = self.focused_filter()?;
        let lib = self.lib.clone()?;
        let (target, spec) = self.filters_target();
        // What each "Show" choice lists: a game with copies once, by a copy it keeps.
        let games = self.console_copies(&spec.source);
        let count = |f: &dyn Fn(&CollectionGame) -> bool| {
            self.collapse_copies(&lib, games.iter().map(|g| g.as_ref()).filter(|g| f(g)).collect::<Vec<&CollectionGame>>()).len()
        };
        let counts = [count(&|_| true), count(&|g| g.installed), count(&|g| !g.installed)];
        let shown = self.grid_keys(target, &spec).len();
        let f = self.tab_nav(target).grid.filters.clone();
        let search = self.console.search.clone();

        let tint = |on: bool| -> Hsla {
            if on {
                theme::console_on_focus().into()
            } else {
                theme::text_muted().into()
            }
        };
        let items = self.filter_items();
        // A click on an item: ↑ ↓ to it, then `then`.
        let at = items.iter().position(|i| *i == focus).unwrap_or(0);
        let to = |item: Item, then: &[Pad]| -> Vec<Pad> {
            let Some(j) = items.iter().position(|i| *i == item) else { return Vec::new() };
            let mut pads = pointer::along(at, j, Pad::Up, Pad::Down);
            pads.extend_from_slice(then);
            pads
        };
        let field =
            kit::row_base(focus == Item::Search)
                .on_hover_pads(to(Item::Search, &[]))
                .on_pads(to(Item::Search, &[Pad::A]))
                .when(focus != Item::Search, |d| d.bg(kit::ink(0.07)))
                .child(div().relative().child(icon(Icon::FaSearch, u(18.), tint(focus == Item::Search))))
                .child(
                    div().relative().flex_1().min_w_0().truncate().text_size(u(17.)).when(search.is_empty(), |d| d.opacity(0.6)).child(
                        if search.is_empty() { SharedString::from(tr!("Search games")) } else { format!("{search}\u{2502}").into() },
                    ),
                );
        let show: Vec<(SharedString, Option<usize>)> =
            SHOW_LABELS.iter().zip(counts).map(|(l, n)| (SharedString::from(heronite_i18n::tr(l)), Some(n))).collect();
        let sort: Vec<(SharedString, Option<usize>)> = SORT.iter().map(|l| (SharedString::from(heronite_i18n::tr(l)), None)).collect();
        let statuses = status_options(&lib);
        let categories = category_options(&self.categories);
        let (pick, pick_n) = (f.category_pick(categories.len()), categories.len() + self.smart_groups.groups.len());
        let category =
            match (f.group.checked_sub(1).and_then(|i| self.smart_groups.groups.get(i)), categories.get(f.category).cloned().flatten()) {
                (Some(g), _) => g.name.clone(),
                (None, None) => tr!("Any category").to_string(),
                (None, Some(name)) => crate::collection::view_filters::category_label(&name),
            };
        let row = |item: Item, label: String, ic: Icon, value: AnyElement| {
            let on = focus == item;
            kit::row_base(on)
                .on_hover_pads(to(item, &[]))
                .on_pads(to(item, &[Pad::A]))
                .child(div().relative().child(icon(ic, u(20.), tint(on))))
                .child(div().relative().flex_1().min_w_0().truncate().text_size(u(17.)).child(label))
                .child(div().relative().child(value))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(u(6.))
            .child(field)
            .child(kit::caption(tr!("Show")))
            .child(
                segments(&show, f.show, focus == Item::Show, |k| to(Item::Show, &pointer::along(f.show, k, Pad::Left, Pad::Right)))
                    .on_hover_pads(to(Item::Show, &[])),
            )
            .child(kit::caption(tr!("Sort")))
            .child(
                segments(&sort, f.sort, focus == Item::Sort, |k| to(Item::Sort, &pointer::along(f.sort, k, Pad::Left, Pad::Right)))
                    .on_hover_pads(to(Item::Sort, &[])),
            )
            .child(kit::caption(tr!("Only")))
            .child(row(
                Item::Favourites,
                tr!("Favourites").to_string(),
                Icon::Star,
                kit::toggle_pill(f.favourites, focus == Item::Favourites).into_any_element(),
            ));
        if items.contains(&Item::Status) {
            let value = statuses.get(f.status).cloned().unwrap_or_default();
            let on = focus == Item::Status;
            body = body.child(row(
                Item::Status,
                tr!("Status").to_string(),
                Icon::Flag,
                kit::choice_clickable(
                    value,
                    on,
                    f.status > 0,
                    f.status + 1 < statuses.len(),
                    120.,
                    to(Item::Status, &[Pad::Left]),
                    to(Item::Status, &[Pad::Right]),
                )
                .into_any_element(),
            ));
        }
        if items.contains(&Item::Category) {
            let on = focus == Item::Category;
            body = body.child(row(
                Item::Category,
                tr!("Category").to_string(),
                Icon::Folder,
                kit::choice_clickable(
                    category,
                    on,
                    pick > 0,
                    pick + 1 < pick_n,
                    120.,
                    to(Item::Category, &[Pad::Left]),
                    to(Item::Category, &[Pad::Right]),
                )
                .into_any_element(),
            ));
        }
        let footer = div()
            .flex()
            .items_center()
            .px(u(8.))
            .pt(u(12.))
            .border_t_1()
            .border_color(kit::ink(0.08))
            .text_size(u(15.))
            .text_color(theme::text_muted())
            .child(tr!("{shown} of {total} games", shown, total = counts[0]));
        let panel = div()
            .absolute()
            .top_0()
            .bottom_0()
            .right_0()
            .w(u(470.))
            .flex()
            .flex_col()
            .gap(u(14.))
            .px(u(18.))
            .pt(u(26.))
            .pb(u(70.))
            .bg(theme::console_sidebar())
            .border_l_1()
            .border_color(kit::ink(0.08))
            .shadow(kit::shadow(0.5, 0., 40.))
            .eats_clicks()
            .child(div().px(u(8.)).child(kit::title(tr!("Filters"), 30.)))
            .child(body)
            .child(div().flex_1())
            .child(footer);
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

/// One choice among a few side by side (Show, Sort), with an optional
/// count each; the chosen one is lit, with the focus pill while its row has
/// the focus.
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
    use super::filters_own_list;
    use heronite_data::console_theme::Layout;

    #[test]
    fn the_wheel_and_the_grid_are_filtered_in_place() {
        assert!(filters_own_list(Layout::Grid) && filters_own_list(Layout::Wheel));
        for l in [Layout::Spotlight, Layout::Cinema, Layout::Carousel, Layout::Shelves, Layout::Dashboard, Layout::Xbox] {
            assert!(!filters_own_list(l), "{l:?}");
        }
    }
}
