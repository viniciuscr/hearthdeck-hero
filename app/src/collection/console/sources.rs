use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::categories::Categories;
use heronite_data::console_theme::{ShelfSpec, WorldAxis};
use heronite_data::hltb::WikiCache;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::smart_groups::SmartGroups;
use heronite_data::{CollectionGame, Library};
use heronite_ext::ExtSnapshot;

use super::super::CollectionView;
use super::layouts::DrawnOrder;
use super::worlds;
use crate::console::ext_surface::{ext_shelf_game_keys, ext_shelf_surface};
use crate::console::theme_rows;
use crate::fork::watch::{my_list, videos};
use crate::ui::hui::cached_snapshot;

/// One row of covers.
#[derive(Clone)]
pub(crate) struct Shelf {
    pub title: SharedString,
    /// Keep the ordered membership, including games beyond the theme's display limit.
    pub all: Arc<[SharedString]>,
    pub limit: usize,
    /// What it shows (`ShelfSpec::kind`, `statuses` already split into `status:<id>`).
    pub kind: SharedString,
    pub surface: Option<(String, String)>,
}

impl Shelf {
    pub fn keys(&self) -> &[SharedString] {
        &self.all[..self.limit.min(self.all.len())]
    }

    pub fn total(&self) -> usize {
        self.all.len()
    }

    pub fn cut(&self) -> bool {
        // F-008: a catalogue has more than what is here so far.
        self.total() > self.limit || self.surface.is_some() || self.kind.as_ref() == EVERY
    }
}

/// The shelf's exact representatives before any extra filters, and all their
/// eligible copies for refining the results. Both lists follow the shelf order.
struct ShelfCopies {
    keys: Arc<[SharedString]>,
    shown: Vec<Arc<CollectionGame>>,
    expanded: Vec<Arc<CollectionGame>>,
}

impl ShelfCopies {
    fn new(keys: Arc<[SharedString]>, source: &[Arc<CollectionGame>], eligible: &[&CollectionGame], lib: &Library) -> Self {
        let matches: std::collections::HashSet<_> = eligible.iter().map(|g| g.key.as_str()).collect();
        let by_key: HashMap<_, _> = source.iter().filter(|g| matches.contains(g.key.as_str())).map(|g| (g.key.as_str(), g)).collect();
        let shown: Vec<_> = keys.iter().filter_map(|k| by_key.get(k.as_ref()).copied().cloned()).collect();
        let mut expanded = Vec::new();
        for g in &shown {
            if let Some(group) = lib.copies.get(&g.key) {
                expanded.extend(group.members.iter().filter_map(|k| by_key.get(k.as_str()).copied().cloned()));
            } else {
                expanded.push(g.clone());
            }
        }
        Self { keys, shown, expanded }
    }
}

fn forgotten(g: &CollectionGame, now: i64) -> bool {
    g.installed && g.last_played.as_deref().and_then(day_number).is_none_or(|d| now - d > 90)
}

pub(super) fn by_last_played(mut v: Vec<&CollectionGame>) -> Vec<&CollectionGame> {
    v.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| heronite_data::organize::title_order(a, b)));
    v
}

pub(super) fn by_title(mut v: Vec<&CollectionGame>) -> Vec<&CollectionGame> {
    v.sort_by(|a, b| heronite_data::organize::title_order(a, b));
    v
}

pub(super) fn keys(v: Vec<&CollectionGame>) -> Vec<SharedString> {
    v.into_iter().map(|g| SharedString::from(g.key.clone())).collect()
}

/// The status of `id` by its slug or id (`plan-to-play`, `beaten`...).
fn status_is(lib: &Library, g: &CollectionGame, slug: &str) -> bool {
    g.status_id == slug || lib.statuses.iter().any(|s| s.id == g.status_id && s.slug == slug)
}

/// The name of the status `value` (its slug or id) in the library.
fn status_name(lib: &Library, value: &str) -> String {
    lib.statuses
        .iter()
        .find(|s| s.id == value || s.slug == value)
        .map_or_else(|| value.to_string(), |s| heronite_data::status::status_label(&s.name).to_string())
}

/// A day number for "YYYY-MM-DD..." (enough to compare ages).
fn day_number(date: &str) -> Option<i64> {
    let d = chrono::NaiveDate::parse_from_str(date.get(..10)?, "%Y-%m-%d").ok()?;
    Some(i64::from(d.num_days_from_ce()))
}

use chrono::Datelike as _;
use heronite_i18n::tr;

/// Today, as a [`day_number`].
fn today() -> i64 {
    i64::from(chrono::Local::now().date_naive().num_days_from_ce())
}

pub(super) fn daily_rank(key: &str, day: u64) -> u64 {
    fxhash(key) ^ day.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

fn console_view(lib: &Library, group_copies: bool) -> Vec<Arc<CollectionGame>> {
    if group_copies {
        lib.copies.with_latest_play(&lib.games)
    } else {
        lib.games.clone()
    }
}

struct Inputs {
    lib: Arc<Library>,
    extras: Arc<GameExtras>,
    wiki: Arc<WikiCache>,
    categories: Categories,
    /// The smart categories' rules (their games follow from them).
    smart: SmartGroups,
    epoch: u64,
    /// What the extensions published: the shelves read only its lists
    /// (and which extensions run).
    ext: Arc<ExtSnapshot>,
    day: i64,
    /// "Group copies of a game" (one cover per game, as on the desktop).
    group_copies: bool,
    /// The Watch tabs' feeds: a search can change them and not the library
    /// (Fork-Seam: F-025).
    feeds: u64,
    world: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    /// A row of games, with its ordering and built-in count.
    Shelf,
    /// Every copy that passes the same rule, to refine an already selected game.
    Candidates,
}

/// The games and shelves of each source seen lately, for [`Inputs`].
#[derive(Default)]
pub(super) struct SourceCache {
    built_from: Option<Inputs>,
    /// The library as the console's lists see it ([`console_view`]).
    view: Option<Arc<Vec<Arc<CollectionGame>>>>,
    games: HashMap<String, Arc<Vec<Arc<CollectionGame>>>>,
    shelves: HashMap<(Option<usize>, String), Arc<Vec<Shelf>>>,
    /// The order each shelf of the library was drawn in, by space, source and
    /// kind. Kept across the rebuilds a reload causes: a page landing appends
    /// to a row and never re-sorts what the person is scrolling
    /// ([`DrawnOrder`]). (Fork-Seam: F-024)
    shelf_orders: HashMap<String, DrawnOrder>,
    values: HashMap<String, Arc<Vec<String>>>,
    /// F-008: what was watched to its end in Watch, as `kind:id`.
    finished: Option<Arc<HashSet<String>>>,
    /// Only the currently open computed shelf needs a copy lookup.
    copies: Option<ShelfCopies>,
    worlds: HashMap<(WorldAxis, String), Arc<Vec<worlds::Group>>>,
}

impl super::ConsoleUi {
    pub(in crate::collection) fn clear_sources(&self) {
        self.sources.borrow_mut().clear();
    }
}

impl SourceCache {
    fn clear(&mut self) {
        self.built_from = None;
        self.view = None;
        self.games.clear();
        self.shelves.clear();
        self.values.clear();
        self.finished = None;
        self.copies = None;
        self.worlds.clear();
    }

    fn check(&mut self, view: &CollectionView, lib: &Arc<Library>) {
        let (epoch, day, ext) = (crate::console::look::epoch(), today(), cached_snapshot());
        let same = self.built_from.as_ref().is_some_and(|b| {
            Arc::ptr_eq(&b.lib, lib)
                && Arc::ptr_eq(&b.extras, &view.game_extras)
                && Arc::ptr_eq(&b.wiki, &view.wiki)
                && b.epoch == epoch
                && same_lists(&b.ext, &ext)
                && b.day == day
                && b.categories == view.categories
                && b.smart == view.smart_groups
                && b.group_copies == view.ui.group_copies
                && b.feeds == view.watch.catalog.revision()
                && b.world.as_deref() == view.console.worlds.source()
        });
        if !same {
            self.clear();
            self.built_from = Some(Inputs {
                lib: lib.clone(),
                extras: view.game_extras.clone(),
                wiki: view.wiki.clone(),
                categories: view.categories.clone(),
                smart: view.smart_groups.clone(),
                epoch,
                ext,
                day,
                group_copies: view.ui.group_copies,
                feeds: view.watch.catalog.revision(),
                world: view.console.worlds.source().map(str::to_owned),
            });
        }
    }
}

/// `a` and `b` publish the same lists for the same extensions. The lists'
/// map is shared between snapshots and copied by any change to it while a
/// snapshot (the cache's own) still holds it, so the same map is the same lists.
fn same_lists(a: &Arc<ExtSnapshot>, b: &Arc<ExtSnapshot>) -> bool {
    Arc::ptr_eq(a, b) || (Arc::ptr_eq(&a.game_lists, &b.game_lists) && a.installed_ids == b.installed_ids)
}

impl CollectionView {
    pub(in crate::collection) fn organize(&self) -> Organize<'_> {
        Organize {
            extras: Some(&self.game_extras),
            ratings: self.facts.ratings(),
            categories: Some(&self.categories),
            ..Default::default()
        }
    }

    /// `g` is in the smart category `id`.
    fn in_smart(&self, id: &str, g: &CollectionGame) -> bool {
        self.smart_groups.get(id).is_some_and(|s| self.group_members(s).contains(&g.key))
    }

    /// The name of a status key, or of a whole `smart:<id>` kind.
    fn shelf_name(&self, lib: &Library, value: &str) -> String {
        match value.strip_prefix("smart:") {
            Some(id) => self.smart_groups.get(id).map_or_else(|| id.to_owned(), |g| g.name.clone()),
            None => status_name(lib, value),
        }
    }

    pub(super) fn source_label(&self, lib: &Library, source: &str) -> String {
        match source {
            "not-installed" => heronite_i18n::tr!("Not installed").into(),
            "pc" => heronite_i18n::tr!("PC games").into(),
            "emulated" => heronite_i18n::tr!("Emulated games").into(),
            "recent" => heronite_i18n::tr!("Recently played").into(),
            _ => theme_rows::kind_label(source, |v| self.shelf_name(lib, v)),
        }
    }

    /// Whether `g` belongs to a tab's `source` (see `TabSpec::source`).
    pub(super) fn console_in_source(&self, lib: &Library, g: &CollectionGame, source: &str) -> bool {
        // F-035: what the YouTube space's tabs show.
        if let Some(here) = self.is_youtube().then(|| videos::in_source(g, source)).flatten() {
            return here && !self.only_video_found(g);
        }
        let (kind, value) = source.split_once(':').unwrap_or((source, ""));
        match kind {
            "installed" => g.installed,
            "not-installed" => !g.installed,
            "favourites" => g.favourite,
            "recent" => g.last_played.is_some(),
            "pc" => !self.game_extras.systems.contains_key(&g.key),
            "emulated" => self.game_extras.systems.contains_key(&g.key),
            "status" => status_is(lib, g, value),
            "category" => self.categories.contains(value, &g.runner, &g.app_name),
            // The Anime feed holds series and films alike (Fork-Seam: F-025):
            // its titles keep their own kind, so only the feed decides.
            "type" => {
                (value == "anime" || crate::fork::watch::sources::kind(g) == value)
                    && self.watch.catalog.visible(value, crate::fork::watch::sources::id(g))
            }
            "genre" => crate::fork::watch::sources::has_genre(g, value),
            "smart" => self.in_smart(value, g),
            "store" => g.source_label == value,
            "platform" => self.organize().platform(g) == value,
            // The games an extension published for `ext:<id>.<name>`.
            "ext" => ext_shelf_game_keys(source).contains(&g.key),
            _ => true,
        }
    }

    pub(super) fn console_games(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.cached_games(source).to_vec()
    }

    fn cached_games(&self, source: &str) -> Arc<Vec<Arc<CollectionGame>>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        // F-035: a search is not kept: it changes without the library.
        if self.is_youtube() && source == videos::SEARCH {
            return Arc::new(self.videos_found());
        }
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(games) = cache.games.get(source) {
                return games.clone();
            }
        }
        let games = Arc::new(self.collapse_copies(lib, self.source_copies(lib, source)));
        self.console.sources.borrow_mut().games.insert(source.to_string(), games.clone());
        games
    }

    pub(in crate::collection::console) fn console_copies(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        self.lib.as_ref().map(|lib| self.source_copies(lib, source)).unwrap_or_default()
    }

    /// Computed shelves (the daily pick, recent games, extension lists) have
    /// their own order and limits. Refetch from the cache after library changes.
    pub(super) fn grid_copies(
        &self,
        tab: usize,
        source: &str,
        filters: &super::layouts::Filters,
        expand: bool,
    ) -> Vec<Arc<CollectionGame>> {
        let Some((kind, _)) = &filters.shelf else { return self.console_copies(source) };
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let shelves = self.cached_shelves(tab, source);
        let Some(shelf) = shelves.iter().find(|s| s.kind == *kind) else { return Vec::new() };
        if !self.ui.group_copies || lib.copies.is_empty() {
            return shelf.all.iter().filter_map(|key| lib.get(key).cloned()).collect();
        }
        if !self.console.sources.borrow().copies.as_ref().is_some_and(|c| Arc::ptr_eq(&c.keys, &shelf.all)) {
            // Apply the row's predicate to each copy before grouping. An
            // uninstalled copy, for example, cannot be "Installed and forgotten".
            let source = self.source_copies(lib, source);
            let games: Vec<_> = source.iter().map(Arc::as_ref).collect();
            let eligible = self.shelf_games(lib, &games, kind, Selection::Candidates);
            let copies = ShelfCopies::new(shelf.all.clone(), &source, &eligible, lib);
            self.console.sources.borrow_mut().copies = Some(copies);
        }
        let cache = self.console.sources.borrow();
        let copies = cache.copies.as_ref().expect("built above");
        if expand {
            copies.expanded.clone()
        } else {
            copies.shown.clone()
        }
    }

    pub(super) fn world_groups(&self, source: &str, axis: WorldAxis) -> Arc<Vec<worlds::Group>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let key = (axis, source.to_owned());
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(groups) = cache.worlds.get(&key) {
                return groups.clone();
            }
        }
        // The same cache as the shelves. Entering or leaving a world
        // invalidates both before reading the next set of games.
        let groups = Arc::new(worlds::groups(axis, &self.source_copies(lib, source), lib, &self.organize(), self.ui.group_copies, |k| {
            self.art.has_stage(k)
        }));
        self.console.sources.borrow_mut().worlds.insert(key, groups.clone());
        groups
    }

    fn source_copies(&self, lib: &Arc<Library>, source: &str) -> Vec<Arc<CollectionGame>> {
        self.copies_in(lib, source, self.console.worlds.source())
    }

    /// The screen saver's source is a user preference for the whole library.
    pub(super) fn idle_games(&self, source: &str) -> Vec<Arc<CollectionGame>> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        self.collapse_copies(lib, self.copies_in(lib, source, None))
    }

    fn copies_in(&self, lib: &Arc<Library>, source: &str, world: Option<&str>) -> Vec<Arc<CollectionGame>> {
        if self.is_youtube() && source == videos::SEARCH {
            return self.videos_found();
        }
        let view = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.view.get_or_insert_with(|| Arc::new(console_view(lib, self.ui.group_copies))).clone()
        };
        // Fork-Seam: F-008 — My list is the person's file against this library,
        // in the file's order, whatever can play it. The other tabs leave out
        // what nothing here plays when Settings says so.
        if self.space == crate::collection::Space::Watch && my_list::is_source(source) {
            return my_list::titles(source, &self.watch.personal, &view, |game| self.watch_finished_title(game));
        }
        let hide = self.space == crate::collection::Space::Watch && heronite_watch::settings::kept(&self.app_paths).hide_placeholders;
        view.iter()
            .filter(|g| self.console_in_source(lib, g, source) && world.is_none_or(|s| self.console_in_source(lib, g, s)))
            .filter(|g| !(hide && crate::fork::watch::sources::dimmed(g)))
            .cloned()
            .collect()
    }

    pub(in crate::collection::console) fn console_last_played(&self, g: &CollectionGame) -> Option<String> {
        match self.lib.as_ref().filter(|_| self.ui.group_copies) {
            Some(lib) if lib.copies.get(&g.key).is_some() => {
                lib.copies_of(&g.key).into_iter().filter_map(|c| c.last_played.as_deref()).max().map(str::to_owned)
            }
            _ => g.last_played.clone(),
        }
    }

    /// How many copies the game `key` has while they are grouped (1 alone).
    pub(in crate::collection::console) fn console_copy_count(&self, key: &str) -> usize {
        match self.lib.as_ref().filter(|_| self.ui.group_copies) {
            Some(lib) => lib.copies.get(key).map_or(1, |g| g.members.len()),
            None => 1,
        }
    }

    pub(in crate::collection::console) fn collapse_copies<G: std::borrow::Borrow<CollectionGame>>(
        &self,
        lib: &Library,
        games: Vec<G>,
    ) -> Vec<G> {
        if self.ui.group_copies {
            lib.copies.collapse(games)
        } else {
            games
        }
    }

    /// [`Self::collapse_copies`] for a list of keys, in their order.
    pub(in crate::collection::console) fn collapse_keys(&self, lib: &Library, keys: Vec<SharedString>) -> Vec<SharedString> {
        if !self.ui.group_copies {
            return keys;
        }
        let games: Vec<&CollectionGame> = keys.iter().filter_map(|k| lib.get(k).map(|g| g.as_ref())).collect();
        let kept: std::collections::HashSet<String> = lib.copies.collapse(games).into_iter().map(|g| g.key.clone()).collect();
        keys.into_iter().filter(|k| kept.contains(k.as_ref())).collect()
    }

    pub(super) fn cached_values(&self, key: String, build: impl FnOnce() -> Vec<String>) -> Arc<Vec<String>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            if let Some(values) = cache.values.get(&key) {
                return values.clone();
            }
        }
        // Not borrowed while it builds: `build` reads the sources' games.
        let values = Arc::new(build());
        self.console.sources.borrow_mut().values.insert(key, values.clone());
        values
    }

    /// The theme's shelves over `source`, empty ones left out.
    pub(super) fn console_shelves(&self, tab: usize, source: &str) -> Vec<Shelf> {
        self.cached_shelves(tab, source).to_vec()
    }

    fn cached_shelves(&self, tab: usize, source: &str) -> Arc<Vec<Shelf>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let theme = crate::console::look::theme();
        if self.is_youtube() && source == videos::SEARCH {
            return Arc::new(self.build_shelves(lib, source, theme.shelves_for(tab)));
        }
        // Two tabs can show the same games in different rows. Only tabs
        // inheriting the shared rows can reuse the same cache entry.
        let custom = theme.tabs.get(tab).and_then(|t| t.shelves.as_ref()).map(|_| tab);
        let key = (custom, source.to_owned());
        let cached = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.shelves.get(&key).cloned()
        };
        if let Some(shelves) = cached {
            return shelves;
        }
        let shelves = Arc::new(self.build_shelves(lib, source, theme.shelves_for(tab)));
        self.console.sources.borrow_mut().shelves.insert(key, shelves.clone());
        shelves
    }

    fn build_shelves(&self, lib: &Arc<Library>, source: &str, rows: &[ShelfSpec]) -> Vec<Shelf> {
        // My list is not a theme shelf: in a layout of rows it is a row per
        // list, and an empty one hides.
        // Only the Watch space has one; a Games theme cannot reach it.
        if source == "shelf" {
            return if self.space == crate::collection::Space::Watch { self.personal_shelves() } else { Vec::new() };
        }
        let theme = crate::console::look::theme();
        let games = self.source_copies(lib, source);
        let games: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        let limit = if theme.shelf_limit == 0 { usize::MAX } else { theme.shelf_limit as usize };
        let org = self.organize();
        // `statuses` stands for one shelf per status of the library, in its order;
        // `systems` for one per emulated system of the games shown, by name.
        let specs: Vec<ShelfSpec> = rows
            .iter()
            .filter(|s| s.on && !self.ext_shelf_hidden(&s.kind))
            .flat_map(|s| {
                if s.kind == "statuses" {
                    lib.statuses.iter().map(|st| ShelfSpec::new(&format!("status:{}", st.id), true)).collect()
                } else if s.kind == "systems" {
                    system_shelves(org.systems_of(&games), rows)
                } else if s.kind == videos::CHANNELS {
                    videos::channel_shelves(&games, rows)
                } else {
                    vec![s.clone()]
                }
            })
            .collect();
        let shelves: Vec<Shelf> = specs
            .iter()
            .filter_map(|spec| {
                let keys = self.drawn_shelf(source, &spec.kind, keys(self.shelf_games(lib, &games, &spec.kind, Selection::Shelf)));
                (!keys.is_empty()).then(|| Shelf {
                    title: theme_rows::shelf_title(self.space, spec, |v| self.shelf_name(lib, v)).into(),
                    all: keys.into(),
                    limit,
                    kind: spec.kind.clone().into(),
                    surface: ext_shelf_surface(&spec.kind),
                })
            })
            .collect();
        // In Watch the first page is the rails Settings lists, not a theme's
        // shelves: a theme can neither add to them nor reorder what the person
        // turned on. `validate(Watch)` has already emptied the theme's.
        if source == "all" && self.space == crate::collection::Space::Watch {
            return self.watch_home_rails(&games);
        }
        // Movies, Series and Anime as rows are the home's, with that page's titles
        // alone, and then all of them.
        if self.space == crate::collection::Space::Watch && source.starts_with("type:") {
            let own = self.page_titles(lib, source);
            let mut rows = self.watch_home_rails(&own.iter().map(|game| game.as_ref()).collect::<Vec<_>>());
            let mut all = shelf(EVERY.to_owned(), tr!("All titles").to_owned(), games);
            all.all = self.drawn_shelf(source, EVERY, all.all.to_vec()).into();
            all.limit = my_list::ROW;
            rows.extend((!all.all.is_empty()).then_some(all));
            return rows;
        }
        shelves
    }

    /// The order shelf `kind` of `source` draws in: append-only while the
    /// library reloads, so a catalogue page landing never re-sorts a row the
    /// person is scrolling. The sort applies in full when it changes a kept
    /// title's place (something was played) or the view is new.
    fn drawn_shelf(&self, source: &str, kind: &str, fresh: Vec<SharedString>) -> Vec<SharedString> {
        let mut cache = self.console.sources.borrow_mut();
        let key = format!("{:?}|{source}|{kind}", self.space);
        cache.shelf_orders.entry(key).or_default().arrange(self.space, fresh)
    }

    /// The Watch space's first page, in the settings' order: Continue watching
    /// (`continue:<provider>`, one rail whatever provider the id names), the
    /// person's list, or a collection a source declared. A rail with nothing in it is not drawn, and
    /// an id this build does not have is skipped.
    fn watch_home_rails(&self, all: &[&CollectionGame]) -> Vec<Shelf> {
        let mut started = Some(self.watch_started(all));
        let wanted = heronite_watch::settings::read(&self.app_paths).home_rails;
        let marked: Vec<(&str, &str)> =
            all.iter().filter_map(|game| Some((crate::fork::watch::sources::rail_marker(game)?, game.key.as_str()))).collect();
        let mut shelves = Vec::new();
        for id in &wanted {
            if id.starts_with("continue:") {
                // Where a title was watched is not a list of its own: the first of
                // these ids draws the rail, and another adds nothing.
                shelves.extend(started.take().and_then(continue_rail));
                continue;
            }
            if id == my_list::LIST_RAIL {
                shelves.extend(self.list_row(all));
                continue;
            }
            if let Some((_, descriptor)) = self.watch.collections.iter().find(|(_, rail)| rail.id == *id) {
                if let Some(rail) = collection_shelf(descriptor, marked.iter().copied()) {
                    shelves.push(rail);
                }
            }
        }
        // The extensions' own shelves, after the person's rails: what they
        // publish for console mode and this library has. Settings → Extensions
        // keeps the per-shelf off switch (`ext_shelf_hidden`), and a shelf with
        // no title here takes no room.
        shelves.extend(self.ext_watch_shelves(all));
        shelves
    }

    /// Fork-Seam: F-008 — what a layout with a main row of its own puts there on
    /// the Watch home: the first of the page's rows (Continue watching, unless
    /// Settings says otherwise), in its order. `None` on every other tab, whose
    /// main row is the layout's: the last played, which here would be a history of
    /// what was finished.
    pub(super) fn home_lead(&self, source: &str) -> Option<Vec<SharedString>> {
        // F-035: a tab of videos other than the first goes the newest first.
        if self.is_youtube() && !leads(self.space, source) {
            return Some(self.video_keys(source, false));
        }
        leads(self.space, source).then(|| self.page_shelves(source).first().map(|shelf| shelf.keys().to_vec()).unwrap_or_default())
    }

    /// `lead` and, on a catalogue page and on YouTube's, the titles of the rows under it:
    /// for a layout that draws one row and would show the film left half-way and nothing else.
    pub(super) fn whole_page(&self, source: &str, mut lead: Vec<SharedString>) -> Vec<SharedString> {
        if (source.starts_with("type:") || self.is_youtube()) && leads(self.space, source) {
            let mut seen: std::collections::HashSet<SharedString> = lead.iter().cloned().collect();
            let rest = self.shelves_under_lead(self.console.tab, source).into_iter().flat_map(|shelf| shelf.keys().to_vec());
            lead.extend(rest.filter(|key| seen.insert(key.clone())));
        }
        lead
    }

    /// The name of the row [`Self::home_lead`] hands over, and how many it holds:
    /// the layout draws the covers, so it has to say which row they are.
    pub(super) fn home_lead_title(&self, source: &str) -> Option<(SharedString, usize)> {
        let shelves = leads(self.space, source).then(|| self.page_shelves(source))?;
        shelves.first().map(|shelf| (shelf.title.clone(), shelf.total()))
    }

    /// Whether the home's Continue watching row holds the title.
    pub(super) fn in_continue_watching(&self, key: &str) -> bool {
        leads(self.space, "all")
            && self
                .page_shelves("all")
                .iter()
                .any(|shelf| shelf.kind.as_ref() == CONTINUE && shelf.keys().iter().any(|kept| kept.as_ref() == key))
    }

    /// The library's titles that belong on a Watch page, for what the person watches
    /// and keeps: a page of one type browses a catalogue a part at a time, and a film
    /// left half-way is not on it until its part is loaded.
    fn page_titles(&self, lib: &Arc<Library>, source: &str) -> Vec<Arc<CollectionGame>> {
        use crate::fork::watch::sources::{id, kind};
        let Some(page) = source.strip_prefix("type:") else { return self.source_copies(lib, source) };
        let mut titles = self.source_copies(lib, "all");
        titles.retain(|game| {
            // Anime is not a kind of its own: an anime database's id says so, or its feed.
            let anime = heronite_watch::types::AnimeIds::of_id(id(game)).is_some();
            match page {
                "anime" => anime || self.watch.catalog.visible(page, id(game)),
                _ => !anime && kind(game) == page,
            }
        });
        titles
    }

    /// The carousel's pills in Watch: of `source`'s titles, what Continue watching
    /// lists (`started`, whether or not the home shows that row) or the favourites.
    pub(super) fn watch_carousel(&self, source: &str, started: bool) -> Vec<SharedString> {
        let Some(lib) = self.lib.as_ref() else { return Vec::new() };
        let games = self.page_titles(lib, source);
        let here: std::collections::HashSet<&str> = games.iter().map(|game| game.key.as_str()).collect();
        if started {
            let all: Vec<&CollectionGame> = self.lib.iter().flat_map(|lib| lib.games.iter()).map(|game| &**game).collect();
            let rail = continue_rail(self.watch_started(&all));
            return rail.map_or_else(Vec::new, |rail| rail.keys().iter().filter(|key| here.contains(&***key)).cloned().collect());
        }
        let favourites = self.console_games(my_list::List::Favourites.source());
        favourites.iter().filter(|game| here.contains(game.key.as_str())).map(|game| game.key.clone().into()).collect()
    }

    /// The rows of the tab on screen: [`Self::home_lead`] and its like are only
    /// asked for it.
    fn page_shelves(&self, source: &str) -> Arc<Vec<Shelf>> {
        self.cached_shelves(self.console.tab, source)
    }

    /// The rows under a layout's main row: the one it already shows is left out.
    pub(super) fn shelves_under_lead(&self, tab: usize, source: &str) -> Vec<Shelf> {
        self.cached_shelves(tab, source).iter().skip(usize::from(leads(self.space, source))).cloned().collect()
    }

    /// "From your list": the watchlist's titles still to start, the last added
    /// first, cut to a short row whose last tile opens My list. A theme without
    /// that tab has nowhere to send the rest, so its row holds them all.
    /// Only what `all`, the page's titles, holds.
    fn list_row(&self, all: &[&CollectionGame]) -> Option<Shelf> {
        let source = my_list::List::Watchlist.source();
        let games = self.console_games(source);
        let here: std::collections::HashSet<&str> = all.iter().map(|game| game.key.as_str()).collect();
        let offered = games.iter().filter(|game| my_list::to_start(game) && here.contains(game.key.as_str()));
        let keys: Vec<SharedString> = offered.map(|game| SharedString::from(game.key.clone())).collect();
        let has_tab = crate::console::look::theme().tabs.iter().any(|tab| tab.source == my_list::SOURCE);
        let limit = if has_tab { my_list::ROW } else { usize::MAX };
        (!keys.is_empty()).then(|| Shelf {
            title: tr!("From your list").into(),
            all: keys.into(),
            limit,
            kind: source.into(),
            surface: None,
        })
    }

    /// The titles Continue watching lists, the last played first, each with when:
    /// started, with something left to play. An anime season watched to its end
    /// gives its place, and its time, to the show's next one.
    fn watch_started<'a>(&self, all: &[&'a CollectionGame]) -> Vec<(&'a str, &'a CollectionGame)> {
        use crate::fork::watch::sources::id;
        let played: Vec<&CollectionGame> = all.iter().copied().filter(|game| game.last_played.is_some()).collect();
        let titles: Vec<_> = played.iter().map(|game| heronite_watch::library::title_of_game(game)).collect();
        let listed = heronite_watch::continuing::continuing(&self.app_paths, &titles);
        let when: HashMap<&str, &str> = played.iter().map(|game| (id(game), game.last_played.as_deref().unwrap_or_default())).collect();
        let mut started: Vec<(&str, &CollectionGame)> =
            all.iter().filter_map(|game| Some((when.get(listed.get(id(game))?.as_str()).copied().unwrap_or_default(), *game))).collect();
        started.sort_by(|a, b| b.0.cmp(a.0).then_with(|| heronite_data::organize::title_order(a.1, b.1)));
        started
    }

    /// Whether a Watch title was watched to its end: a film, or every episode of a
    /// series that is out.
    pub(super) fn watch_finished_title(&self, game: &CollectionGame) -> bool {
        use crate::fork::watch::sources::{id, is_series, kind, watch_state, WatchState};
        if self.is_youtube() {
            return videos::is_watched(game);
        }
        let Some(lib) = self.lib.as_ref().filter(|_| self.space == crate::collection::Space::Watch) else { return false };
        let name = |kind: &str, id: &str| format!("{kind}:{id}");
        let known = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.finished.clone()
        };
        let finished = known.unwrap_or_else(|| {
            let (series, films): (Vec<_>, Vec<_>) = lib.games.iter().partition(|game| is_series(game));
            let started = series.iter().filter(|game| game.last_played.is_some());
            let titles: Vec<_> = started.map(|game| heronite_watch::library::title_of_game(game)).collect();
            let over = heronite_watch::continuing::finished(&self.app_paths, &titles);
            let films = films.iter().filter(|game| watch_state(game) == WatchState::Watched).map(|game| name(kind(game), id(game)));
            let finished: HashSet<String> = over.iter().map(|id| name("series", id)).chain(films).collect();
            let finished = Arc::new(finished);
            self.console.sources.borrow_mut().finished = Some(finished.clone());
            finished
        });
        finished.contains(&name(kind(game), id(game)))
    }

    /// The extension shelves the Watch home draws: a theme's own, in its order,
    /// then the rest the extensions publish, each with the titles this library
    /// has and the surface its last tile opens. A shelf switched off in
    /// Settings → Extensions, or with no title here, takes no room.
    fn ext_watch_shelves(&self, all: &[&CollectionGame]) -> Vec<Shelf> {
        // `ext:<id>.<shelf>` → the name its extension gave it.
        let published = crate::console::ext_surface::ext_console_shelves();
        let label_of = |kind: &str| published.iter().find(|(id, _)| id == kind).map(|(_, label)| label.clone());
        // The theme's own order first (the one shelf kind a Watch theme may
        // declare), then whatever else the extensions publish.
        let mut kinds: Vec<(String, String)> = crate::console::look::theme()
            .shelves
            .iter()
            .filter(|shelf| shelf.on)
            .filter(|shelf| heronite_data::console_theme::parse_ext_ref(&shelf.kind).is_some())
            .map(|shelf| (shelf.kind.clone(), shelf.title.clone()))
            .collect();
        kinds.extend(published.iter().cloned());
        let by_key: HashMap<&str, &CollectionGame> = all.iter().map(|game| (game.key.as_str(), *game)).collect();
        let mut out: Vec<Shelf> = Vec::new();
        for (kind, title) in kinds {
            if out.iter().any(|shelf| shelf.kind.as_ref() == kind.as_str()) || self.ext_shelf_hidden(&kind) {
                continue;
            }
            let keys: Vec<SharedString> =
                published_keys(&crate::console::ext_surface::ext_shelf_game_keys(&kind), |key| by_key.contains_key(key))
                    .into_iter()
                    .map(SharedString::from)
                    .collect();
            if keys.is_empty() {
                continue;
            }
            // The theme's title wins when it wrote one; else the extension's.
            let title = Some(title).filter(|title| !title.is_empty()).or_else(|| label_of(&kind)).unwrap_or_default();
            out.push(Shelf {
                title: SharedString::from(title),
                all: keys.into(),
                limit: usize::MAX,
                kind: SharedString::from(kind.clone()),
                surface: crate::console::ext_surface::ext_shelf_surface(&kind),
            });
        }
        out
    }

    /// My list in a layout of rows: one per list, the empty ones left out.
    fn personal_shelves(&self) -> Vec<Shelf> {
        self.watch_lists()
            .into_iter()
            .map(|list| {
                let games = self.console_games(list.source());
                shelf(list.source().to_owned(), list.label().to_owned(), games.iter().map(|game| game.as_ref()).collect())
            })
            .filter(|shelf| !shelf.all.is_empty())
            .collect()
    }

    /// Drops every cached rail and My list's titles, so a toggle or a new
    /// progress record shows at once.
    pub(crate) fn forget_watch_shelves(&mut self) {
        let mut cache = self.console.sources.borrow_mut();
        cache.shelves.clear();
        cache.finished = None;
        cache.games.retain(|source, _| !my_list::is_source(source));
    }

    /// `kind` is an extension's shelf the user switched off (Settings → Extensions).
    fn ext_shelf_hidden(&self, kind: &str) -> bool {
        let Some((ext_id, shelf_id)) = heronite_data::console_theme::parse_ext_ref(kind) else { return false };
        let (slot, key) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::ConsoleShelf, ext_id, shelf_id);
        self.ui.ext_slots.get(slot).is_some_and(|p| p.hidden.contains(&key))
    }

    fn shelf_games<'a>(&self, lib: &Library, games: &[&'a CollectionGame], kind: &str, selection: Selection) -> Vec<&'a CollectionGame> {
        let (k, value) = kind.split_once(':').unwrap_or((kind, ""));
        // F-035: the YouTube space's shelves.
        if let Some(videos) = self.is_youtube().then(|| videos::of_shelf(games, kind)).flatten() {
            return videos;
        }
        // A game with copies once, whichever of its copies the shelf picks.
        let collapse = |v| if selection == Selection::Shelf { self.collapse_copies(lib, v) } else { v };
        let limit = |n| if selection == Selection::Shelf { n } else { usize::MAX };
        let pick = |f: &dyn Fn(&CollectionGame) -> bool| collapse(games.iter().copied().filter(|g| f(g)).collect());
        match k {
            "recent" => {
                let mut v = by_last_played(pick(&|g| g.last_played.is_some()));
                v.truncate(limit(20));
                v
            }
            "favourites" => by_last_played(pick(&|g| g.favourite)),
            "installed" => by_last_played(pick(&|g| g.installed)),
            "added" => {
                let org = self.organize();
                let mut v: Vec<(&CollectionGame, &str)> =
                    pick(&|g| org.added(g).is_some()).into_iter().filter_map(|g| Some((g, org.added(g)?))).collect();
                v.sort_by(|a, b| b.1.cmp(a.1));
                v.into_iter().take(limit(20)).map(|(g, _)| g).collect()
            }
            "backlog-short" => {
                let mut v: Vec<(&CollectionGame, f64)> =
                    pick(&|g| status_is(lib, g, "plan-to-play") || (g.playtime_minutes == 0 && g.last_played.is_none()))
                        .into_iter()
                        .filter_map(|g| Some((g, self.wiki.hltb(&g.title, &g.game.title)?.main_story)))
                        .filter(|(_, h)| *h > 0. && *h <= 15.)
                        .collect();
                v.sort_by(|a, b| a.1.total_cmp(&b.1));
                v.into_iter().map(|(g, _)| g).collect()
            }
            "random" => {
                // A different pick each day, the same all day long.
                let day = today() as u64;
                let mut v: Vec<(u64, &CollectionGame)> = pick(&|g| status_is(lib, g, "plan-to-play") || g.playtime_minutes == 0)
                    .into_iter()
                    .map(|g| (daily_rank(&g.key, day), g))
                    .collect();
                v.sort_by_key(|(h, _)| *h);
                v.into_iter().take(limit(6)).map(|(_, g)| g).collect()
            }
            "forgotten" => {
                let today = today();
                by_last_played(pick(&|g| forgotten(g, today)))
            }
            "status" => by_last_played(pick(&|g| status_is(lib, g, value))),
            "store" => by_last_played(pick(&|g| g.source_label == value)),
            "platform" => {
                let org = self.organize();
                by_last_played(pick(&|g| org.platform(g) == value))
            }
            "genre" => by_last_played(pick(&|g| has_genre(g, value))),
            "category" => by_last_played(pick(&|g| self.categories.contains(value, &g.runner, &g.app_name))),
            "smart" => by_last_played(pick(&|g| self.in_smart(value, g))),
            // In the order the extension published them.
            "ext" => {
                let published = ext_shelf_game_keys(kind);
                let by_key: HashMap<&str, &'a CollectionGame> = games.iter().map(|g| (g.key.as_str(), *g)).collect();
                collapse(published.iter().filter_map(|k| by_key.get(k.as_str()).copied()).collect())
            }
            _ => Vec::new(),
        }
    }
}

/// An explicit shelf keeps its position and custom title, even after the automatic ones.
fn system_shelves<'a>(systems: impl IntoIterator<Item = &'a str>, shelves: &[ShelfSpec]) -> Vec<ShelfSpec> {
    systems
        .into_iter()
        .map(|name| format!("platform:{name}"))
        .filter(|kind| !shelves.iter().any(|s| s.on && s.kind == *kind))
        .map(|kind| ShelfSpec::new(&kind, true))
        .collect()
}

pub(super) fn has_genre(g: &CollectionGame, genre: &str) -> bool {
    g.metadata.as_ref().is_some_and(|m| m.genres.iter().any(|x| x == genre))
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The kind of the Continue watching row.
const CONTINUE: &str = "shelf:continue";

/// The kind of the row with every title of a page. Its last tile opens the catalogue.
const EVERY: &str = "shelf:every";

/// Whether a tab's first row leads in a layout of rows: every Watch page. The home
/// and the pages of one type have the rows Settings lists, My list the lists the
/// person left on.
fn leads(space: crate::collection::Space, source: &str) -> bool {
    match space {
        crate::collection::Space::Games => false,
        crate::collection::Space::Watch => source == "all" || source == my_list::SOURCE || source.starts_with("type:"),
        crate::collection::Space::Youtube => source == "all",
    }
}

/// The Continue watching rail of `started` (each title with when), in its order;
/// `None` when there is nothing to go on with. One card per title: a title two
/// providers play has a record for each.
fn continue_rail(started: Vec<(&str, &CollectionGame)>) -> Option<Shelf> {
    use crate::fork::watch::sources::{id, kind};
    let mut drawn = std::collections::HashSet::new();
    let games: Vec<&CollectionGame> =
        started.into_iter().map(|(_, game)| game).filter(|game| drawn.insert((kind(game), id(game)))).collect();
    (!games.is_empty()).then(|| shelf(CONTINUE.to_owned(), tr!("Continue watching").to_string(), games))
}

/// The published keys `has` names, in the published order: what an extension
/// lists and this library holds.
fn published_keys(published: &[String], has: impl Fn(&str) -> bool) -> Vec<String> {
    published.iter().filter(|key| has(key.as_str())).cloned().collect()
}

/// A rail from the titles it holds.
fn shelf(kind: String, title: String, games: Vec<&CollectionGame>) -> Shelf {
    let keys: Vec<SharedString> = games.iter().map(|game| SharedString::from(game.key.clone())).collect();
    Shelf { title: SharedString::from(title), all: keys.into(), limit: usize::MAX, kind: SharedString::from(kind), surface: None }
}

/// One collection rail's titles: the titles carrying its mark, which is what the
/// refresh wrote when the rail answered.
fn collection_shelf<'a>(
    descriptor: &heronite_watch::collections::CollectionDescriptor,
    marked: impl Iterator<Item = (&'a str, &'a str)>,
) -> Option<Shelf> {
    let mark = heronite_watch::collections::mark(&descriptor.id);
    let keys: Vec<SharedString> = marked.filter(|(marker, _)| *marker == mark).map(|(_, key)| SharedString::from(key)).collect();
    (!keys.is_empty()).then(|| Shelf {
        title: SharedString::from(crate::fork::watch::rails::header(descriptor)),
        all: keys.into(),
        limit: usize::MAX,
        kind: SharedString::from(mark),
        surface: None,
    })
}

/// The home's collection rails: one per enabled collection, in the person's
/// order, holding the library's titles that carry its mark. What an enabled rail
/// nothing carries is left out, like every other empty rail.
///
/// `marked` is each title's `extra.watchCatalog` and its key: the membership was
/// decided when the library was refreshed, so this is a grouping, not a request.
#[cfg(test)]
fn collection_shelves<'a>(
    enabled: &[(String, heronite_watch::collections::CollectionDescriptor)],
    marked: impl Iterator<Item = (&'a str, &'a str)>,
) -> Vec<Shelf> {
    let marked: Vec<(&str, &str)> = marked.collect();
    enabled.iter().filter_map(|(_, descriptor)| collection_shelf(descriptor, marked.iter().copied())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` brings gpui's `test` macro into scope.
    use core::prelude::v1::test;
    use heronite_data::{copies, json_store, DataPaths};
    use heronite_watch::catalog::CatalogRequest;

    fn rail(id: &str) -> (String, heronite_watch::collections::CollectionDescriptor) {
        let kind = id.rsplit(':').next().unwrap_or("movie");
        (
            "tmdb".to_owned(),
            heronite_watch::collections::CollectionDescriptor {
                id: id.to_owned(),
                name: format!("{kind} · rail"),
                kind: kind.to_owned(),
                rule: CatalogRequest::first(kind),
            },
        )
    }

    #[test]
    fn the_collection_rails_follow_the_settings_order_and_hide_what_is_empty() {
        let enabled = vec![rail("tmdb:popular:movie"), rail("tmdb:top-rated:movie"), rail("tmdb:popular:series")];
        let popular = heronite_watch::collections::mark("tmdb:popular:movie");
        let top = heronite_watch::collections::mark("tmdb:top-rated:movie");
        let marked = [(top.as_str(), "stremio:tt2"), (popular.as_str(), "stremio:tt1"), ("movie:tmdb:discover:Popular", "stremio:tt3")];

        let shelves = collection_shelves(&enabled, marked.into_iter());
        let titles: Vec<(&str, Vec<&str>)> =
            shelves.iter().map(|shelf| (shelf.title.as_ref(), shelf.keys().iter().map(AsRef::as_ref).collect())).collect();
        assert_eq!(titles.len(), 2, "the rail nothing carries is not drawn: {titles:?}");
        assert_eq!(titles[0].1, ["stremio:tt1"], "the person's order decides which rail comes first");
        assert_eq!(titles[0].0, crate::fork::watch::rails::title(&enabled[0].1));
        assert_eq!(titles[1].1, ["stremio:tt2"]);
        assert!(shelves.iter().all(|shelf| shelf.total() == shelf.keys().len()), "a rail is not cut by the theme's shelf limit");
        assert!(shelves.iter().all(|shelf| shelf.kind.starts_with("collection:")), "a rail says what it is");
    }

    #[test]
    fn only_a_watch_page_hands_its_first_row_to_the_layout() {
        use crate::collection::Space;
        assert!(leads(Space::Watch, "all"));
        assert!(leads(Space::Watch, "type:movie"), "its history is not what a page of films opens with");
        assert!(leads(Space::Watch, my_list::SOURCE), "every list at once would bring back the ones turned off");
        assert!(!leads(Space::Games, "all"), "games go on with the last played");
    }

    /// Every layout with a main row asks for the lead: one that sorts the library
    /// by the last played there shows a second, stale Continue watching.
    #[test]
    fn a_main_row_never_lists_the_watch_history() {
        let layouts = [
            ("cinema", include_str!("layouts/cinema.rs")),
            ("xbox", include_str!("layouts/xbox.rs")),
            ("dashboard", include_str!("layouts/dashboard.rs")),
            ("spotlight", include_str!("layouts/spotlight/mod.rs")),
        ];
        for (name, code) in layouts {
            assert!(code.contains("self.home_lead(&spec.source)"), "{name}");
            assert!(!code.contains("self.console_shelves("), "{name} would draw the lead twice");
        }
    }

    #[test]
    fn continue_watching_is_one_rail_whoever_the_plays_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let lib = watch_library(dir.path(), &[("tt1", "stremio"), ("tt2", "netflix"), ("tt2", "stremio")]);
        let started = lib.games.iter().map(|game| ("2026-12-25", game.as_ref())).collect();
        let rail = continue_rail(started).expect("a rail");
        assert_eq!(rail.title.as_ref(), tr!("Continue watching"), "no service's name");
        assert_eq!(rail.kind.as_ref(), "shelf:continue");
        assert_eq!(rail.keys().len(), 2, "a title two providers play is one card");
        assert!(continue_rail(Vec::new()).is_none());
    }

    /// A Watch library holding each `(id, the provider that plays it)`.
    fn watch_library(root: &std::path::Path, titles: &[(&str, &str)]) -> Library {
        let paths = heronite_data::DataPaths::at(root.to_path_buf());
        let game = |(id, provider): &(&str, &str)| {
            serde_json::json!({
                "runner": provider,
                "app_name": format!("{provider}:{id}"),
                "title": id,
                "is_installed": true,
                "extra": { "watchId": id, "stremioType": "series" },
            })
        };
        let games: Vec<_> = titles.iter().map(game).collect();
        heronite_data::json_store::write(&paths.sideload_library(), &serde_json::json!({ "games": games })).unwrap();
        Library::load_with(&paths, true).unwrap()
    }

    #[test]
    fn a_catalogue_pages_mark_is_not_a_rail() {
        let enabled = vec![rail("tmdb:popular:movie")];
        let marked = [("movie:tmdb:discover:Popular", "stremio:tt3")];
        assert!(collection_shelves(&enabled, marked.into_iter()).is_empty(), "only a rail's own mark is membership");
    }

    #[test]
    fn an_extension_shelf_keeps_its_order_and_leaves_out_what_the_library_lacks() {
        let published = ["stremio:tt2".to_string(), "stremio:gone".to_string(), "stremio:tt1".to_string()];
        let here = ["stremio:tt1", "stremio:tt2"];
        assert_eq!(
            published_keys(&published, |key| here.contains(&key)),
            ["stremio:tt2", "stremio:tt1"],
            "the extension's order, only what this space has"
        );
        assert!(published_keys(&published, |_| false).is_empty(), "a shelf with no title here takes no room");
    }

    #[test]
    fn computed_shelves_keep_order_and_only_expand_copies_in_the_tab() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let games: Vec<_> = ["first", "other", "third", "outside"]
            .into_iter()
            .map(|name| serde_json::json!({"runner":"sideload","app_name":name,"title":name,"install":{}}))
            .collect();
        json_store::write(&paths.sideload_library(), &serde_json::json!({"games":games})).unwrap();
        let mut lib = Library::load(&paths).unwrap();
        let group = vec!["sideload_first".into(), "sideload_other".into(), "sideload_outside".into()];
        lib.copies = copies::groups(&lib.games, &copies::CopiesFile { links: vec![group], ..Default::default() });
        let other = lib.games.iter_mut().find(|g| g.key == "sideload_other").unwrap();
        Arc::make_mut(other).last_played = Some("2026-10-01".into());
        let mut source = console_view(&lib, true);
        source.retain(|g| g.key != "sideload_outside");
        for g in &mut source {
            let installed = g.key != "sideload_other";
            Arc::make_mut(g).installed = installed;
        }
        let games: Vec<_> = source.iter().map(Arc::as_ref).collect();
        let rows = ShelfCopies::new(Arc::from(["sideload_third".into(), "sideload_first".into()]), &source, &games, &lib);
        assert_eq!(rows.shown.iter().map(|g| g.key.as_str()).collect::<Vec<_>>(), ["sideload_third", "sideload_first"]);
        assert_eq!(rows.shown[1].last_played.as_deref(), Some("2026-10-01"));
        assert_eq!(rows.expanded.len(), 3);
        assert_eq!(rows.expanded[0].key, "sideload_third");
        let now = day_number("2027-01-01").unwrap();
        let matches: Vec<_> = games.into_iter().filter(|g| forgotten(g, now)).collect();
        let installed = ShelfCopies::new(rows.keys.clone(), &source, &matches, &lib);
        assert_eq!(installed.expanded.len(), 2);
        assert!(installed.expanded.iter().all(|g| g.key != "sideload_other"));
        let other_only = rows.expanded.into_iter().filter(|g| g.key == "sideload_other").collect();
        let matching = lib.copies.collapse(other_only);
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].key, "sideload_other");
    }

    #[test]
    fn automatic_system_shelves_skip_systems_with_a_visible_shelf() {
        let shelves = [
            ShelfSpec::new("systems", true),
            ShelfSpec::new("platform:Game Boy Advance", true),
            ShelfSpec::new("platform:PlayStation", false),
        ];
        let automatic = system_shelves(["Game Boy Advance", "PlayStation", "Super Nintendo"], &shelves);
        assert_eq!(automatic, [ShelfSpec::new("platform:PlayStation", true), ShelfSpec::new("platform:Super Nintendo", true)]);
    }
}
