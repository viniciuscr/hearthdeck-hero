use std::collections::HashMap;
use std::sync::Arc;

use gpui_kit::*;
use heronite_data::categories::Categories;
use heronite_data::console_theme::ShelfSpec;
use heronite_data::hltb::WikiCache;
use heronite_data::organize::{GameExtras, Organize};
use heronite_data::smart_groups::SmartGroups;
use heronite_data::{CollectionGame, Library};
use heronite_ext::ExtSnapshot;

use super::super::CollectionView;
use super::layouts::DrawnOrder;
use crate::console::ext_surface::{ext_shelf_game_keys, ext_shelf_surface};
use crate::console::theme_rows;
use crate::ui::hui::cached_snapshot;

/// One row of covers.
#[derive(Clone)]
pub(crate) struct Shelf {
    pub title: SharedString,
    pub keys: Vec<SharedString>,
    /// Its games before the theme's `shelfLimit` cut it (`keys` may hold fewer).
    pub total: usize,
    /// What it shows (`ShelfSpec::kind`, `statuses` already split into `status:<id>`).
    pub kind: SharedString,
    pub surface: Option<(String, String)>,
}

impl Shelf {
    pub fn cut(&self) -> bool {
        self.total > self.keys.len() || self.surface.is_some()
    }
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
}

/// The games and shelves of each source seen lately, for [`Inputs`].
#[derive(Default)]
pub(super) struct SourceCache {
    built_from: Option<Inputs>,
    /// The library as the console's lists see it ([`console_view`]).
    view: Option<Arc<Vec<Arc<CollectionGame>>>>,
    games: HashMap<String, Arc<Vec<Arc<CollectionGame>>>>,
    shelves: HashMap<String, Arc<Vec<Shelf>>>,
    /// The order each shelf of the library was drawn in, by space, source and
    /// kind. Kept across the rebuilds a reload causes: a page landing appends
    /// to a row and never re-sorts what the person is scrolling
    /// ([`DrawnOrder`]). (Fork-Seam: F-024)
    shelf_orders: HashMap<String, DrawnOrder>,
    values: HashMap<String, Arc<Vec<String>>>,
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
        });
        if !same {
            self.view = None;
            self.games.clear();
            self.shelves.clear();
            self.values.clear();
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

    /// Whether `g` belongs to a tab's `source` (see `TabSpec::source`).
    pub(super) fn console_in_source(&self, lib: &Library, g: &CollectionGame, source: &str) -> bool {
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
            "genre" => has_genre(g, value),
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

    fn source_copies(&self, lib: &Arc<Library>, source: &str) -> Vec<Arc<CollectionGame>> {
        let view = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.view.get_or_insert_with(|| Arc::new(console_view(lib, self.ui.group_copies))).clone()
        };
        view.iter().filter(|g| self.console_in_source(lib, g, source)).cloned().collect()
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
    pub(super) fn console_shelves(&self, source: &str) -> Vec<Shelf> {
        self.cached_shelves(source).to_vec()
    }

    fn cached_shelves(&self, source: &str) -> Arc<Vec<Shelf>> {
        let Some(lib) = self.lib.as_ref() else { return Arc::default() };
        let cached = {
            let mut cache = self.console.sources.borrow_mut();
            cache.check(self, lib);
            cache.shelves.get(source).cloned()
        };
        if let Some(shelves) = cached {
            return shelves;
        }
        let shelves = Arc::new(self.build_shelves(lib, source));
        self.console.sources.borrow_mut().shelves.insert(source.to_string(), shelves.clone());
        shelves
    }

    fn build_shelves(&self, lib: &Arc<Library>, source: &str) -> Vec<Shelf> {
        // The person's own shelf is not a theme shelf: it is Continue watching,
        // the watchlist and the favourites, and its rails hide when empty.
        // Only the Watch space has one; a Games theme cannot reach it.
        if source == "shelf" {
            return if self.space == crate::collection::Space::Watch { self.personal_shelves(lib) } else { Vec::new() };
        }
        let theme = crate::console::look::theme();
        let games = self.source_copies(lib, source);
        let games: Vec<&CollectionGame> = games.iter().map(|g| g.as_ref()).collect();
        let limit = if theme.shelf_limit == 0 { usize::MAX } else { theme.shelf_limit as usize };
        let org = self.organize();
        // `statuses` stands for one shelf per status of the library, in its order;
        // `systems` for one per emulated system of the games shown, by name.
        let specs: Vec<ShelfSpec> = theme
            .shelves
            .iter()
            .filter(|s| s.on && !self.ext_shelf_hidden(&s.kind))
            .flat_map(|s| {
                if s.kind == "statuses" {
                    lib.statuses.iter().map(|st| ShelfSpec::new(&format!("status:{}", st.id), true)).collect()
                } else if s.kind == "systems" {
                    system_shelves(org.systems_of(&games), &theme.shelves)
                } else {
                    vec![s.clone()]
                }
            })
            .collect();
        let shelves: Vec<Shelf> = specs
            .iter()
            .filter_map(|spec| {
                let fresh = self.drawn_shelf(source, &spec.kind, keys(self.shelf_games(lib, &games, &spec.kind)));
                let total = fresh.len();
                let mut keys = fresh;
                keys.truncate(limit);
                (!keys.is_empty()).then(|| Shelf {
                    title: theme_rows::shelf_title(self.space, spec, |v| self.shelf_name(lib, v)).into(),
                    keys,
                    total,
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

    /// The Watch space's first page, in the settings' order: a media provider's
    /// Continue watching (`continue:<provider>`), or a collection a source
    /// declared. A rail with nothing in it is not drawn, and an id this build
    /// does not have is skipped.
    fn watch_home_rails(&self, all: &[&CollectionGame]) -> Vec<Shelf> {
        let started = self.watch_started(all);
        let wanted = heronite_watch::settings::read(&self.app_paths).home_rails;
        let marked: Vec<(&str, &str)> =
            all.iter().filter_map(|game| Some((crate::fork::watch::sources::rail_marker(game)?, game.key.as_str()))).collect();
        let mut shelves = Vec::new();
        for id in &wanted {
            if let Some(provider) = id.strip_prefix("continue:") {
                let resumed = started
                    .iter()
                    .copied()
                    .filter(|(_, game)| game.runner == provider)
                    .map(|(when, game)| (game.runner.as_str(), game.source_label, when, game));
                for (kind, title, games) in continue_groups(resumed) {
                    shelves.push(shelf(kind, title, games));
                }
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
                total: keys.len(),
                kind: SharedString::from(kind.clone()),
                surface: crate::console::ext_surface::ext_shelf_surface(&kind),
                keys,
            });
        }
        out
    }

    /// The Shelf tab's rails, in order: where the person stopped (one rail per
    /// provider that has progress), what they mean to watch, what they like. The
    /// provider collections are the first page's. A rail with nothing in it is
    /// not drawn.
    fn personal_shelves(&self, lib: &Library) -> Vec<Shelf> {
        let all: Vec<&CollectionGame> = lib.games.iter().map(|game| game.as_ref()).collect();
        let mut shelves = Vec::new();

        // Continue watching, one rail per provider: several providers (Stremio
        // today, others later) each continue their own titles, so they are not
        // merged into one list.
        let resumed = self.watch_started(&all).into_iter().map(|(when, game)| (game.runner.as_str(), game.source_label, when, game));
        for (kind, title, games) in continue_groups(resumed) {
            shelves.push(shelf(kind, title, games));
        }

        // The two flags: the shelf's snapshots, resolved against this library. A
        // title the projection no longer holds is not drawn (it still is in the
        // file; opening those is the next slice).
        for (kind, title, items) in [
            ("shelf:watchlist", tr!("Watchlist"), &self.watch.personal.watchlist),
            ("shelf:favourites", tr!("Favourites"), &self.watch.personal.favourites),
        ] {
            let games: Vec<&CollectionGame> = items
                .iter()
                .filter_map(|item| {
                    // A shelf entry is the title, not the snapshot's provider: the
                    // same film kept from one source draws on whichever card has it.
                    all.iter().copied().find(|game| {
                        crate::fork::watch::sources::id(game) == item.id && crate::fork::watch::sources::kind(game) == item.kind
                    })
                })
                .collect();
            shelves.push(shelf(kind.to_string(), title.to_string(), games));
        }

        shelves.retain(|shelf| !shelf.keys.is_empty());
        shelves
    }

    /// Drops every cached rail, so a toggle or a new progress record shows at
    /// once: the Shelf's (Continue watching per provider, watchlist, favourites)
    /// and the first page's (the provider collections Settings lists).
    pub(crate) fn forget_watch_shelves(&mut self) {
        self.console.sources.borrow_mut().shelves.clear();
    }

    /// `kind` is an extension's shelf the user switched off (Settings → Extensions).
    fn ext_shelf_hidden(&self, kind: &str) -> bool {
        let Some((ext_id, shelf_id)) = heronite_data::console_theme::parse_ext_ref(kind) else { return false };
        let (slot, key) = crate::ui::hui::contribution_slot(crate::ui::hui::Contribution::ConsoleShelf, ext_id, shelf_id);
        self.ui.ext_slots.get(slot).is_some_and(|p| p.hidden.contains(&key))
    }

    fn shelf_games<'a>(&self, lib: &Library, games: &[&'a CollectionGame], kind: &str) -> Vec<&'a CollectionGame> {
        let (k, value) = kind.split_once(':').unwrap_or((kind, ""));
        // A game with copies once, whichever of its copies the shelf picks.
        let pick = |f: &dyn Fn(&CollectionGame) -> bool| self.collapse_copies(lib, games.iter().copied().filter(|g| f(g)).collect());
        match k {
            "recent" => {
                let mut v = by_last_played(pick(&|g| g.last_played.is_some()));
                v.truncate(20);
                v
            }
            "favourites" => by_last_played(pick(&|g| g.favourite)),
            "installed" => by_last_played(pick(&|g| g.installed)),
            "added" => {
                let org = self.organize();
                let mut v: Vec<(&CollectionGame, &str)> =
                    pick(&|g| org.added(g).is_some()).into_iter().filter_map(|g| Some((g, org.added(g)?))).collect();
                v.sort_by(|a, b| b.1.cmp(a.1));
                v.into_iter().take(20).map(|(g, _)| g).collect()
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
                v.into_iter().take(6).map(|(_, g)| g).collect()
            }
            "forgotten" => {
                let today = today();
                by_last_played(pick(&|g| g.installed && g.last_played.as_deref().and_then(day_number).is_none_or(|d| today - d > 90)))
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
                self.collapse_copies(lib, published.iter().filter_map(|k| by_key.get(k.as_str()).copied()).collect())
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

fn has_genre(g: &CollectionGame, genre: &str) -> bool {
    g.metadata.as_ref().is_some_and(|m| m.genres.iter().any(|x| x == genre))
}

fn fxhash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// The Shelf tab's collection rails: one per enabled collection, in the person's
/// order, holding the library's titles that carry its mark. What an enabled rail
/// nothing carries is left out, like every other empty rail.
///
/// `marked` is each title's `extra.watchCatalog` and its key: the membership was
/// decided when the library was refreshed, so this is a grouping, not a request.
/// The Continue watching rails, one per provider: `(kind, title, the titles)`.
/// Each item is `(provider id, its label, when the title was last watched, the
/// title)`. A single provider's rail is just "Continue watching"; with several,
/// each says which provider's progress it is, and the provider watched most
/// recently comes first.
fn continue_groups<'a, G>(items: impl Iterator<Item = (&'a str, &'a str, &'a str, G)>) -> Vec<(String, String, Vec<G>)> {
    use std::collections::BTreeMap;
    let mut by_provider: BTreeMap<&str, (&str, Vec<(&str, G)>)> = BTreeMap::new();
    for (provider, label, when, game) in items {
        by_provider.entry(provider).or_insert((label, Vec::new())).1.push((when, game));
    }
    let several = by_provider.len() > 1;
    let mut rails: Vec<(&str, &str, String, Vec<G>)> = by_provider
        .into_iter()
        .map(|(provider, (label, games))| {
            let newest = games.iter().map(|(when, _)| *when).max().unwrap_or_default();
            let title = if several {
                tr!("Continue watching · {provider}", provider = label).to_string()
            } else {
                tr!("Continue watching").to_string()
            };
            (provider, newest, title, games.into_iter().map(|(_, game)| game).collect())
        })
        .collect();
    rails.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    rails.into_iter().map(|(provider, _, title, games)| (format!("shelf:continue:{provider}"), title, games)).collect()
}

/// The published keys `has` names, in the published order: what an extension
/// lists and this library holds.
fn published_keys(published: &[String], has: impl Fn(&str) -> bool) -> Vec<String> {
    published.iter().filter(|key| has(key.as_str())).cloned().collect()
}

/// A rail from the titles it holds.
fn shelf(kind: String, title: String, games: Vec<&CollectionGame>) -> Shelf {
    let keys: Vec<SharedString> = games.iter().map(|game| SharedString::from(game.key.clone())).collect();
    Shelf { title: SharedString::from(title), total: keys.len(), kind: SharedString::from(kind), surface: None, keys }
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
        total: keys.len(),
        kind: SharedString::from(mark),
        surface: None,
        keys,
    })
}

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
            shelves.iter().map(|shelf| (shelf.title.as_ref(), shelf.keys.iter().map(AsRef::as_ref).collect())).collect();
        assert_eq!(titles.len(), 2, "the rail nothing carries is not drawn: {titles:?}");
        assert_eq!(titles[0].1, ["stremio:tt1"], "the person's order decides which rail comes first");
        assert_eq!(titles[0].0, crate::fork::watch::rails::title(&enabled[0].1));
        assert_eq!(titles[1].1, ["stremio:tt2"]);
        assert!(shelves.iter().all(|shelf| shelf.total == shelf.keys.len()), "a rail is not cut by the theme's shelf limit");
        assert!(shelves.iter().all(|shelf| shelf.kind.starts_with("collection:")), "a rail says what it is");
    }

    #[test]
    fn continue_watching_is_one_rail_per_provider_newest_first() {
        let stremio = [("stremio", "Stremio", "2026-11-14", "s1"), ("stremio", "Stremio", "2026-11-10", "s2")];
        let netflix = [("netflix", "Netflix", "2026-11-15", "n1")];
        let items = stremio.iter().chain(netflix.iter()).map(|(provider, label, when, game)| (*provider, *label, *when, *game));
        let rails = continue_groups(items);
        assert_eq!(rails.len(), 2, "one rail per provider, never merged");
        assert_eq!(rails[0].0, "shelf:continue:netflix", "the provider watched most recently first");
        assert_eq!(rails[0].1, format!("{} · Netflix", tr!("Continue watching")), "each rail says whose progress it is");
        assert_eq!(rails[0].2, ["n1"]);
        assert_eq!(rails[1].2.len(), 2);

        let saja = continue_groups(stremio.iter().map(|(provider, label, when, game)| (*provider, *label, *when, *game)));
        assert_eq!(saja[0].1, tr!("Continue watching"), "a single provider needs no name");
        assert_eq!(saja[0].0, "shelf:continue:stremio");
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
