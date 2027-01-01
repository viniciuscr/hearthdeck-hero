//! The Watch Filters panel's rows: Type, Sort, Genre and Provider, and a
//! catalogue's catalogs, orders and key filters, with search on top. This is
//! fork-owned; upstream's `filters.rs` draws the panel around these rows.

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::TabSpec;
use heronite_data::CollectionGame;
use heronite_i18n::{tr, trc};
use heronite_watch::catalog::{CatalogDescriptor, CatalogSort};

use super::filters::{clicks, segments, FilterBody, Item};
use super::layouts::{Filters, WATCH_SORT};
use crate::collection::{CollectionView, Space};
use crate::console::kit::{self, u};
use crate::console::picker::{Choice, Picked, Picker};
use crate::console::pointer::{self, Clickable};
use crate::console::{look, Pad};
use crate::fork::watch::my_list::{self, List};
use crate::fork::watch::sources as watch_sources;
use crate::fork::watch::videos;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

impl CollectionView {
    /// Whether a tab is My list.
    pub(super) fn is_my_list(&self, spec: &TabSpec) -> bool {
        self.space == Space::Watch && spec.source == my_list::SOURCE
    }

    /// The list My list shows on `tab`; `None` for any other tab.
    pub(super) fn my_list_games(&self, tab: usize, spec: &TabSpec) -> Option<Vec<Arc<CollectionGame>>> {
        self.is_my_list(spec).then(|| self.console_games(self.watch_list_of(tab).source()))
    }

    /// The list `tab`'s filters are on.
    pub(super) fn watch_list_of(&self, tab: usize) -> List {
        self.watch_list_at(self.console.tab_navs.get(tab).map_or(0, |nav| nav.grid.filters.list))
    }

    /// What narrows the titles of `tab` beside its list: the search, the type, the
    /// genre and the provider, as a layout with no filter bar names them.
    pub(super) fn watch_narrowed(&self, tab: usize) -> Vec<SharedString> {
        let search = self.console.search.trim();
        let mut by: Vec<SharedString> = (!search.is_empty()).then(|| format!("\u{201c}{search}\u{201d}").into()).into_iter().collect();
        if let Some(filters) = self.console.tab_navs.get(tab).map(|nav| &nav.grid.filters) {
            by.extend((filters.kind > 0).then(|| watch_kind_label(filters.kind)));
            by.extend(filters.genre.iter().chain(&filters.provider).map(|value| value.clone().into()));
        }
        by
    }

    /// My list's lists by name and the one `tab` is on, for a layout with no filter
    /// bar: its name also says what narrows it.
    pub(super) fn watch_list_names(&self, tab: usize) -> (Vec<SharedString>, usize) {
        let mut names: Vec<SharedString> = self.watch_lists().iter().map(|list| list.label().into()).collect();
        let kept = self.console.tab_navs.get(tab).map_or(0, |nav| nav.grid.filters.list);
        let at = if kept < names.len() { kept } else { 0 };
        let by = self.watch_narrowed(tab);
        if !by.is_empty() {
            names[at] = format!("{} \u{b7} {}", names[at], by.join(" \u{b7} ")).into();
        }
        (names, at)
    }

    /// Takes all of that off; the list and its order stay.
    pub(super) fn watch_widen(&mut self, tab: usize) {
        self.console.search.clear();
        let filters = &mut self.tab_nav(tab).grid.filters;
        (filters.kind, filters.genre, filters.provider) = (0, None, None);
        self.tab_nav(tab).carousel.restart_list();
        self.tab_nav(tab).wheel.restart_list();
    }

    /// The lists My list offers, in the person's order.
    pub(super) fn watch_lists(&self) -> Vec<List> {
        crate::console::themes::read_for(&self.app_paths, Space::Watch, crate::fork::watch::pages::lists)
    }

    /// The list a filter's index names (past the end: the first).
    fn watch_list_at(&self, index: usize) -> List {
        let lists = self.watch_lists();
        lists.get(index).or(lists.first()).copied().unwrap_or(List::Watchlist)
    }

    /// The titles a Watch tab's grid and its filters are about.
    pub(super) fn watch_tab_games(&self, tab: usize, spec: &TabSpec) -> Vec<Arc<CollectionGame>> {
        self.my_list_games(tab, spec).unwrap_or_else(|| self.console_games(&spec.source))
    }

    /// Opens the My list tab on the list a row's `kind` names. `false` when it
    /// names none, or the theme has no such tab.
    pub(super) fn open_my_list(&mut self, kind: &str) -> bool {
        let Some(list) = self.watch_lists().iter().position(|list| list.source() == kind) else { return false };
        let Some(tab) = look::theme().tabs.iter().position(|tab| tab.source == my_list::SOURCE) else { return false };
        self.console.search.clear();
        let grid = &mut self.tab_nav(tab).grid;
        grid.filters = Filters { list, sort: 0, ..Filters::default() };
        grid.index = 0;
        grid.toolbar = None;
        grid.restart = true;
        self.console.tab = tab;
        self.console.tab_dir = 1.;
        true
    }

    /// A Watch grid with nothing in it: an empty list says how it fills, a
    /// filtered one that nothing matched.
    pub(super) fn watch_grid_empty(&self, tab: usize, spec: &TabSpec) -> AnyElement {
        if self.on_video_search() {
            return self.render_no_videos_found();
        }
        if self.space == Space::Youtube {
            let empty = self.watch_tab_games(tab, spec).is_empty();
            let title = if empty { tr!("Nothing here yet") } else { tr!("No videos match") };
            let about = if empty { "" } else { tr!("Change the filters above or the search (Y).") };
            return kit::empty(Icon::FaSearch, title, about).into_any_element();
        }
        if self.watch_tab_games(tab, spec).is_empty() {
            return kit::empty(Icon::GridView, tr!("Nothing here yet"), tr!("Titles are added from their own page.")).into_any_element();
        }
        kit::empty(Icon::FaSearch, tr!("No titles match"), tr!("Change the filters above or the search (Y).")).into_any_element()
    }

    /// The Watch rows in the Filters panel's body, in draw order, with where
    /// each focusable item sits among them (for the scroll) and the head's
    /// count line. `field` is the search row the shared panel built.
    pub(super) fn watch_filters_body(
        &mut self,
        focus: Item,
        items: &[Item],
        target: usize,
        spec: &TabSpec,
        field: AnyElement,
    ) -> FilterBody {
        let games = self.watch_tab_games(target, spec);
        let genres = watch_sources::genres(&games);
        let providers = watch_sources::providers(&games);
        let shown = self.grid_keys(target, spec).len();
        let f = self.tab_nav(target).grid.filters.clone();

        let tint = |on: bool| -> Hsla {
            if on {
                theme::console_on_focus().into()
            } else {
                theme::text_muted().into()
            }
        };
        let at = items.iter().position(|i| *i == focus).unwrap_or(0);
        let to = |item: Item, then: &[Pad]| -> Vec<Pad> { clicks(items, at, item, then) };
        let kinds: Vec<(SharedString, Option<usize>)> = (0..3).map(|kind| (watch_kind_label(kind), None)).collect();
        let sorts: Vec<(SharedString, Option<usize>)> =
            (0..WATCH_SORT.len()).map(|sort| (watch_sort_label(&spec.source, sort), None)).collect();
        let genre = f.genre.clone().unwrap_or_else(|| any_genre().to_string());
        let provider = f.provider.clone().unwrap_or_else(|| tr!("Any provider").to_string());
        let row = |item: Item, label: String, ic: Icon, value: AnyElement| {
            let on = focus == item;
            kit::row_base(on)
                .on_hover_pads(to(item, &[]))
                .on_pads(to(item, &[Pad::A]))
                .child(div().relative().child(icon(ic, u(20.), tint(on))))
                .child(div().relative().flex_1().min_w_0().truncate().text_size(u(17.)).child(label))
                .child(div().relative().child(value))
        };
        let mut children: Vec<AnyElement> = vec![field];
        let mut places: Vec<(Item, usize)> = vec![(Item::Search, 0)];
        // F-035: YouTube's search has rows of its own, and none of the others.
        for item in items.iter().copied() {
            let Some((name, values, at)) = self.video_search_row(item) else { continue };
            let value = kit::choice_clickable(
                values.get(at).cloned().unwrap_or_default(),
                focus == item,
                at > 0,
                at + 1 < values.len(),
                140.,
                to(item, &[Pad::Left]),
                to(item, &[Pad::Right]),
            );
            places.push((item, children.len()));
            children.push(row(item, name.to_string(), Icon::GridView, value.into_any_element()).into_any_element());
        }
        // Every row below is one `filter_items()` entry, so the panel draws what
        // the chip bar over the covers draws, in the same order.
        if items.contains(&Item::List) {
            let lists: Vec<(SharedString, Option<usize>)> =
                self.watch_lists().iter().map(|list| (list.label().into(), Some(self.console_games(list.source()).len()))).collect();
            places.push((Item::List, children.len()));
            children.push(kit::caption(tr!("List")).into_any_element());
            children.push(
                segments(&lists, f.list, focus == Item::List, |k| to(Item::List, &pointer::along(f.list, k, Pad::Left, Pad::Right)))
                    .into_any_element(),
            );
        }
        if items.contains(&Item::Kind) {
            places.push((Item::Kind, children.len()));
            children.push(kit::caption(kind_name()).into_any_element());
            children.push(
                segments(&kinds, f.kind, focus == Item::Kind, |k| to(Item::Kind, &pointer::along(f.kind, k, Pad::Left, Pad::Right)))
                    .into_any_element(),
            );
        }
        // A catalog tab is browsed by what the provider declares: its catalogs,
        // the orders it can page by (hidden when there is only one) and its own
        // filters. A search carries none of them, so it keeps the field alone.
        let catalog_kind = crate::collection::watch_catalog::feed_kind(&spec.source);
        if let Some(kind) = catalog_kind.filter(|_| items.contains(&Item::Catalog)) {
            let catalogs = self.watch_catalogs_of(kind);
            let source = self.watch_feed_source(kind);
            let chosen = self.watch_feed_catalog(kind);
            let at = catalogs.iter().position(|(id, catalog)| *id == source && catalog.id == chosen).unwrap_or(0);
            let labels: Vec<(SharedString, Option<usize>)> = self.catalog_labels(&catalogs).into_iter().map(|name| (name, None)).collect();
            places.push((Item::Catalog, children.len()));
            children.push(kit::caption(tr!("Catalog")).into_any_element());
            children.push(
                segments(&labels, at, focus == Item::Catalog, |k| to(Item::Catalog, &pointer::along(at, k, Pad::Left, Pad::Right)))
                    .into_any_element(),
            );
            if let Some((_, descriptor)) = self.watch_descriptor(kind) {
                if items.contains(&Item::Sort) {
                    let order = self.watch_feed_sort(kind);
                    let at = descriptor.sorts.iter().position(|sort| *sort == order).unwrap_or(0);
                    let options: Vec<(SharedString, Option<usize>)> =
                        descriptor.sorts.iter().map(|sort| (sort_name(*sort), None)).collect();
                    places.push((Item::Sort, children.len()));
                    children.push(kit::caption(tr!("Sort")).into_any_element());
                    children.push(
                        segments(&options, at, focus == Item::Sort, |k| to(Item::Sort, &pointer::along(at, k, Pad::Left, Pad::Right)))
                            .into_any_element(),
                    );
                }
                for item in items.iter().copied() {
                    let Item::Filter(index) = item else { continue };
                    let Some(filter) = descriptor.filters.get(index) else { continue };
                    let chosen_value = self.watch_feed_filters(kind).into_iter().find(|(id, _)| *id == filter.id).map(|(_, value)| value);
                    // A required filter has no empty state: it always shows one of
                    // its values (the first, when nothing was chosen, which is what
                    // the request sends), and its arrows appear only when there is
                    // more than one to pick.
                    let (at, total) = crate::collection::watch_catalog::filter_steps(filter, chosen_value.as_deref());
                    // Films or series: three words, all on screen, like the Shelf's.
                    if filter.id == heronite_watch::catalog::TYPE_FILTER {
                        let options: Vec<(SharedString, Option<usize>)> = (0..total)
                            .map(|step| {
                                let value = crate::collection::watch_catalog::filter_at(filter, step);
                                (value.map(|value| filter_value(&filter.id, value)).unwrap_or_else(|| tr!("All").into()), None)
                            })
                            .collect();
                        places.push((item, children.len()));
                        children.push(kit::caption(filter_label(&filter.id, &filter.label)).into_any_element());
                        children.push(
                            segments(&options, at, focus == item, |k| to(item, &pointer::along(at, k, Pad::Left, Pad::Right)))
                                .into_any_element(),
                        );
                        continue;
                    }
                    let value = crate::collection::watch_catalog::filter_at(filter, at);
                    let text: SharedString = value.map(|value| filter_value(&filter.id, value)).unwrap_or_else(|| tr!("All").into());
                    let (can_left, can_right) = if filter.required { (total > 1, total > 1) } else { (at > 0, at < filter.values.len()) };
                    let on = focus == Item::Filter(index);
                    let element = row(
                        Item::Filter(index),
                        filter_label(&filter.id, &filter.label).to_string(),
                        Icon::GridView,
                        kit::choice_clickable(
                            text,
                            on,
                            can_left,
                            can_right,
                            140.,
                            to(Item::Filter(index), &[Pad::Left]),
                            to(Item::Filter(index), &[Pad::Right]),
                        )
                        .into_any_element(),
                    )
                    .into_any_element();
                    places.push((item, children.len()));
                    children.push(element);
                }
            }
        } else if catalog_kind.is_none() {
            // Not a catalog tab: the local filters and sorts are the ones to show.
            if items.contains(&Item::Sort) {
                places.push((Item::Sort, children.len()));
                children.push(kit::caption(tr!("Sort")).into_any_element());
                children.push(
                    segments(&sorts, f.sort, focus == Item::Sort, |k| to(Item::Sort, &pointer::along(f.sort, k, Pad::Left, Pad::Right)))
                        .into_any_element(),
                );
            }
            if items.contains(&Item::Genre) && !genres.is_empty() {
                let at = f.genre.as_ref().and_then(|chosen| genres.iter().position(|genre| genre == chosen));
                let on = focus == Item::Genre;
                let element = row(
                    Item::Genre,
                    genre_name().to_string(),
                    Icon::GridView,
                    kit::choice_clickable(
                        genre,
                        on,
                        at.is_some(),
                        at.is_none_or(|i| i + 1 < genres.len()),
                        140.,
                        to(Item::Genre, &[Pad::Left]),
                        to(Item::Genre, &[Pad::Right]),
                    )
                    .into_any_element(),
                )
                .into_any_element();
                places.push((Item::Genre, children.len()));
                children.push(element);
            }
            if items.contains(&Item::Provider) && !providers.is_empty() {
                let at = f.provider.as_ref().and_then(|chosen| providers.iter().position(|provider| provider == chosen));
                let on = focus == Item::Provider;
                let element = row(
                    Item::Provider,
                    tr!("Provider").to_string(),
                    Icon::Storefront,
                    kit::choice_clickable(
                        provider,
                        on,
                        at.is_some(),
                        at.is_none_or(|i| i + 1 < providers.len()),
                        140.,
                        to(Item::Provider, &[Pad::Left]),
                        to(Item::Provider, &[Pad::Right]),
                    )
                    .into_any_element(),
                )
                .into_any_element();
                places.push((Item::Provider, children.len()));
                children.push(element);
            }
        }
        let count = if self.space == Space::Youtube {
            tr!("{shown} of {total} videos", shown, total = games.len()).into()
        } else {
            tr!("{shown} of {total} titles", shown, total = games.len()).into()
        };
        FilterBody { children, places, count }
    }

    /// The catalogs a Watch tab browses, named as the panel names them: a
    /// source's name in front only when more than one source offers catalogs, and
    /// never when the catalog's own name already carries it ("Trending on Simkl"
    /// needs no "Simkl ·" in front).
    fn catalog_labels(&self, catalogs: &[(String, CatalogDescriptor)]) -> Vec<SharedString> {
        let mut sources: Vec<&str> = catalogs.iter().map(|(id, _)| id.as_str()).collect();
        sources.sort_unstable();
        sources.dedup();
        let several = sources.len() > 1;
        catalogs
            .iter()
            .map(|(id, catalog)| {
                let name = catalog_name(id, &catalog.id, &catalog.name);
                let source = self.watch_source_name(id);
                catalog_chip(several, &source, name)
            })
            .collect()
    }

    /// A on a Watch row that has a list: every value at once, the current one
    /// checked, each with how many titles of the tab it would show where that
    /// is one pass over them. The pick applies at once; B closes it unchanged.
    pub(super) fn open_watch_pick(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let (target, spec) = self.filters_target();
        let games = self.watch_tab_games(target, &spec);
        let f = self.tab_nav(target).grid.filters.clone();
        let catalog_kind = crate::collection::watch_catalog::feed_kind(&spec.source);
        let mut counts: Option<Vec<usize>> = None;
        let own = self.video_search_row(item);
        let (title, values, current): (SharedString, Vec<SharedString>, usize) = match item {
            _ if own.is_some() => own.unwrap_or_default(),
            Item::Genre => {
                let genres = watch_sources::genres(&games);
                let mut values: Vec<SharedString> = vec![any_genre().into()];
                values.extend(genres.iter().map(|genre| SharedString::from(genre.clone())));
                counts = Some(
                    std::iter::once(games.len())
                        .chain(genres.iter().map(|genre| games.iter().filter(|game| watch_sources::has_genre(game, genre)).count()))
                        .collect(),
                );
                let current = choice_index(f.genre.as_deref(), &genres);
                (genre_name().into(), values, current)
            }
            Item::Provider => {
                let providers = watch_sources::providers(&games);
                let mut values: Vec<SharedString> = vec![tr!("Any provider").into()];
                values.extend(providers.iter().map(|provider| SharedString::from(provider.clone())));
                counts = Some(
                    std::iter::once(games.len())
                        .chain(providers.iter().map(|provider| games.iter().filter(|game| game.source_label == *provider).count()))
                        .collect(),
                );
                let current = choice_index(f.provider.as_deref(), &providers);
                (tr!("Provider").into(), values, current)
            }
            Item::List => {
                let lists = self.watch_lists();
                counts = Some(lists.iter().map(|list| self.console_games(list.source()).len()).collect());
                (tr!("List").into(), lists.iter().map(|list| list.label().into()).collect(), f.list.min(lists.len() - 1))
            }
            Item::Kind => (kind_name().into(), (0..3).map(watch_kind_label).collect(), f.kind.min(2)),
            Item::Sort => match catalog_kind {
                Some(kind) => {
                    let sorts = self.watch_descriptor(kind).map(|(_, descriptor)| descriptor.sorts).unwrap_or_default();
                    let order = self.watch_feed_sort(kind);
                    let current = sorts.iter().position(|sort| *sort == order).unwrap_or(0);
                    let values: Vec<SharedString> = sorts.iter().map(|sort| sort_name(*sort)).collect();
                    (tr!("Sort").into(), values, current)
                }
                None => {
                    let values: Vec<SharedString> = (0..WATCH_SORT.len()).map(|sort| watch_sort_label(&spec.source, sort)).collect();
                    (tr!("Sort").into(), values, f.sort.min(WATCH_SORT.len() - 1))
                }
            },
            Item::Catalog => {
                let Some(kind) = catalog_kind else { return };
                let catalogs = self.watch_catalogs_of(kind);
                if catalogs.is_empty() {
                    return;
                }
                let (source, chosen) = (self.watch_feed_source(kind), self.watch_feed_catalog(kind));
                let current = catalogs.iter().position(|(id, catalog)| *id == source && catalog.id == chosen).unwrap_or(0);
                let values = self.catalog_labels(&catalogs);
                (tr!("Catalog").into(), values, current)
            }
            Item::Filter(index) => {
                let Some(kind) = catalog_kind else { return };
                let Some((_, descriptor)) = self.watch_descriptor(kind) else { return };
                let Some(filter) = descriptor.filters.get(index).cloned() else { return };
                let chosen = self.watch_feed_filters(kind).into_iter().find(|(id, _)| *id == filter.id).map(|(_, value)| value);
                let mut values: Vec<SharedString> = Vec::new();
                // An optional filter has "All" before its values; a required one
                // has no empty state.
                if !filter.required {
                    values.push(tr!("All").into());
                }
                values.extend(filter.values.iter().map(|value| filter_value(&filter.id, value)));
                let (current, _) = crate::collection::watch_catalog::filter_steps(&filter, chosen.as_deref());
                (filter_label(&filter.id, &filter.label), values, current)
            }
            _ => return,
        };
        let choices: Vec<Choice> = values
            .into_iter()
            .enumerate()
            .map(|(index, label)| Choice { label, count: counts.as_ref().and_then(|counts| counts.get(index).copied()) })
            .collect();
        let picker = cx.new(|_| Picker::new(title, choices, current));
        let sub = cx.subscribe_in(&picker, window, move |this, _, ev: &Picked, _, cx| {
            this.close_console_overlay(cx);
            this.pick_watch_value(item, ev.0, cx);
        });
        self.open_console_overlay(&picker, sub, cx);
    }

    /// The value `index` of the list [`open_watch_pick`](Self::open_watch_pick)
    /// showed for `item`: applied to the tab at once.
    pub(super) fn pick_watch_value(&mut self, item: Item, index: usize, cx: &mut Context<Self>) {
        if self.video_search_pick(item, index) {
            return;
        }
        let (target, spec) = self.filters_target();
        let catalog_kind = crate::collection::watch_catalog::feed_kind(&spec.source);
        match item {
            Item::List | Item::Genre | Item::Provider | Item::Kind => {
                let games = self.watch_tab_games(target, &spec);
                let before = self.tab_nav(target).grid.filters.clone();
                match item {
                    Item::List => self.tab_nav(target).grid.filters.choose_list(index),
                    Item::Genre => self.tab_nav(target).grid.filters.genre = choice_value(index, &watch_sources::genres(&games)),
                    Item::Provider => self.tab_nav(target).grid.filters.provider = choice_value(index, &watch_sources::providers(&games)),
                    _ => self.tab_nav(target).grid.filters.kind = index.min(2),
                }
                if self.tab_nav(target).grid.filters != before {
                    self.keep_grid_filters(target, (before.show, before.favourites));
                    self.console_show_filtered();
                }
            }
            Item::Sort => match catalog_kind {
                Some(kind) => {
                    let Some(order) = self.watch_descriptor(kind).and_then(|(_, descriptor)| descriptor.sorts.get(index).copied()) else {
                        return;
                    };
                    let (source, catalog, filters) =
                        (self.watch_feed_source(kind), self.watch_feed_catalog(kind), self.watch_feed_filters(kind));
                    self.watch_feed_select(kind, source, catalog, order, filters, cx);
                }
                None => {
                    let before = self.tab_nav(target).grid.filters.clone();
                    self.tab_nav(target).grid.filters.sort = index.min(WATCH_SORT.len() - 1);
                    if self.tab_nav(target).grid.filters != before {
                        self.keep_grid_filters(target, (before.show, before.favourites));
                        self.console_show_filtered();
                    }
                }
            },
            Item::Catalog => {
                let Some(kind) = catalog_kind else { return };
                let Some((chosen_source, chosen)) = self.watch_catalogs_of(kind).get(index).cloned() else { return };
                let sort = self.watch_feed_sort(kind);
                let mut kept: Vec<(String, String)> = self
                    .watch_feed_filters(kind)
                    .into_iter()
                    .filter(|(id, _)| chosen.filters.iter().any(|filter| filter.id == *id))
                    .collect();
                // A catalog that cannot be asked without a filter takes its first
                // value, or its chip would browse nothing.
                for filter in &chosen.filters {
                    if filter.required && !kept.iter().any(|(id, _)| *id == filter.id) {
                        if let Some(value) = filter.values.first() {
                            kept.push((filter.id.clone(), value.clone()));
                        }
                    }
                }
                let order = if chosen.sorts.contains(&sort) { sort } else { chosen.sorts.first().copied().unwrap_or_default() };
                self.watch_feed_select(kind, chosen_source, chosen.id, order, kept, cx);
            }
            Item::Filter(filter_index) => {
                let Some(kind) = catalog_kind else { return };
                let Some((_, descriptor)) = self.watch_descriptor(kind) else { return };
                let Some(filter) = descriptor.filters.get(filter_index).cloned() else { return };
                let mut kept: Vec<(String, String)> =
                    self.watch_feed_filters(kind).into_iter().filter(|(id, _)| *id != filter.id).collect();
                if let Some(value) = crate::collection::watch_catalog::filter_at(&filter, index) {
                    kept.push((filter.id.clone(), value.to_owned()));
                }
                let (source, catalog, sort) = (self.watch_feed_source(kind), self.watch_feed_catalog(kind), self.watch_feed_sort(kind));
                self.watch_feed_select(kind, source, catalog, sort, kept, cx);
            }
            _ => {}
        }
    }

    /// The chip bar over a Watch grid: one chip per row of the Filters panel, so
    /// the two cannot disagree. The label says what the chip is, the value what
    /// it is set to — a catalogue tab's are its source's.
    pub(super) fn watch_chips(&mut self) -> Vec<(SharedString, SharedString)> {
        let (target, spec) = self.filters_target();
        let f = self.tab_nav(target).grid.filters.clone();
        let search = self.console.search.clone();
        let catalog_kind = crate::collection::watch_catalog::feed_kind(&spec.source);
        self.filter_items()
            .into_iter()
            .map(|item| match item {
                Item::Search => {
                    let value = if search.is_empty() { SharedString::from("\u{2014}") } else { SharedString::from(search.clone()) };
                    (tr!("Search").into(), value)
                }
                Item::List => (tr!("List").into(), self.watch_list_at(f.list).label().into()),
                Item::Kind => (kind_name().into(), watch_kind_label(f.kind)),
                Item::Sort => match catalog_kind {
                    Some(kind) => (tr!("Sort").into(), sort_name(self.watch_feed_sort(kind))),
                    None => (tr!("Sort").into(), watch_sort_label(&spec.source, f.sort)),
                },
                Item::Genre => (genre_name().into(), f.genre.clone().unwrap_or_else(|| any_genre().to_string()).into()),
                Item::Provider => (tr!("Provider").into(), f.provider.clone().unwrap_or_else(|| tr!("Any provider").to_string()).into()),
                Item::Catalog => {
                    let value = catalog_kind.and_then(|kind| {
                        let catalogs = self.watch_catalogs_of(kind);
                        let (source, chosen) = (self.watch_feed_source(kind), self.watch_feed_catalog(kind));
                        let at = catalogs.iter().position(|(id, catalog)| *id == source && catalog.id == chosen)?;
                        self.catalog_labels(&catalogs).get(at).cloned()
                    });
                    (tr!("Catalog").into(), value.unwrap_or_default())
                }
                Item::Filter(index) => {
                    if let Some((name, values, at)) = self.video_search_row(item) {
                        return (name, values.get(at).cloned().unwrap_or_default());
                    }
                    let chosen = catalog_kind.and_then(|kind| {
                        let (_, descriptor) = self.watch_descriptor(kind)?;
                        let filter = descriptor.filters.get(index)?.clone();
                        let value = self.watch_feed_filters(kind).into_iter().find(|(id, _)| *id == filter.id).map(|(_, value)| value);
                        let (at, _) = crate::collection::watch_catalog::filter_steps(&filter, value.as_deref());
                        let text = crate::collection::watch_catalog::filter_at(&filter, at)
                            .map(|value| filter_value(&filter.id, value))
                            .unwrap_or_else(|| tr!("All").into());
                        Some((filter_label(&filter.id, &filter.label), text))
                    });
                    chosen.unwrap_or_else(|| (tr!("Filter").into(), SharedString::default()))
                }
                // The games' rows: never on a Watch tab.
                Item::Series | Item::Shelf | Item::Show | Item::Favourites | Item::Pick(_) => {
                    (SharedString::default(), SharedString::default())
                }
            })
            .collect()
    }

    /// X on a Watch chip: that row back to its "any", the rest untouched.
    pub(super) fn watch_chip_reset(&mut self, item: Item, cx: &mut Context<Self>) {
        if self.video_search_reset(item) {
            return;
        }
        let (target, spec) = self.filters_target();
        let catalog_kind = crate::collection::watch_catalog::feed_kind(&spec.source);
        let before = self.tab_nav(target).grid.filters.clone();
        match item {
            Item::Search => self.console.search.clear(),
            Item::List => self.tab_nav(target).grid.filters.choose_list(0),
            Item::Kind => self.tab_nav(target).grid.filters.kind = 0,
            Item::Sort => match catalog_kind {
                Some(kind) => {
                    if let Some(order) = self.watch_descriptor(kind).and_then(|(_, descriptor)| descriptor.sorts.first().copied()) {
                        let (source, catalog, filters) =
                            (self.watch_feed_source(kind), self.watch_feed_catalog(kind), self.watch_feed_filters(kind));
                        self.watch_feed_select(kind, source, catalog, order, filters, cx);
                    }
                }
                None => self.tab_nav(target).grid.filters.sort = 0,
            },
            Item::Genre => self.tab_nav(target).grid.filters.genre = None,
            Item::Provider => self.tab_nav(target).grid.filters.provider = None,
            Item::Catalog => {
                if let Some(kind) = catalog_kind {
                    if let Some((source, catalog)) = self.watch_catalogs_of(kind).first().cloned() {
                        let (sort, filters) = (self.watch_feed_sort(kind), self.watch_feed_filters(kind));
                        self.watch_feed_select(kind, source, catalog.id, sort, filters, cx);
                    }
                }
            }
            Item::Filter(index) => {
                if let Some(kind) = catalog_kind {
                    if let Some(filter) = self.watch_descriptor(kind).and_then(|(_, descriptor)| descriptor.filters.get(index).cloned()) {
                        let mut kept: Vec<(String, String)> =
                            self.watch_feed_filters(kind).into_iter().filter(|(id, _)| *id != filter.id).collect();
                        // A required filter keeps a value: its first.
                        if filter.required {
                            if let Some(value) = filter.values.first() {
                                kept.push((filter.id.clone(), value.clone()));
                            }
                        }
                        let (source, catalog, sort) =
                            (self.watch_feed_source(kind), self.watch_feed_catalog(kind), self.watch_feed_sort(kind));
                        self.watch_feed_select(kind, source, catalog, sort, kept, cx);
                    }
                }
            }
            // The games' rows: never on a Watch tab.
            Item::Series | Item::Shelf | Item::Show | Item::Favourites | Item::Pick(_) => {}
        }
        if self.tab_nav(target).grid.filters != before || matches!(item, Item::Search) {
            self.keep_grid_filters(target, (before.show, before.favourites));
            self.console_show_filtered();
        }
    }
}

/// Whether the rows are about videos (F-035): asked by the names below, which have no
/// view at hand.
fn on_videos() -> bool {
    crate::console::themes::active_space() == Space::Youtube
}

/// What the row of [`watch_kind_label`]'s values is called.
fn kind_name() -> &'static str {
    if on_videos() {
        tr!("Show")
    } else {
        tr!("Media type")
    }
}

/// What the row of genres is called: a video's genre is its channel.
fn genre_name() -> &'static str {
    if on_videos() {
        tr!("Channel")
    } else {
        tr!("Genre")
    }
}

fn any_genre() -> &'static str {
    if on_videos() {
        tr!("Any channel")
    } else {
        tr!("Any genre")
    }
}

/// A local Watch order's name. The first keeps the order the titles came in: a
/// feed's own, which is its popularity; My list's, the last added first.
fn watch_sort_label(source: &str, sort: usize) -> SharedString {
    if on_videos() {
        return tr(videos::SORT[sort.min(videos::SORT.len() - 1)]).into();
    }
    match WATCH_SORT.get(sort) {
        Some(label) if sort > 0 => tr(label).into(),
        _ if source == my_list::SOURCE => tr!("Recently added").into(),
        _ => tr(WATCH_SORT[0]).into(),
    }
}

/// A Watch tab's media type: all, films or series.
fn watch_kind_label(kind: usize) -> SharedString {
    if on_videos() {
        return videos::state_label(kind).into();
    }
    match kind {
        1 => tr!("Movies").into(),
        2 => tr!("Series").into(),
        _ => tr!("All").into(),
    }
}

/// A catalog's chip: the ids we know read in the person's language, anything
/// else as the provider named it.
fn catalog_name(source: &str, id: &str, name: &str) -> SharedString {
    match (source, id) {
        ("cinemeta", "top") => tr!("Popular").to_string().into(),
        ("cinemeta", "imdbRating") => tr!("Top rated").to_string().into(),
        ("cinemeta", "year") => tr!("Year").to_string().into(),
        // Simkl's one catalog of series. Its label carries the source's name: the data is
        // Simkl's and its terms ask for the attribution.
        ("simkl", "airing") => tr!("Airing on Simkl").to_string().into(),
        _ => SharedString::from(name.to_owned()),
    }
}

/// A sort's label; a provider picks from the closed set, so these are known.
fn sort_name(sort: CatalogSort) -> SharedString {
    match sort {
        CatalogSort::Popular => tr!("Popular").to_string().into(),
        CatalogSort::Rating => tr!("Top rated").to_string().into(),
        CatalogSort::Newest => tr!("Year").to_string().into(),
        CatalogSort::Title => tr!("Title").to_string().into(),
        CatalogSort::Trending => tr!("Trending").to_string().into(),
        CatalogSort::Airing => tr!("Airing").to_string().into(),
    }
}

/// A filter's label, localized for the ids we know and the provider's own
/// wording otherwise.
fn filter_label(id: &str, label: &str) -> SharedString {
    match id {
        "type" => tr!("Media type").to_string().into(),
        "genre" => tr!("Genre").to_string().into(),
        "year" => tr!("Year").to_string().into(),
        "rating" => tr!("Rating").to_string().into(),
        "length" => tr!("Length").to_string().into(),
        "language" => tr!("Original language").to_string().into(),
        "adult" => tr!("Adult content").to_string().into(),
        "status" => tr!("Status").to_string().into(),
        "network" => tr!("Network").to_string().into(),
        "country" => tr!("Country").to_string().into(),
        "season" => tr!("Season").to_string().into(),
        "format" => tr!("Format").to_string().into(),
        _ => SharedString::from(label.to_owned()),
    }
}

/// A filter's value as the panel says it. Length, adult and status are stored as
/// stable ids (the source maps them to TMDB's numbers), so their words are ours;
/// anything else is the source's own value, as genres always were.
fn filter_value(id: &str, value: &str) -> SharedString {
    match (id, value) {
        ("length", "short") => tr!("Under 90 min").into(),
        ("length", "medium") => tr!("90–120 min").into(),
        ("length", "long") => tr!("Over 120 min").into(),
        ("adult", "hide") => tr!("Hide").into(),
        ("adult", "show") => tr!("Show").into(),
        ("status", "returning") => tr!("Returning").into(),
        ("status", "ended") => tr!("Ended").into(),
        // A show's status, not a download's: the plain word means "aborted"
        // elsewhere in the app.
        ("status", "canceled") => trc!("series", "Canceled").into(),
        // The calendar names a country by its ISO code; a row reads better in
        // capitals than in the file's lower case.
        ("country", code) => SharedString::from(code.to_ascii_uppercase()),
        // AniList's seasons and airing states, in the person's language.
        ("season", "This season") => tr!("This season").into(),
        ("season", "Winter") => tr!("Winter").into(),
        ("season", "Spring") => tr!("Spring").into(),
        ("season", "Summer") => tr!("Summer").into(),
        ("season", "Fall") => tr!("Fall").into(),
        ("status", "Airing") => tr!("Airing").into(),
        ("status", "Finished") => trc!("series", "Finished").into(),
        ("status", "Upcoming") => tr!("Upcoming").into(),
        ("type", "Movie") => tr!("Movies").into(),
        ("type", "Series") => tr!("Series").into(),
        _ => SharedString::from(value.to_owned()),
    }
}

/// Where a chosen value sits among the values a row lists, "any" first: `0` is
/// any, `1` the first value. A name the titles no longer have reads as any.
fn choice_index(chosen: Option<&str>, values: &[String]) -> usize {
    chosen.and_then(|chosen| values.iter().position(|value| value == chosen)).map_or(0, |index| index + 1)
}

/// The value a picker index picks, "any" first: `None` is any, or past the list.
fn choice_value(index: usize, values: &[String]) -> Option<String> {
    index.checked_sub(1).and_then(|index| values.get(index).cloned())
}

/// A catalog's chip: its own name, with the source's in front only when more
/// than one source offers catalogs and the name does not already carry it.
fn catalog_chip(several: bool, source: &str, name: SharedString) -> SharedString {
    if several && !name.contains(source) {
        SharedString::from(format!("{source} · {name}"))
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::{catalog_chip, catalog_name, choice_index, choice_value, filter_label, filter_value};

    use core::prelude::v1::test;

    #[test]
    fn the_panels_fields_are_named_in_the_persons_language() {
        assert_eq!(filter_label("rating", "rating").as_ref(), "Rating");
        assert_eq!(filter_label("length", "length").as_ref(), "Length");
        assert_eq!(filter_label("language", "language").as_ref(), "Original language");
        assert_eq!(filter_label("adult", "adult").as_ref(), "Adult content");
        assert_eq!(filter_label("status", "status").as_ref(), "Status");
        assert_eq!(filter_label("type", "Type").as_ref(), "Media type");
        assert_eq!(filter_value("type", "Movie").as_ref(), "Movies");
        assert_eq!(filter_label("anything", "Anything").as_ref(), "Anything", "a source's unknown field keeps its own name");
    }

    #[test]
    fn a_field_value_is_read_in_words_or_kept_as_the_source_said_it() {
        assert_eq!(filter_value("length", "short").as_ref(), "Under 90 min");
        assert_eq!(filter_value("length", "medium").as_ref(), "90–120 min");
        assert_eq!(filter_value("length", "long").as_ref(), "Over 120 min");
        assert_eq!(filter_value("adult", "show").as_ref(), "Show");
        assert_eq!(filter_value("status", "canceled").as_ref(), "Canceled");
        assert_eq!(filter_value("genre", "Science Fiction").as_ref(), "Science Fiction", "TMDB's own genre names");
        assert_eq!(filter_value("language", "日本語").as_ref(), "日本語", "a language reads in its own words");
        assert_eq!(filter_value("country", "gb").as_ref(), "GB", "a country is written in capitals");
    }

    #[test]
    fn a_simkl_chip_is_named_and_keeps_its_attribution() {
        assert_eq!(catalog_name("simkl", "airing", "Simkl Airing").as_ref(), "Airing on Simkl");
        assert_eq!(catalog_name("tmdb", "discover", "TMDB").as_ref(), "TMDB", "a source's own name is left alone");
        assert_eq!(
            catalog_name("other", "trending", "Trending").as_ref(),
            "Trending",
            "the labels are keyed by source too: another source's `trending` is its own word"
        );
    }

    #[test]
    fn a_choice_list_starts_with_any_and_reads_the_value_back() {
        let values = vec!["Drama".to_string(), "Comedy".to_string()];
        assert_eq!(choice_index(None, &values), 0);
        assert_eq!(choice_index(Some("Comedy"), &values), 2);
        assert_eq!(choice_index(Some("Gone"), &values), 0, "a name the titles no longer have is any");
        assert_eq!(choice_value(0, &values), None, "the first row is any");
        assert_eq!(choice_value(1, &values), Some("Drama".to_string()));
        assert_eq!(choice_value(3, &values), None, "past the list");
    }

    #[test]
    fn a_catalog_names_its_source_only_when_it_has_to() {
        assert_eq!(catalog_chip(true, "TMDB", "Popular".into()).as_ref(), "TMDB · Popular");
        assert_eq!(catalog_chip(true, "TMDB", "Trending on TMDB".into()).as_ref(), "Trending on TMDB", "the name already says it");
        assert_eq!(catalog_chip(false, "TMDB", "Popular".into()).as_ref(), "Popular", "one source needs no name in front");
    }
}
