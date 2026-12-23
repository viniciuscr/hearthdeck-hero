//! What *describes* a title: the metadata-source contract.
//!
//! Two different things are named differently on purpose. A **media provider**
//! ([`WatchProvider`](crate::provider::WatchProvider): Stremio, YouTube) says
//! where a title comes from and how to play it; a **metadata source**
//! ([`WatchMetadataSource`]: Cinemeta, later a TMDB addon) says what the title
//! is. A source is never given an account, a stream or a player, and a media
//! provider is never asked to describe a title. They have their own registries
//! and, later, their own settings.

use serde::{Deserialize, Serialize};

use crate::http::Transport;
use crate::Result;

/// Which title a source is asked about, and by which media provider it is
/// known. It is also the cache key: a title's details belong to the provider
/// that owns it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleRef {
    /// The media provider that owns the title (`stremio`).
    pub provider: String,
    /// That provider's own id (`tt0133093`).
    pub id: String,
    /// `movie` or `series`.
    pub kind: String,
    /// The title as the library shows it, for a source that searches by name.
    #[serde(default)]
    pub title: String,
    /// The catalog year (`1999`, `2011–2019`), for the same.
    #[serde(default)]
    pub year: Option<String>,
}

impl TitleRef {
    pub fn new(provider: &str, id: &str, kind: &str) -> Self {
        Self { provider: provider.to_owned(), id: id.to_owned(), kind: kind.to_owned(), title: String::new(), year: None }
    }

    /// The same reference with the library's title and year, for a source that
    /// has to search.
    pub fn named(mut self, title: &str, year: Option<&str>) -> Self {
        self.title = title.to_owned();
        self.year = year.map(str::to_owned);
        self
    }

    /// Whether the reference can be asked for at all.
    pub fn is_complete(&self) -> bool {
        !self.provider.is_empty() && !self.id.is_empty() && !self.kind.is_empty()
    }
}

/// What a metadata source is, for the registry and (later) the settings rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetaDescriptor {
    /// Stable id (`cinemeta`); also the value a settings file will store.
    pub id: &'static str,
    /// How a person-facing line names it.
    pub name: &'static str,
    /// The media providers it can be asked about; empty means any.
    pub applies_to: &'static [&'static str],
}

impl MetaDescriptor {
    /// Whether this source can answer for a title of `provider`.
    pub fn covers(&self, provider: &str) -> bool {
        self.applies_to.is_empty() || self.applies_to.contains(&provider)
    }
}

/// What a source may use besides the title: the transport, and its own
/// credentials when it needs a key (TMDB does, Cinemeta does not).
pub struct MetaCtx<'a> {
    pub http: &'a dyn Transport,
    pub credentials: Option<&'a dyn crate::provider::Credentials>,
    /// Every season of the show the title belongs to, itself included, when an
    /// anime database lists them as titles of their own; empty otherwise. A
    /// source that can name them all in the request it already makes fills
    /// [`TitleDetails::entries`].
    pub show: &'a [ShowPart],
}

/// One season of a show that the anime databases list as a title of its own
/// (*Attack on Titan Season 3 Part 2*).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShowPart {
    pub anilist: u64,
    pub season: u32,
    /// Which part of the season, when it was split into several titles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
}

/// A season the page can turn to: which one, and the title it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonEntry {
    pub season: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<u32>,
    pub card: Related,
}

impl<'a> MetaCtx<'a> {
    /// A source with no key to read (Cinemeta, and every test that does not care).
    pub fn new(http: &'a dyn Transport) -> Self {
        Self { http, credentials: None, show: &[] }
    }

    /// A source that reads its own entry from the credential store.
    pub fn with(http: &'a dyn Transport, credentials: &'a dyn crate::provider::Credentials) -> Self {
        Self { http, credentials: Some(credentials), show: &[] }
    }
}

/// What describes a title.
///
/// A source says what a title is; it never browses, streams or plays. The
/// registry (`heronite-watch-metadata`) asks its sources in order and the
/// facade (`heronite-watch`) caches the answer.
pub trait WatchMetadataSource: Send + Sync {
    fn descriptor(&self) -> &MetaDescriptor;

    /// What the source knows about `title`: `None` when it does not serve the
    /// title (a 404), an error when it could not be asked at all.
    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>>;
}

/// Everything a source knows about one title, as the screens show it.
///
/// A source fills what it has; an absent field is not the same as an empty one
/// and the page leaves it out. The protocol's wire shapes stay in the crate
/// that speaks them (`heronite-watch-addon`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TitleDetails {
    /// The source that answered (`cinemeta`); the registry fills it.
    #[serde(default)]
    pub source: String,
    pub id: String,
    pub kind: String,
    pub name: String,
    /// `1999`, or a series' `2011–2019`.
    #[serde(default)]
    pub year: Option<String>,
    /// The first release (`1999-03-31`), as the source prints it.
    #[serde(default)]
    pub released: Option<String>,
    /// `136 min`.
    #[serde(default)]
    pub runtime: Option<String>,
    /// `8.7`, as the source prints it.
    #[serde(default)]
    pub rating: Option<String>,
    /// Whose score `rating` is, as the page names it (`IMDb`, `AniList`). The
    /// registry fills it with the source's name when the source does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rating_source: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub directors: Vec<String>,
    #[serde(default)]
    pub writers: Vec<String>,
    #[serde(default)]
    pub cast: Vec<String>,
    /// The countries of production, split from the source's list.
    #[serde(default)]
    pub countries: Vec<String>,
    #[serde(default)]
    pub awards: Option<String>,
    /// Series only: `Ended`, `Continuing`.
    #[serde(default)]
    pub series_status: Option<String>,
    /// Series only: every episode the source lists, ordered by season and
    /// number. Season 0 (the specials) is not here.
    #[serde(default)]
    pub episodes: Vec<Episode>,
    /// The trailers the sources know, best first. One source's list wins as a
    /// whole: two half-lists stitched together is nobody's order, and an empty
    /// list is what keeps the Trailer tab off the page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trailers: Vec<Trailer>,
    /// Art the source knows, when the library record lacks it.
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    /// `background` is a banner several times wider than tall (AniList's), good
    /// only until a source has a picture shaped like a screen.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background_is_banner: bool,
    #[serde(default)]
    pub logo: Option<String>,
    /// The stills a source knows (TMDB's backdrops), widest first: the film page
    /// draws one to three in its details, and a card of its own when there are
    /// more. The first source that has any fills the set, whole.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
    /// Display-only facts a source knows and the page shows as they come: a
    /// tagline, a budget, a network, where it can be watched. A source that knows
    /// more adds more rows without the page changing.
    #[serde(default)]
    pub extras: Vec<Fact>,
    /// The seasons of the show this title is one of, itself included, when each
    /// is a title of its own (anime). Each keeps its own episodes, progress and
    /// place on a tracker's list; the page turns from one to the other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<SeasonEntry>,
    /// Titles the sources say are alike (Simkl's `similar`, AniList's related
    /// anime), as the rail the page draws. A source that knows none leaves it
    /// empty and the rail with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub similar: Vec<Related>,
    /// Titles people recommend alongside this one (Simkl's community list,
    /// AniList's recommendations). Its entries carry how many people did, which
    /// the rail says.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recommended: Vec<Related>,
}

/// A title a source points at, with just what it takes to draw its card and open
/// it afterwards.
///
/// Keyed by the id Watch resolves the title by — an IMDb id for a film or series
/// from the film catalogues, an anime database id (`anilist:21`, `kitsu:12`) for
/// one from an anime source — so the page can turn one into a library title and
/// open it like any other. A source's own id would need a lookup first, which is
/// the thing a rail cannot afford.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Related {
    /// The id Watch keys the title by (`tt0944947`, `anilist:21`).
    pub id: String,
    /// `movie` or `series`.
    #[serde(default)]
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    /// How many people recommend it: community lists carry it, similar ones do
    /// not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub users: Option<u32>,
    /// The metadata source that gave the card (`simkl`, `anilist`), which is
    /// what its tile says it came from. Absent on an answer from before the
    /// field, or one a test built by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// One display-only fact: a label and its value, and the source that gave it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    /// Stable id (`tagline`, `budget`, `network`): the first source to give one
    /// keeps it, and the screens may order or localize the ids they know.
    pub id: String,
    /// How the row is named when the screens do not know the id.
    pub label: String,
    pub value: String,
    /// The source's id (`tmdb`), for provenance.
    #[serde(default)]
    pub source: String,
}

/// One episode of a series: what the picker row and the stream request need.
///
/// `id` is the addon's own video id (`tt0944947:1:1`): it is what the `stream`
/// resource is asked for and what progress stores as `video_id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub id: String,
    pub season: u32,
    pub number: u32,
    /// The episode's name; empty when the source has none.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub overview: Option<String>,
    /// A 16:9 still, when the source has one.
    #[serde(default)]
    pub thumbnail: Option<String>,
    /// The air date (`2011-04-18`).
    #[serde(default)]
    pub released: Option<String>,
    /// `8.2`, as the source prints it; `0` when it has none.
    #[serde(default)]
    pub rating: Option<String>,
}

impl Episode {
    /// `S1E2`, the label a picker row and the player's title use.
    pub fn code(&self) -> String {
        format!("S{}E{}", self.season, self.number)
    }
}

/// A trailer, teaser or clip a metadata source knows: the page a person opens,
/// a still for the card when the source has one, and what it calls it.
///
/// Neutral on purpose: the film page does not care which source answered, only
/// that *a* source did — an empty list is what hides the Trailer tab.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trailer {
    /// The source's name for it (`Official Trailer`); empty when it has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `trailer`, `teaser`, `clip`… empty when the source does not say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    /// The page to open: a full URL, whatever site the source uses.
    pub url: String,
    /// Wide (16:9) stills for the card, best first. A source offers its best
    /// frame and a smaller one that always exists; the page shows the first that
    /// loads, whole — never a crop of a bar-baked 4:3 thumbnail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stills: Vec<String>,
}

impl TitleDetails {
    /// Fills what this answer has not got from `other`: the first source to fill
    /// a field keeps it, a later one fills only what is still empty, and extras
    /// are joined with the first of each id winning. `source` stays the first
    /// source that answered — the extras carry their own.
    pub fn merge(&mut self, other: TitleDetails) {
        fn blank(value: &Option<String>) -> bool {
            value.as_deref().is_none_or(|value| value.trim().is_empty())
        }
        fn fill(mine: &mut Option<String>, theirs: Option<String>) {
            if blank(mine) {
                *mine = theirs;
            }
        }
        fill(&mut self.year, other.year);
        fill(&mut self.released, other.released);
        fill(&mut self.runtime, other.runtime);
        // The score and whose it is travel together.
        if blank(&self.rating) {
            self.rating = other.rating;
            self.rating_source = other.rating_source;
        }
        fill(&mut self.description, other.description);
        fill(&mut self.awards, other.awards);
        fill(&mut self.series_status, other.series_status);
        fill(&mut self.poster, other.poster);
        // A banner gives way to a real background, whoever answered first.
        let better = self.background_is_banner && !other.background_is_banner && !blank(&other.background);
        if blank(&self.background) || better {
            self.background = other.background;
            self.background_is_banner = other.background_is_banner;
        }
        fill(&mut self.logo, other.logo);
        for (mine, theirs) in [
            (&mut self.genres, other.genres),
            (&mut self.directors, other.directors),
            (&mut self.writers, other.writers),
            (&mut self.cast, other.cast),
            (&mut self.countries, other.countries),
        ] {
            if mine.is_empty() {
                *mine = theirs;
            }
        }
        // One source's episode list is what the picker pages through, not two
        // half-lists stitched together. What the list lacks about an episode (a
        // name, a still) comes from the other's record of that same episode.
        if self.episodes.is_empty() {
            self.episodes = other.episodes;
        } else {
            let mut known: std::collections::HashMap<String, Episode> =
                other.episodes.into_iter().map(|episode| (episode.id.clone(), episode)).collect();
            for episode in &mut self.episodes {
                let Some(theirs) = known.remove(&episode.id) else { continue };
                if episode.name.trim().is_empty() {
                    episode.name = theirs.name;
                }
                fill(&mut episode.overview, theirs.overview);
                fill(&mut episode.thumbnail, theirs.thumbnail);
                fill(&mut episode.released, theirs.released);
                fill(&mut episode.rating, theirs.rating);
            }
        }
        // The same for trailers, and what the page's Trailer tab hangs on.
        if self.trailers.is_empty() {
            self.trailers = other.trailers;
        }
        // A gallery is one source's set, not two half-sets stitched together:
        // the first source that has any is what the page shows.
        if self.images.is_empty() {
            self.images = other.images;
        }
        // The rails are a list, not a single answer: the first source to fill
        // each is what the page shows, and a second one adds the titles it knows
        // that the first did not (one title, one card).
        if self.entries.is_empty() {
            self.entries = other.entries;
        }
        merge_related(&mut self.similar, other.similar);
        merge_related(&mut self.recommended, other.recommended);
        for fact in other.extras {
            if !self.extras.iter().any(|kept| kept.id == fact.id) {
                self.extras.push(fact);
            }
        }
    }

    /// The source's description, or the library's when it has none.
    pub fn description_or<'a>(&'a self, fallback: Option<&'a str>) -> Option<&'a str> {
        self.description.as_deref().filter(|d| !d.trim().is_empty()).or(fallback)
    }

    /// The season numbers the source lists, ascending.
    pub fn seasons(&self) -> Vec<u32> {
        let mut seasons: Vec<u32> = self.episodes.iter().map(|episode| episode.season).collect();
        seasons.sort_unstable();
        seasons.dedup();
        seasons
    }

    /// How many seasons and episodes the source lists.
    pub fn season_count(&self) -> usize {
        self.seasons().len()
    }

    /// How many seasons the show has, for the page to say: the show's own when
    /// each is a title of its own, else the ones this title lists.
    pub fn shown_seasons(&self) -> usize {
        if self.entries.is_empty() {
            return self.season_count();
        }
        self.entries.iter().map(|entry| entry.season).collect::<std::collections::BTreeSet<_>>().len()
    }

    pub fn episode_count(&self) -> usize {
        self.episodes.len()
    }

    /// The episodes of one season, ordered.
    pub fn episodes_of(&self, season: u32) -> impl Iterator<Item = &Episode> {
        self.episodes.iter().filter(move |episode| episode.season == season)
    }

    /// The episode with this video id, when the source lists it.
    pub fn episode_with_id(&self, id: &str) -> Option<&Episode> {
        self.episodes.iter().find(|episode| episode.id == id)
    }

    /// The titles one of the page's two rails draws, in the order the sources
    /// answered.
    pub fn rail(&self, rail: Rail) -> &[Related] {
        match rail {
            Rail::Similar => &self.similar,
            Rail::Community => &self.recommended,
        }
    }
}

/// Which rail a page shows: the titles a source calls alike, or the ones people
/// recommend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rail {
    Similar,
    Community,
}

/// Joins a second source's rail into the first's: one card per title, in the
/// order the sources answered.
fn merge_related(mine: &mut Vec<Related>, theirs: Vec<Related>) {
    for related in theirs {
        if !mine.iter().any(|kept| kept.id == related.id) {
            mine.push(related);
        }
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn fact(id: &str, value: &str, source: &str) -> Fact {
        Fact { id: id.into(), label: id.into(), value: value.into(), source: source.into() }
    }

    #[test]
    fn a_merge_keeps_the_first_answer_and_fills_the_gaps() {
        let mut first = TitleDetails {
            source: "tmdb".into(),
            id: "tt0133093".into(),
            kind: "movie".into(),
            name: "The Matrix".into(),
            runtime: Some("136 min".into()),
            cast: vec!["Keanu Reeves".into()],
            extras: vec![fact("tagline", "Free your mind", "tmdb")],
            ..TitleDetails::default()
        };
        let second = TitleDetails {
            source: "cinemeta".into(),
            id: "tt0133093".into(),
            kind: "movie".into(),
            name: "The Matrix".into(),
            runtime: Some("2h 16m".into()),
            rating: Some("8.7".into()),
            directors: vec!["Lana Wachowski".into(), "Lilly Wachowski".into()],
            extras: vec![fact("tagline", "Welcome to the real world", "cinemeta"), fact("awards", "4 Oscars", "cinemeta")],
            ..TitleDetails::default()
        };

        first.merge(second);

        assert_eq!(first.source, "tmdb", "the record keeps where it came from");
        assert_eq!(first.runtime.as_deref(), Some("136 min"), "the first answer keeps the field");
        assert_eq!(first.rating.as_deref(), Some("8.7"), "and the second fills what was empty");
        assert_eq!(first.directors.len(), 2, "a list the first source lacked is taken whole");
        assert_eq!(first.cast.len(), 1, "a list the first source gave is not replaced");
        let extras: Vec<(&str, &str)> = first.extras.iter().map(|fact| (fact.id.as_str(), fact.source.as_str())).collect();
        assert_eq!(extras, [("tagline", "tmdb"), ("awards", "cinemeta")], "extras are joined, the first of each id winning");
    }

    #[test]
    fn a_banner_gives_way_and_a_score_keeps_its_owner() {
        let some = |text: &str| Some(text.to_owned());
        let mut first = TitleDetails {
            background: some("banner"),
            background_is_banner: true,
            rating: some("8.5"),
            rating_source: some("AniList"),
            ..TitleDetails::default()
        };
        first.merge(TitleDetails { rating: some("8.4"), rating_source: some("Kitsu"), ..TitleDetails::default() });
        assert_eq!(first.background.as_deref(), Some("banner"), "nothing better was offered");
        first.merge(TitleDetails { background: some("wide"), ..TitleDetails::default() });
        assert_eq!((first.background.as_deref(), first.background_is_banner), (Some("wide"), false));
        first.merge(TitleDetails { background: some("other"), ..TitleDetails::default() });
        assert_eq!(first.background.as_deref(), Some("wide"), "a real one is kept");
        assert_eq!((first.rating.as_deref(), first.rating_source.as_deref()), (Some("8.5"), Some("AniList")));
    }

    #[test]
    fn an_episode_is_completed_by_the_other_source_and_none_is_added() {
        let episode = |id: &str, name: &str, still: Option<&str>| Episode {
            id: id.into(),
            season: 1,
            number: 1,
            name: name.into(),
            thumbnail: still.map(str::to_owned),
            ..Episode::default()
        };
        let mut first = TitleDetails { episodes: vec![episode("kitsu:1:1", "", None)], ..TitleDetails::default() };
        first.merge(TitleDetails {
            episodes: vec![episode("kitsu:1:1", "Pilot", Some("still")), episode("kitsu:1:2", "Second", None)],
            ..TitleDetails::default()
        });
        assert_eq!(first.episodes, [episode("kitsu:1:1", "Pilot", Some("still"))]);
    }

    fn related(id: &str) -> Related {
        Related { id: id.into(), kind: "series".into(), name: id.into(), ..Related::default() }
    }

    #[test]
    fn the_two_rails_join_without_repeating_a_title() {
        let mut first = TitleDetails { similar: vec![related("tt1"), related("tt2")], ..TitleDetails::default() };
        first.merge(TitleDetails {
            similar: vec![related("tt2"), related("tt3")],
            recommended: vec![related("tt9")],
            ..TitleDetails::default()
        });
        let ids: Vec<&str> = first.rail(Rail::Similar).iter().map(|related| related.id.as_str()).collect();
        assert_eq!(ids, ["tt1", "tt2", "tt3"], "the first source keeps its order, the second adds what is new");
        assert_eq!(first.rail(Rail::Community).first().map(|related| related.id.as_str()), Some("tt9"));
        assert!(first.similar.iter().all(|related| related.kind == "series"), "a card keeps what the source said it is");
    }

    #[test]
    fn a_similar_list_and_a_community_list_are_not_the_same_rail() {
        let details = TitleDetails { recommended: vec![related("tt2")], ..TitleDetails::default() };
        assert!(details.rail(Rail::Similar).is_empty());
        assert_eq!(details.rail(Rail::Community).len(), 1);
    }

    #[test]
    fn a_blank_field_counts_as_empty() {
        let mut first = TitleDetails { runtime: Some("  ".into()), ..TitleDetails::default() };
        first.merge(TitleDetails { runtime: Some("136 min".into()), ..TitleDetails::default() });
        assert_eq!(first.runtime.as_deref(), Some("136 min"));
    }
}
