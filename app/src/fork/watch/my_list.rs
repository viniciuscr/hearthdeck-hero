//! My list: the titles the person keeps, and the three lists it is read as.
//!
//! The tab's source is `shelf` (the word its first design used, and what the
//! saved themes hold). Each list has a source of its own under it, so the grid,
//! its filters and the rows ask for one the way they ask for any tab's titles
//! and share its cache.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use heronite_data::CollectionGame;
use heronite_i18n::{tr, trn};
use heronite_watch::personal::{PersonalLibrary, ShelfTitle};

use super::sources::{self, WatchState};

/// The tab's source: every list at once.
pub const SOURCE: &str = "shelf";

/// The home's row of the watchlist, as `homeRails` names it.
pub use heronite_watch::settings::LIST_RAIL;

/// How many titles that row holds before "View all".
pub const ROW: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Watchlist,
    Favourites,
    Watched,
}

impl List {
    /// In the order the tab offers them until the person says otherwise
    /// ([`super::pages::lists`]); the first is what it opens on.
    pub const ALL: [Self; 3] = [Self::Watchlist, Self::Favourites, Self::Watched];

    /// What the settings call it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Watchlist => "watchlist",
            Self::Favourites => "favourites",
            Self::Watched => "watched",
        }
    }

    pub fn by_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|list| list.id() == id)
    }

    pub fn source(self) -> &'static str {
        match self {
            Self::Watchlist => "shelf:watchlist",
            Self::Favourites => "shelf:favourites",
            Self::Watched => "shelf:watched",
        }
    }

    /// The list a source (or a row's kind) names.
    pub fn of_source(source: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|list| list.source() == source)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Watchlist => tr!("Watchlist"),
            Self::Favourites => tr!("Favourites"),
            Self::Watched => tr!("Watched"),
        }
    }
}

/// How many titles a Watch row holds.
pub fn count(n: usize) -> String {
    trn!(n, "{n} title", "{n} titles")
}

/// Whether `source` is My list or one of its lists.
pub fn is_source(source: &str) -> bool {
    source == SOURCE || List::of_source(source).is_some()
}

/// The titles of `source` (see [`is_source`]) this library holds, the last kept
/// first; what was watched, the last watched first. One card per title.
/// `finished` says what was watched to its end.
pub fn titles(
    source: &str,
    personal: &PersonalLibrary,
    all: &[Arc<CollectionGame>],
    finished: impl Fn(&CollectionGame) -> bool,
) -> Vec<Arc<CollectionGame>> {
    let lists = match List::of_source(source) {
        Some(list) => vec![list],
        None => List::ALL.to_vec(),
    };
    let mut by_title: HashMap<(&str, &str), &Arc<CollectionGame>> = HashMap::with_capacity(all.len());
    for game in all {
        by_title.entry((sources::kind(game), sources::id(game))).or_insert(game);
    }
    // The entry is the title, not the provider it was kept from: the same film
    // draws on whichever card has it.
    let kept = |items: &[ShelfTitle]| -> Vec<Arc<CollectionGame>> {
        items.iter().rev().filter_map(|item| by_title.get(&(item.kind.as_str(), item.id.as_str())).copied().cloned()).collect()
    };
    let mut drawn = HashSet::new();
    lists
        .into_iter()
        .flat_map(|list| match list {
            List::Watchlist => kept(&personal.watchlist),
            List::Favourites => kept(&personal.favourites),
            List::Watched => watched(all, &finished),
        })
        .filter(|game| drawn.insert((sources::kind(game).to_owned(), sources::id(game).to_owned())))
        .collect()
}

fn watched(all: &[Arc<CollectionGame>], finished: impl Fn(&CollectionGame) -> bool) -> Vec<Arc<CollectionGame>> {
    let mut games: Vec<Arc<CollectionGame>> = all.iter().filter(|game| finished(game)).cloned().collect();
    games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| heronite_data::organize::title_order(a, b)));
    games
}

/// Whether the home's row offers the title: not started (Continue watching has
/// those), not watched, and with something to play as far as is known.
pub fn to_start(game: &CollectionGame) -> bool {
    sources::watch_state(game) == WatchState::Unseen && !sources::dimmed(game)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::Library;

    /// A library holding each `(id, kind, finished)`.
    fn library(root: &std::path::Path, titles: &[(&str, &str, bool)]) -> Library {
        let paths = heronite_data::DataPaths::at(root.to_path_buf());
        let games: Vec<_> = titles
            .iter()
            .map(|(id, kind, finished)| {
                serde_json::json!({
                    "runner": "stremio",
                    "app_name": format!("stremio:{id}:{kind}"),
                    "title": id,
                    "is_installed": true,
                    "extra": { "watchId": id, "stremioType": kind, "watchFinished": finished },
                })
            })
            .collect();
        heronite_data::json_store::write(&paths.sideload_library(), &serde_json::json!({ "games": games })).unwrap();
        Library::load_with(&paths, true).unwrap()
    }

    fn seen(game: &CollectionGame) -> bool {
        sources::watch_state(game) == WatchState::Watched
    }

    fn item(id: &str, kind: &str) -> ShelfTitle {
        ShelfTitle { id: id.into(), kind: kind.into(), ..Default::default() }
    }

    fn ids(games: &[Arc<CollectionGame>]) -> Vec<&str> {
        games.iter().map(|game| sources::id(game)).collect()
    }

    #[test]
    fn each_list_holds_its_own_titles_the_last_kept_first() {
        let dir = tempfile::tempdir().unwrap();
        let lib =
            library(dir.path(), &[("tt1", "movie", false), ("tt2", "movie", true), ("tt3", "series", false), ("tt4", "movie", false)]);
        let personal = PersonalLibrary {
            watchlist: vec![item("tt1", "movie"), item("tt3", "series"), item("gone", "movie")],
            favourites: vec![item("tt2", "movie"), item("tt1", "movie")],
            ..Default::default()
        };
        let of = |source: &str| titles(source, &personal, &lib.games, seen);
        assert_eq!(ids(&of("shelf:watchlist")), ["tt3", "tt1"], "what this library does not hold is not drawn");
        assert_eq!(ids(&of("shelf:favourites")), ["tt1", "tt2"]);
        assert_eq!(ids(&of("shelf:watched")), ["tt2"]);
        assert_eq!(ids(&of(SOURCE)), ["tt3", "tt1", "tt2"], "all of them, each title once, and nothing else of the library");
    }

    #[test]
    fn a_film_and_a_series_sharing_an_id_are_two_titles() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(dir.path(), &[("tt1", "movie", false), ("tt1", "series", false)]);
        let personal = PersonalLibrary { watchlist: vec![item("tt1", "series")], ..Default::default() };
        let listed = titles("shelf:watchlist", &personal, &lib.games, seen);
        assert_eq!(listed.len(), 1);
        assert_eq!(sources::kind(&listed[0]), "series");
    }

    #[test]
    fn the_home_row_leaves_out_what_was_watched() {
        let dir = tempfile::tempdir().unwrap();
        let lib = library(dir.path(), &[("tt1", "movie", false), ("tt2", "movie", true)]);
        let offered: Vec<&str> = lib.games.iter().filter(|game| to_start(game)).map(|game| sources::id(game)).collect();
        assert_eq!(offered, ["tt1"]);
    }

    #[test]
    fn a_list_is_known_by_its_source() {
        for list in List::ALL {
            assert_eq!(List::of_source(list.source()), Some(list));
            assert_eq!(List::by_id(list.id()), Some(list));
        }
        assert!(is_source(SOURCE) && !is_source("all"));
    }
}
