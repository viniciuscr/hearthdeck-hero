//! Which IMDb and TMDB ids are anime: a list, never a guess.
//!
//! Movies and Series leave out the titles the Anime tab carries. Judging by
//! genre would catch Pixar's films in Japanese and miss Western-licensed anime,
//! so the question is answered by Fribb's anime-lists (`anime-list-mini.json`):
//! an array of entries, one per anime, each with its ids in the databases
//! (`anilist_id`, `mal_id`, `kitsu_id`, and when it has them `imdb_id`, a list
//! for an anime split over several IMDb titles, and `themoviedb_id` as
//! `{"tv": n}` or `{"movie": n}`). It maps about 6,100 IMDb ids, TV series
//! included; the Kometa Anime-IDs file, the first choice, maps about 1,700 and
//! misses most series (One Piece, Attack on Titan), so it would leave the series
//! that matter in Series. Kometa's shape (an object of entries with `imdb_id`
//! comma lists and `tmdb_*_id` fields) is still read, should the URL point at it.
//!
//! Fribb's repository carries no license, so its file is fetched at runtime and
//! never bundled; only the derived id sets are cached. The file is ~6 MB and
//! changes daily, so it is downloaded at most once a day, reduced to the three
//! id sets and cached in a few hundred kilobytes: one lookup per catalogue item
//! afterwards, no request per title.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use heronite_watch_core::http::Transport;
use heronite_watch_core::metadata::ShowPart;
use heronite_watch_core::tracker::{AnimeIds, TrackedView};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

/// The mapping file, as the project publishes it.
pub const URL: &str = "https://raw.githubusercontent.com/Fribb/anime-lists/master/anime-list-mini.json";

/// The cache file's name inside the directory the caller picks.
pub const FILE: &str = "anime-ids.json";

/// The ids that name an anime on the sites a catalogue draws from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimeSet {
    #[serde(default)]
    imdb: HashSet<String>,
    #[serde(default)]
    tmdb_movie: HashSet<u64>,
    #[serde(default)]
    tmdb_show: HashSet<u64>,
    /// An anime's AniList id by its other databases' (`kitsu:12`, `mal:1`,
    /// `anidb:23`): the Anime tab keys a title by its AniList id whichever
    /// catalogue listed it, so the same show is one record, not one per tab.
    #[serde(default)]
    anilist: HashMap<String, u64>,
    /// The shows whose seasons are listed as titles of their own, each in order.
    /// `None` in a cache kept before it was read.
    #[serde(default)]
    shows: Option<Vec<Vec<ShowPart>>>,
    /// The anime each IMDb title is: one, or one per season. `None` in a cache
    /// kept before it was read.
    #[serde(default)]
    places: Option<HashMap<String, Vec<Place>>>,
}

/// Where one anime stands in the IMDb title it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Place {
    anilist: u64,
    /// The title's season it is, when the list says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    season: Option<u32>,
    /// The episodes of that season before its first one.
    #[serde(default)]
    after: u32,
    #[serde(default)]
    film: bool,
}

impl AnimeSet {
    /// Reduces the upstream file to its ids. An entry without any of them (most
    /// carry only anime-database ids) adds nothing; a malformed one is skipped
    /// rather than failing the whole list.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value: Value = serde_json::from_slice(bytes).context("the anime id list")?;
        let entries: Vec<&Value> = match &value {
            Value::Array(entries) => entries.iter().collect(),
            Value::Object(entries) => entries.values().collect(),
            _ => anyhow::bail!("the anime id list is neither a list nor an object of entries"),
        };
        let mut set = Self { shows: Some(shows_of(&entries)), places: Some(places_of(&entries)), ..Self::default() };
        for entry in entries {
            let tmdb = entry.get("themoviedb_id");
            set.tmdb_movie.extend(ids_of(tmdb.and_then(|tmdb| tmdb.get("movie"))).iter().filter_map(|id| id.parse::<u64>().ok()));
            set.tmdb_show.extend(ids_of(tmdb.and_then(|tmdb| tmdb.get("tv"))).iter().filter_map(|id| id.parse::<u64>().ok()));
            for id in ids_of(entry.get("imdb_id")) {
                if id.starts_with("tt") {
                    set.imdb.insert(id);
                }
            }
            set.tmdb_movie.extend(ids_of(entry.get("tmdb_movie_id")).iter().filter_map(|id| id.parse::<u64>().ok()));
            set.tmdb_show.extend(ids_of(entry.get("tmdb_show_id")).iter().filter_map(|id| id.parse::<u64>().ok()));
            if let Some(anilist) = ids_of(entry.get("anilist_id")).first().and_then(|id| id.parse::<u64>().ok()) {
                for (field, prefix) in [("kitsu_id", "kitsu"), ("mal_id", "mal"), ("anidb_id", "anidb")] {
                    for id in ids_of(entry.get(field)) {
                        if id.parse::<u64>().is_ok() {
                            set.anilist.insert(format!("{prefix}:{id}"), anilist);
                        }
                    }
                }
            }
        }
        Ok(set)
    }

    /// The AniList id of an anime named in another database (`kitsu:12`); `None`
    /// for an AniList id itself or one the list does not map.
    pub fn anilist_of(&self, id: &str) -> Option<u64> {
        self.anilist.get(id).copied()
    }

    /// The AniList id of the anime `id` names, in whichever database.
    pub fn own_anilist(&self, id: &str) -> Option<u64> {
        self.anilist_of(id).or_else(|| id.strip_prefix("anilist:")?.parse().ok())
    }

    /// The seasons of the show the anime `id` (`anilist:21`, `kitsu:12`) is one
    /// of, itself included; empty when it stands alone.
    pub fn show_of(&self, id: &str) -> &[ShowPart] {
        let Some(anilist) = self.own_anilist(id) else { return &[] };
        let shows = self.shows.as_deref().unwrap_or_default();
        shows.iter().find(|show| show.iter().any(|part| part.anilist == anilist)).map_or(&[], Vec::as_slice)
    }

    /// The anime an IMDb title's film or episode is, and what it is there: the
    /// AniList id, and the episode counted within that entry. `None` when the title
    /// is no anime, or the list does not say clearly which entry it falls in.
    pub fn seat(&self, imdb: &str, view: &TrackedView) -> Option<(u64, TrackedView)> {
        let places = self.places.as_ref()?.get(imdb)?;
        let (films, shows): (Vec<&Place>, Vec<&Place>) = places.iter().partition(|place| place.film);
        let film = || (films.len() == 1).then(|| (films[0].anilist, TrackedView::Movie));
        let (season, number) = match *view {
            TrackedView::Movie => return film(),
            // Some services list a film as the only episode of a show.
            TrackedView::Episode { season: 1, number: 1 } if shows.is_empty() => return film(),
            TrackedView::Episode { season, number } => (season, number),
        };
        let mut inside: Vec<&&Place> = shows.iter().filter(|place| place.season == Some(season) && place.after < number).collect();
        inside.sort_by_key(|place| std::cmp::Reverse(place.after));
        match inside.as_slice() {
            [first, second, ..] if first.after == second.after => None,
            [first, ..] => Some((first.anilist, TrackedView::Episode { season: 1, number: number - first.after })),
            [] => match shows.as_slice() {
                [only] if only.season.is_none() && season == 1 => Some((only.anilist, TrackedView::Episode { season: 1, number })),
                _ => None,
            },
        }
    }

    /// Every anime the IMDb title holds, and where an episode of each stands in it:
    /// the way back from [`Self::seat`].
    pub fn seats(&self, imdb: &str) -> Vec<(u64, Option<(u32, u32)>)> {
        let places = self.places.as_ref().and_then(|places| places.get(imdb));
        places.into_iter().flatten().map(|place| (place.anilist, (!place.film).then(|| (place.season.unwrap_or(1), place.after)))).collect()
    }

    /// Every id each anime goes by, by its AniList one.
    pub fn by_anilist(&self) -> HashMap<u64, AnimeIds> {
        let mut all: HashMap<u64, AnimeIds> = HashMap::new();
        // In a fixed order: an anime with two ids in one database always answers
        // with the same one.
        let mut known: Vec<(&String, &u64)> = self.anilist.iter().collect();
        known.sort();
        for (id, anilist) in known {
            let ids = all.entry(*anilist).or_insert_with(|| AnimeIds { anilist: Some(*anilist), ..AnimeIds::default() });
            if let Some(own) = AnimeIds::of_id(id) {
                ids.fill(&own);
            }
        }
        all
    }

    /// Whether this set knows the shows, or was kept by a build that did not.
    pub fn knows_shows(&self) -> bool {
        self.shows.is_some()
    }

    /// Whether this set was kept before it carried the AniList map or the shows:
    /// such a cache is refreshed now rather than in a day.
    fn lacks_the_map(&self) -> bool {
        (self.anilist.is_empty() && !self.imdb.is_empty()) || !self.knows_shows() || self.places.is_none()
    }

    pub fn contains_imdb(&self, id: &str) -> bool {
        self.imdb.contains(id)
    }

    /// `kind` is the catalogue's: `movie`, or `series` (also `tv`/`show`) for a
    /// show.
    pub fn contains_tmdb(&self, kind: &str, id: u64) -> bool {
        match kind {
            "movie" => self.tmdb_movie.contains(&id),
            "series" | "tv" | "show" => self.tmdb_show.contains(&id),
            _ => false,
        }
    }

    /// How many ids the set holds, all three kinds together.
    pub fn len(&self) -> usize {
        self.imdb.len() + self.tmdb_movie.len() + self.tmdb_show.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The shows with more than one season listed: series that share a TheTVDB show
/// and say which of its seasons they are, a split season's parts ordered by the
/// episode each starts after. Films, OVAs and specials (season 0) stay titles of
/// their own. A show where two entries claim the same place is several shows
/// under one id (*Da Capo*) or a remake beside its original, so it is left apart
/// rather than guessed at.
fn shows_of(entries: &[&Value]) -> Vec<Vec<ShowPart>> {
    let number = |value: Option<&Value>| ids_of(value).first().and_then(|id| id.parse::<u64>().ok());
    // By TheTVDB show: (season, episodes before it, AniList id).
    let mut shows: BTreeMap<u64, BTreeSet<(u32, u64, u64)>> = BTreeMap::new();
    for entry in entries {
        if !matches!(entry.get("type").and_then(Value::as_str), Some("TV" | "ONA")) {
            continue;
        }
        let season = number(entry.get("season").and_then(|season| season.get("tvdb"))).and_then(|season| u32::try_from(season).ok());
        let Some(season) = season.filter(|season| *season > 0) else { continue };
        let (Some(show), Some(anilist)) = (number(entry.get("tvdb_id")), number(entry.get("anilist_id"))) else { continue };
        let after = number(entry.get("episode_offset").and_then(|offset| offset.get("tvdb"))).unwrap_or(0);
        shows.entry(show).or_default().insert((season, after, anilist));
    }
    let clear =
        |show: &Vec<(u32, u64, u64)>| show.len() > 1 && show.windows(2).all(|pair| (pair[0].0, pair[0].1) != (pair[1].0, pair[1].1));
    shows
        .into_values()
        .map(|show| show.into_iter().collect::<Vec<_>>())
        .filter(clear)
        .map(|show| {
            let of = |season: u32| show.iter().filter(move |entry| entry.0 == season);
            show.iter()
                .map(|&(season, after, anilist)| {
                    let part = of(season).position(|entry| entry.1 == after).and_then(|at| u32::try_from(at + 1).ok());
                    ShowPart { anilist, season, part: part.filter(|_| of(season).count() > 1) }
                })
                .collect()
        })
        .collect()
}

/// The anime of each IMDb title: its film, or its seasons by TheTVDB's count,
/// which is the one the services number episodes by. Extras (season 0) and OVAs
/// the list places nowhere are left out: they are episodes of nothing.
fn places_of(entries: &[&Value]) -> HashMap<String, Vec<Place>> {
    let number = |value: Option<&Value>| ids_of(value).first().and_then(|id| id.parse::<u64>().ok());
    let small = |value: Option<&Value>| number(value).and_then(|number| u32::try_from(number).ok());
    let mut places: HashMap<String, Vec<Place>> = HashMap::new();
    for entry in entries {
        let Some(anilist) = number(entry.get("anilist_id")) else { continue };
        let kind = entry.get("type").and_then(Value::as_str).unwrap_or_default();
        let season = small(entry.get("season").and_then(|season| season.get("tvdb")));
        let film = kind == "MOVIE";
        if !film && (season == Some(0) || (season.is_none() && !matches!(kind, "TV" | "ONA"))) {
            continue;
        }
        let after = small(entry.get("episode_offset").and_then(|offset| offset.get("tvdb"))).unwrap_or(0);
        let place = if film { Place { anilist, season: None, after: 0, film } } else { Place { anilist, season, after, film } };
        for imdb in ids_of(entry.get("imdb_id")).into_iter().filter(|id| id.starts_with("tt")) {
            let known = places.entry(imdb).or_default();
            if !known.contains(&place) {
                known.push(place.clone());
            }
        }
    }
    places
}

/// An id field as the file writes it: a number, a string, a comma list, or a
/// list of any of those.
fn ids_of(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().flat_map(|item| ids_of(Some(item))).collect(),
        Some(Value::Number(number)) => vec![number.to_string()],
        Some(Value::String(text)) => text.split(',').map(str::trim).filter(|id| !id.is_empty()).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// Keeps the set in `dir`, atomically: a crash mid-write must not leave a cut
/// file that the next start reads as the whole list.
pub fn store(dir: &Path, set: &AnimeSet) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let bytes = serde_json::to_vec(set).context("the anime id set")?;
    let temp = dir.join(format!("{FILE}.tmp"));
    let mut file = fs::File::create(&temp).with_context(|| format!("writing {}", temp.display()))?;
    file.write_all(&bytes).and_then(|()| file.sync_all()).with_context(|| format!("writing {}", temp.display()))?;
    drop(file);
    fs::rename(&temp, dir.join(FILE)).with_context(|| format!("replacing {}", dir.join(FILE).display()))
}

/// The kept set and when it was written; `None` when nothing is kept yet.
pub fn load(dir: &Path) -> Result<Option<(AnimeSet, SystemTime)>> {
    let path = dir.join(FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
    };
    let set = serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))?;
    let at = fs::metadata(&path).and_then(|meta| meta.modified()).with_context(|| format!("dating {}", path.display()))?;
    Ok(Some((set, at)))
}

/// The set, from the cache while it is younger than `max_age`, else downloaded
/// and kept. When the download fails a stale cache serves, and when there is
/// none the error is the caller's: this never decides what to do without a
/// list, but it does not fail while any list exists, since a catalogue must not
/// break because a mapping file is down.
pub fn refresh(http: &dyn Transport, dir: &Path, max_age: Duration) -> Result<AnimeSet> {
    let cached = match load(dir) {
        Ok(cached) => cached,
        Err(error) => {
            log::warn!("anime id cache: {error:#}");
            None
        }
    };
    if let Some((set, at)) = &cached {
        if !set.lacks_the_map() && SystemTime::now().duration_since(*at).is_ok_and(|age| age < max_age) {
            return Ok(set.clone());
        }
    }
    match download(http) {
        Ok(set) => {
            if let Err(error) = store(dir, &set) {
                log::warn!("anime id cache not kept: {error:#}");
            }
            Ok(set)
        }
        Err(error) => match cached {
            Some((set, _)) => {
                log::warn!("anime id list not refreshed, using the kept one: {error:#}");
                Ok(set)
            }
            None => Err(error),
        },
    }
}

fn download(http: &dyn Transport) -> Result<AnimeSet> {
    let url = Url::parse(URL).context("the anime id list address")?;
    let body = http.get(&url).context("downloading the anime id list")?;
    AnimeSet::parse(&body)
}

#[cfg(test)]
mod fribb_tests {
    use super::*;

    #[test]
    fn an_imdb_episode_finds_the_anime_entry_it_belongs_to() {
        let set = AnimeSet::parse(
            br#"[{"type":"TV","anilist_id":1535,"mal_id":1535,"kitsu_id":1376,"imdb_id":["tt0877057"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":1,"imdb_id":["tt2"],"season":{"tvdb":1}},
                {"type":"OVA","anilist_id":2,"imdb_id":["tt2"],"season":{"tvdb":0}},
                {"type":"TV","anilist_id":3,"imdb_id":["tt2"],"season":{"tvdb":3}},
                {"type":"TV","anilist_id":4,"imdb_id":["tt2"],"season":{"tvdb":3},"episode_offset":{"tvdb":12}},
                {"type":"TV","anilist_id":21,"imdb_id":["tt3"]},
                {"type":"MOVIE","anilist_id":47,"imdb_id":["tt4"],"season":{"tvdb":0},"episode_offset":{"tvdb":16}},
                {"type":"TV","anilist_id":8,"imdb_id":["tt5"],"season":{"tvdb":1}},
                {"type":"TV","anilist_id":9,"imdb_id":["tt5"],"season":{"tvdb":1}}]"#,
        )
        .unwrap();
        let at = |imdb: &str, season, number| match set.seat(imdb, &TrackedView::Episode { season, number }) {
            Some((id, TrackedView::Episode { season: 1, number })) => Some((id, number)),
            Some((id, _)) => Some((id, 0)),
            None => None,
        };
        assert_eq!(at("tt0877057", 1, 37), Some((1535, 37)));
        assert_eq!((at("tt2", 1, 5), at("tt2", 3, 12), at("tt2", 3, 13)), (Some((1, 5)), Some((3, 12)), Some((4, 1))));
        assert_eq!((at("tt2", 0, 1), at("tt2", 2, 1)), (None, None), "an extra, and a season it does not list");
        assert_eq!((at("tt3", 1, 1100), at("tt3", 2, 1)), (Some((21, 1100)), None), "one entry for the whole show");
        assert_eq!((at("tt4", 1, 1), at("tt4", 1, 2)), (Some((47, 0)), None), "a film kept as a show of one episode");
        assert_eq!(set.seat("tt4", &TrackedView::Movie), Some((47, TrackedView::Movie)));
        assert_eq!(at("tt5", 1, 1), None, "two claim it: no guess");
        assert_eq!(at("tt0944947", 1, 1), None, "no anime");
        assert_eq!(set.seats("tt2"), [(1, Some((1, 0))), (3, Some((3, 0))), (4, Some((3, 12)))]);
        let ids = &set.by_anilist()[&1535];
        assert_eq!((ids.mal, ids.kitsu), (Some(1535), Some(1376)));
    }

    #[test]
    fn fribbs_list_of_entries_gives_imdb_and_tmdb_ids() {
        let file = br#"[{"type":"TV","anilist_id":21,"imdb_id":["tt0388629"],"kitsu_id":12,"themoviedb_id":{"tv":37854}},
            {"type":"MOVIE","anilist_id":199,"imdb_id":["tt0245429","tt1"],"themoviedb_id":{"movie":129}},
            {"type":"OVA","anilist_id":300}]"#;
        let set = AnimeSet::parse(file).unwrap();
        assert!(set.contains_imdb("tt0388629") && set.contains_imdb("tt0245429") && set.contains_imdb("tt1"));
        assert!(set.contains_tmdb("series", 37854) && set.contains_tmdb("movie", 129));
        assert!(!set.contains_tmdb("movie", 37854), "a show's TMDB id is not a film's");
        assert_eq!(set.len(), 5);
        assert_eq!(set.anilist_of("kitsu:12"), Some(21));
        assert_eq!(set.anilist_of("anilist:21"), None, "an AniList id needs no mapping");
        assert_eq!(set.anilist_of("kitsu:999"), None);
    }

    #[test]
    fn a_cache_kept_before_the_map_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let old = AnimeSet { imdb: ["tt1".to_owned()].into(), ..AnimeSet::default() };
        store(dir.path(), &old).unwrap();
        struct List;
        impl Transport for List {
            fn get(&self, _: &Url) -> Result<Vec<u8>> {
                Ok(br#"[{"anilist_id":21,"kitsu_id":12,"mal_id":21,"imdb_id":["tt1"]}]"#.to_vec())
            }
            fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
                Ok(Vec::new())
            }
        }
        let set = refresh(&List, dir.path(), Duration::from_secs(3600)).unwrap();
        assert_eq!(set.anilist_of("mal:21"), Some(21), "the fresh copy carries the map");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A trimmed sample of the real file: entries with anime-database ids only,
    /// one IMDb id, one comma list, and the TMDB keys an older release carried.
    const SAMPLE: &str = r#"{
        "1": {"tvdb_id": 72025, "tvdb_season": 1, "tvdb_epoffset": 0, "mal_id": 290, "anilist_id": 290},
        "7": {"tvdb_epoffset": 0, "imdb_id": "tt0119698", "mal_id": 164, "anilist_id": 164},
        "99": {"imdb_id": "tt0936323,tt0936320", "mal_id": 5, "anilist_id": 5},
        "100": {"imdb_id": "", "tmdb_movie_id": 128, "mal_id": 6},
        "101": {"tmdb_show_id": "31911,31912", "mal_id": 7}
    }"#;

    struct Fake {
        body: Option<&'static str>,
        calls: AtomicUsize,
    }

    impl Fake {
        fn serving(body: &'static str) -> Self {
            Self { body: Some(body), calls: AtomicUsize::new(0) }
        }
        fn down() -> Self {
            Self { body: None, calls: AtomicUsize::new(0) }
        }
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            assert_eq!(url.as_str(), URL);
            self.body.map(|body| body.as_bytes().to_vec()).ok_or_else(|| anyhow::anyhow!("offline"))
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!("the list is a GET")
        }
    }

    #[test]
    fn the_list_is_reduced_to_its_imdb_and_tmdb_ids() {
        let set = AnimeSet::parse(SAMPLE.as_bytes()).unwrap();
        assert!(set.contains_imdb("tt0119698"));
        assert!(set.contains_imdb("tt0936323") && set.contains_imdb("tt0936320"), "a comma list is every id in it");
        assert!(!set.contains_imdb("tt0133093") && !set.contains_imdb(""));
        assert!(set.contains_tmdb("movie", 128) && !set.contains_tmdb("series", 128), "a movie id is not a show's");
        assert!(set.contains_tmdb("series", 31912) && !set.contains_tmdb("movie", 31912));
        assert!(!set.contains_tmdb("anime", 128));
        assert_eq!(set.len(), 6, "three IMDb, one movie, two shows");
    }

    #[test]
    fn a_file_that_is_neither_a_list_nor_an_object_is_refused() {
        assert!(AnimeSet::parse(b"42").is_err());
        assert!(AnimeSet::parse(b"[1]").unwrap().is_empty(), "an entry that is no object names no id");
        assert!(AnimeSet::parse(b"<html>").is_err());
    }

    #[test]
    fn the_cache_round_trips_and_is_small() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_none(), "nothing kept yet");
        let set = AnimeSet::parse(SAMPLE.as_bytes()).unwrap();
        store(&dir.path().join("nested"), &set).unwrap();
        let (back, at) = load(&dir.path().join("nested")).unwrap().unwrap();
        assert_eq!(back, set);
        assert!(at.elapsed().unwrap() < Duration::from_secs(60));
        assert!(!dir.path().join("nested").join(format!("{FILE}.tmp")).exists(), "the temp file is renamed away");
    }

    #[test]
    fn a_fresh_cache_is_used_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let http = Fake::serving(SAMPLE);
        let first = refresh(&http, dir.path(), Duration::from_secs(86_400)).unwrap();
        let second = refresh(&http, dir.path(), Duration::from_secs(86_400)).unwrap();
        assert_eq!(first, second);
        assert_eq!(http.calls(), 1, "the second call is the cache's");
    }

    #[test]
    fn an_old_cache_is_downloaded_again() {
        let dir = tempfile::tempdir().unwrap();
        let http = Fake::serving(SAMPLE);
        refresh(&http, dir.path(), Duration::ZERO).unwrap();
        refresh(&http, dir.path(), Duration::ZERO).unwrap();
        assert_eq!(http.calls(), 2);
    }

    #[test]
    fn a_stale_cache_serves_when_the_download_fails() {
        let dir = tempfile::tempdir().unwrap();
        refresh(&Fake::serving(SAMPLE), dir.path(), Duration::ZERO).unwrap();
        let down = Fake::down();
        let set = refresh(&down, dir.path(), Duration::ZERO).unwrap();
        assert!(set.contains_imdb("tt0119698"));
        assert_eq!(down.calls(), 1, "it was tried first");
    }

    #[test]
    fn no_cache_and_no_download_is_an_error_for_the_caller() {
        let dir = tempfile::tempdir().unwrap();
        assert!(refresh(&Fake::down(), dir.path(), Duration::ZERO).is_err());
        assert!(refresh(&Fake::serving("nope"), dir.path(), Duration::ZERO).is_err(), "a bad body is not kept");
        assert!(load(dir.path()).unwrap().is_none());
    }

    #[test]
    fn a_shows_seasons_are_grouped_in_order_and_an_unclear_show_is_not() {
        let entry = |id: u64, kind: &str, show: u64, season: u64, after: u64| {
            serde_json::json!({"type": kind, "anilist_id": id, "kitsu_id": id + 1000, "tvdb_id": show,
                "season": {"tvdb": season}, "episode_offset": {"tvdb": after}})
        };
        let list = serde_json::json!([
            entry(4, "TV", 7, 3, 12),
            entry(3, "TV", 7, 3, 0),
            entry(1, "TV", 7, 1, 0),
            entry(9, "OVA", 7, 1, 0),
            entry(8, "SPECIAL", 7, 0, 0),
            entry(20, "TV", 8, 1, 0),
            entry(30, "TV", 9, 1, 0),
            entry(31, "TV", 9, 1, 0),
            entry(32, "TV", 9, 2, 0),
            {"type": "TV", "anilist_id": 40, "tvdb_id": 10},
        ]);
        let set = AnimeSet::parse(list.to_string().as_bytes()).unwrap();
        let show = |id: &str| set.show_of(id).iter().map(|part| (part.anilist, part.season, part.part)).collect::<Vec<_>>();
        let whole = [(1, 1, None), (3, 3, Some(1)), (4, 3, Some(2))];
        assert_eq!(show("anilist:4"), whole);
        assert_eq!(show("kitsu:1001"), whole, "found by another database's id too");
        for alone in ["anilist:9", "anilist:8", "anilist:20", "anilist:30", "anilist:32", "anilist:40", "tt1"] {
            assert!(show(alone).is_empty(), "{alone} is a title of its own");
        }
    }
}
