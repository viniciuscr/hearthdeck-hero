//! Simkl as a **metadata** source: what a title is, as its catalog knows it.
//!
//! This is Simkl as a **metadata** source and not a media provider: it asks one
//! title, by the IMDb id the rest of Watch resolves titles by or by an anime
//! database's (`anilist:21`, `kitsu:12`, `mal:21`, `anidb:69`). (Its catalogs are
//! a source of their own — [`crate::catalog`], from the free CDN lists.) Detail
//! lookups are the other thing Simkl exempts from the user token, so this works
//! even signed out: it needs only the app's client id, the same one the sign-in
//! uses.
//!
//! One title costs three requests at most: `/search/id` names Simkl's own id and
//! which of its catalogs the title lives in (`movie`, `tv`, `anime`), the record
//! endpoint answers what the card shows, and a series adds its episode list for
//! the picker. A title Simkl does not know is "no answer", not a fault — another
//! source fills the card.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use url::Url;

use heronite_watch_core::metadata::{
    Episode, Fact, MetaCtx, MetaDescriptor, Related, TitleDetails, TitleRef, Trailer, WatchMetadataSource,
};

use crate::sync::{API, APP_NAME, APP_VERSION};

const DESCRIPTOR: MetaDescriptor = MetaDescriptor { id: "simkl", name: "Simkl", applies_to: &[] };

/// Simkl's image paths are composed through the proxy its own guide recommends.
const IMAGE: &str = "https://wsrv.nl/?url=https://simkl.in";

/// Simkl as a metadata source. Stateless: the details cache keeps what it answers.
#[derive(Clone, Copy, Debug, Default)]
pub struct SimklMeta;

impl WatchMetadataSource for SimklMeta {
    fn descriptor(&self) -> &MetaDescriptor {
        &DESCRIPTOR
    }

    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>> {
        // The databases Simkl maps, by its own names for them. Any other id is no
        // answer, and no reason to ask for a client id.
        let (database, id) = match title.id.trim() {
            imdb if imdb.starts_with("tt") => ("imdb", imdb),
            other => match other.split_once(':') {
                Some((database @ ("anilist" | "kitsu" | "mal" | "anidb"), id)) if id.parse::<u64>().is_ok() => (database, id),
                _ => return Ok(None),
            },
        };
        let client_id = client_id(ctx)?;
        let Some(found) = resolve(ctx, &client_id, database, id)? else {
            // Simkl does not know the title: no answer, not a fault.
            return Ok(None);
        };
        match found.kind.as_str() {
            "movie" => movie(ctx, &client_id, found, title),
            _ => series(ctx, &client_id, found, title),
        }
    }
}

/// The client id this source signs its catalog lookups with: the one stored for
/// the account, else the build's own.
fn client_id(ctx: &MetaCtx<'_>) -> Result<String> {
    let stored = ctx.credentials.and_then(crate::stored_client_id);
    stored.or_else(|| crate::built_in_client_id().map(str::to_owned)).ok_or_else(|| {
        anyhow!("Simkl needs this app's client id: the bootstrap sets it (or a file in ~/.config/hearthdeck/simkl-client-id).")
    })
}

/// What `/redirect` answered: Simkl's id, and which of its catalogs it is in.
struct Found {
    id: u64,
    kind: String,
}

/// Simkl's own id and catalog for a title, resolved through `/redirect`: the
/// endpoint answers a `301` whose `Location` is the Simkl page
/// (`https://simkl.com/tv/17465/game-of-thrones`). That is what its docs
/// recommend — headers only, no JSON — and it needs **no user token**, where
/// `search` does: AUTH V2 puts search behind the account, which is why a
/// `/search/id` lookup answers 401 on a signed-out machine.
fn resolve(ctx: &MetaCtx<'_>, client_id: &str, database: &str, id: &str) -> Result<Option<Found>> {
    let mut url = Url::parse(&format!("{API}/redirect"))?;
    url.query_pairs_mut().extend_pairs([("to", "simkl"), (database, id)]).extend_pairs(params(client_id));
    let Some(location) = ctx.http.get_location(&url).context("Simkl redirect")? else { return Ok(None) };
    Ok(found_in(&location))
}

/// The id and catalog a Simkl page URL names, `None` for a page that is not a
/// title (an authorize page, a search) or a URL this build cannot read.
fn found_in(location: &str) -> Option<Found> {
    let path = Url::parse(location).ok()?.path().to_owned();
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    let kind = match segments.next()? {
        "movies" => "movie",
        "tv" => "tv",
        "anime" => "anime",
        _ => return None,
    };
    let id = segments.next()?.parse().ok()?;
    Some(Found { id, kind: kind.to_owned() })
}

/// A film's page.
fn movie(ctx: &MetaCtx<'_>, client_id: &str, found: Found, title: &TitleRef) -> Result<Option<TitleDetails>> {
    let Some(mut record) = record(ctx, client_id, "movies", found.id)? else { return Ok(None) };
    // Everything the record is borrowed for is read before the fields move into
    // the details.
    let name = name_of(&record, title);
    let released = date_of(record.released.as_deref());
    let runtime = runtime_of(record.runtime);
    let (rating, rating_source) = record.rating().unzip();
    let description = text(record.overview.take());
    let poster = image(record.poster.as_deref(), "posters", crate::catalog::POSTER);
    let background = image(record.fanart.as_deref(), "fanart", crate::catalog::FANART);
    let trailers = trailers(&record);
    let extras = facts(DESCRIPTOR.id, &record);
    let (similar, recommended) = rails(&record);
    Ok(Some(TitleDetails {
        source: DESCRIPTOR.id.to_owned(),
        id: title.id.clone(),
        kind: "movie".to_owned(),
        name,
        year: record.year.map(|year| year.to_string()),
        released,
        runtime,
        rating,
        rating_source,
        entries: Vec::new(),
        description,
        genres: record.genres,
        directors: record.director.into_iter().collect(),
        writers: Vec::new(),
        cast: Vec::new(),
        countries: record.country.into_iter().collect(),
        awards: None,
        series_status: None,
        episodes: Vec::new(),
        poster,
        background,
        background_is_banner: false,
        logo: None,
        // Simkl's record carries one fanart, not a gallery.
        images: Vec::new(),
        trailers,
        extras,
        similar,
        recommended,
    }))
}

/// A series' page, with the episode list the picker needs.
fn series(ctx: &MetaCtx<'_>, client_id: &str, found: Found, title: &TitleRef) -> Result<Option<TitleDetails>> {
    let anime = found.kind == "anime";
    let path = if anime { "anime" } else { "tv" };
    let Some(mut record) = record(ctx, client_id, path, found.id)? else { return Ok(None) };
    let film = anime && title.kind == "movie";
    // An anime record is one season, numbered from 1: its episodes are the ones
    // Kitsu's ids name. Under an IMDb id, which is the whole show's, they would
    // stand for the wrong ones, so they are left to a source that has them all.
    let video_ids = match (anime, record.ids.kitsu) {
        (false, _) => Some(title.id.clone()),
        (true, Some(kitsu)) if !film && !title.id.starts_with("tt") => Some(format!("kitsu:{kitsu}")),
        (true, _) => None,
    };
    let mut episodes = match video_ids {
        Some(ids) => episodes(ctx, client_id, path, found.id, &ids)?,
        None => Vec::new(),
    };
    episodes.sort_by_key(|episode| (episode.season, episode.number));
    let name = name_of(&record, title);
    let year = record.year_start_end.take().or_else(|| record.year.map(|year| year.to_string()));
    let released = date_of(record.first_aired.as_deref());
    let runtime = runtime_of(record.runtime);
    let (rating, rating_source) = record.rating().unzip();
    let description = text(record.overview.take());
    let poster = image(record.poster.as_deref(), "posters", crate::catalog::POSTER);
    let background = image(record.fanart.as_deref(), "fanart", crate::catalog::FANART);
    let series_status = status_of(record.status.as_deref()).filter(|_| !film);
    let trailers = trailers(&record);
    let extras = facts(DESCRIPTOR.id, &record);
    let (similar, recommended) = rails(&record);
    Ok(Some(TitleDetails {
        source: DESCRIPTOR.id.to_owned(),
        id: title.id.clone(),
        kind: if film { "movie" } else { "series" }.to_owned(),
        name,
        year,
        released,
        runtime,
        rating,
        rating_source,
        entries: Vec::new(),
        description,
        genres: record.genres,
        directors: Vec::new(),
        writers: Vec::new(),
        cast: Vec::new(),
        countries: record.country.into_iter().collect(),
        awards: None,
        series_status,
        episodes,
        poster,
        background,
        background_is_banner: false,
        logo: None,
        // Simkl's record carries one fanart, not a gallery.
        images: Vec::new(),
        trailers,
        extras,
        similar,
        recommended,
    }))
}

/// The page's two rails: Simkl's `similar` list and its community
/// recommendations, as cards keyed by the id Watch opens them by: an anime's
/// AniList id (its seasons share one IMDb id, which would open the first), any
/// other's IMDb id.
///
/// A title with no such id is left out — it could not be opened here, and a rail
/// is a list of things to open.
fn rails(record: &Record) -> (Vec<Related>, Vec<Related>) {
    let rail = |list: Option<&Vec<RelatedRecord>>, community: bool| {
        list.into_iter().flatten().filter_map(|item| related_of(item, community)).collect()
    };
    (rail(record.similar.as_ref(), false), rail(record.users_recommendations.as_ref(), true))
}

/// One card of a rail; `None` when Simkl names no id Watch opens or no name.
fn related_of(item: &RelatedRecord, community: bool) -> Option<Related> {
    let ids = item.ids.as_ref()?;
    let anime = item.kind.as_deref() == Some("anime");
    let id = ids.anime().filter(|_| anime).or_else(|| ids.imdb())?;
    let name = item.english.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(item.title.trim());
    if name.is_empty() {
        return None;
    }
    Some(Related {
        id,
        // Watch has two kinds: an anime series is a series.
        kind: if [&item.kind, &item.anime_kind].iter().any(|kind| kind.as_deref() == Some("movie")) { "movie" } else { "series" }
            .to_owned(),
        name: name.to_owned(),
        year: item.year.map(|year| year.to_string()),
        poster: image(item.poster.as_deref(), "posters", crate::catalog::POSTER),
        background: image(item.fanart.as_deref(), "fanart", crate::catalog::FANART),
        // Only the community list says how many people; a similar list has no
        // count to show.
        users: community.then_some(item.users_count).flatten().filter(|users| *users > 0),
        source: Some(DESCRIPTOR.id.into()),
    })
}

/// "148 min", or nothing when Simkl has no length.
fn runtime_of(minutes: Option<u32>) -> Option<String> {
    minutes.filter(|minutes| *minutes > 0).map(|minutes| format!("{minutes} min"))
}

/// One record (`/movies/{id}`, `/tv/{id}`, `/anime/{id}`). Simkl answers an
/// empty body for an id it does not know; that is no answer, not a fault.
fn record(ctx: &MetaCtx<'_>, client_id: &str, path: &str, id: u64) -> Result<Option<Record>> {
    let mut url = Url::parse(&format!("{API}/{path}/{id}"))?;
    url.query_pairs_mut().extend_pairs(params(client_id));
    let body = ctx.http.get(&url).with_context(|| format!("Simkl {path}"))?;
    if body.iter().all(u8::is_ascii_whitespace) || body.is_empty() {
        return Ok(None);
    }
    serde_json::from_slice(&body).with_context(|| format!("Simkl {path}"))
}

/// The episodes of a series, each with the id the stream resource is asked for
/// (`tt0944947:1:1`), as every other source here builds them.
fn episodes(ctx: &MetaCtx<'_>, client_id: &str, path: &str, id: u64, ids: &str) -> Result<Vec<Episode>> {
    let mut url = Url::parse(&format!("{API}/{path}/episodes/{id}"))?;
    url.query_pairs_mut().extend_pairs(params(client_id));
    let body = ctx.http.get(&url).with_context(|| format!("Simkl {path} episodes"))?;
    let found: Vec<EpisodeRecord> = serde_json::from_slice(&body).with_context(|| format!("Simkl {path} episodes"))?;
    Ok(found
        .into_iter()
        // Season 0 is the specials: the picker lists numbered seasons, like the
        // other sources do. An anime's numbered episodes name no season (each
        // season is a record of its own), and its specials say what they are.
        .filter_map(|episode| {
            let numbered = episode.kind.as_deref() != Some("special") && episode.episode > 0;
            let season = episode.season.unwrap_or(u32::from(path == "anime"));
            (numbered && season > 0).then_some((season, episode))
        })
        .map(|(season, episode)| Episode {
            // Kitsu counts within the one season: `kitsu:12:5`.
            id: if path == "anime" { format!("{ids}:{}", episode.episode) } else { format!("{ids}:{season}:{}", episode.episode) },
            season,
            number: episode.episode,
            name: episode.title.unwrap_or_default(),
            overview: text(episode.description),
            thumbnail: image(episode.img.as_deref(), "episodes", "_w.webp"),
            released: date_of(episode.date.as_deref()),
            rating: episode.ratings.and_then(|ratings| score_of(ratings.imdb)),
        })
        .collect())
}

/// The API parameters every catalog call carries.
fn params(client_id: &str) -> [(&'static str, String); 3] {
    [("client_id", client_id.trim().to_owned()), ("app-name", APP_NAME.to_owned()), ("app-version", APP_VERSION.to_owned())]
}

/// The trailers Simkl knows, in its own order (English first, trailers before
/// teasers), each as a YouTube page with its still. The page does not care that
/// they are YouTube's: a `Trailer` is a URL a person opens.
fn trailers(record: &Record) -> Vec<Trailer> {
    let videos = record.trailers.as_deref().unwrap_or_default();
    videos
        .iter()
        .filter_map(|video| {
            let id = video.youtube.trim();
            (!id.is_empty()).then(|| Trailer {
                name: video.name.as_deref().map(str::trim).unwrap_or_default().to_owned(),
                kind: video.kind.as_deref().map(str::trim).unwrap_or_default().to_owned(),
                url: format!("https://www.youtube.com/watch?v={id}"),
                // The wide sizes only: `hqdefault` is 4:3 with black bars baked
                // in, and cropping it is what made the banner look cut. Not every
                // video has a `maxres`, so the small one that always exists backs
                // it up.
                stills: ["maxresdefault", "hq720", "mqdefault"]
                    .iter()
                    .map(|size| format!("https://i.ytimg.com/vi/{id}/{size}.jpg"))
                    .collect(),
            })
        })
        .collect()
}

/// The open facts Simkl knows: what the card shows under its own rows. Only the
/// ones a person would want now — trailers, rankings and the rest are a later
/// slice.
fn facts(source: &str, record: &Record) -> Vec<Fact> {
    let budget = record.budget.filter(|budget| *budget > 0).map(|budget| format!("${budget}"));
    [
        ("network", "Network", record.network.clone()),
        ("certification", "Certification", record.certification.clone()),
        ("budget", "Budget", budget),
        ("original_language", "Original language", record.original_language.clone()),
    ]
    .into_iter()
    .filter_map(|(id, label, value)| {
        let value = value.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())?;
        Some(Fact { id: id.to_owned(), label: label.to_owned(), value, source: source.to_owned() })
    })
    .collect()
}

fn name_of(record: &Record, title: &TitleRef) -> String {
    // Simkl titles an anime in romaji and gives the English name beside it.
    let english = record.en_title.as_deref().map(str::trim).filter(|name| !name.is_empty());
    let name = english.unwrap_or(record.title.trim());
    if name.is_empty() {
        title.title.clone()
    } else {
        name.to_owned()
    }
}

/// Simkl's dates can carry a time and a zone (`2011-04-18T01:00:00-04:00`); the
/// card shows a day.
fn date_of(value: Option<&str>) -> Option<String> {
    let date = value?.trim();
    if date.is_empty() {
        return None;
    }
    Some(date.get(..10).unwrap_or(date).to_owned())
}

/// A series' standing, in the words the film page prints.
fn status_of(status: Option<&str>) -> Option<String> {
    match status?.trim() {
        "" => None,
        "ended" => Some("Ended".to_owned()),
        "continuing" => Some("Continuing".to_owned()),
        other => Some({
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }),
    }
}

/// `poster` and `fanart` are paths, not URLs: composed here the way Simkl's own
/// guide does it.
fn image(path: Option<&str>, kind: &str, size: &str) -> Option<String> {
    let path = path?.trim();
    (!path.is_empty()).then(|| format!("{IMAGE}/{kind}/{path}{size}&q=90"))
}

fn text(value: Option<String>) -> Option<String> {
    value.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())
}

/// The record the card is built from (`MovieDetail` / `ShowDetail`).
#[derive(Deserialize, Default)]
struct Record {
    #[serde(default)]
    title: String,
    /// The English name of an anime, when `title` is not it.
    #[serde(default)]
    en_title: Option<String>,
    #[serde(default)]
    ids: RelatedIds,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default)]
    year_start_end: Option<String>,
    #[serde(default)]
    overview: Option<String>,
    #[serde(default)]
    released: Option<String>,
    #[serde(default)]
    first_aired: Option<String>,
    #[serde(default)]
    runtime: Option<u32>,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    fanart: Option<String>,
    #[serde(default)]
    certification: Option<String>,
    #[serde(default)]
    network: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default)]
    original_language: Option<String>,
    #[serde(default)]
    budget: Option<u64>,
    #[serde(default)]
    director: Option<String>,
    #[serde(default)]
    ratings: Option<Ratings>,
    /// YouTube videos: trailers, teasers, clips. Simkl orders them itself.
    #[serde(default)]
    trailers: Option<Vec<TrailerRecord>>,
    /// Titles Simkl calls alike; the page's "Similar" rail.
    #[serde(default)]
    similar: Option<Vec<RelatedRecord>>,
    /// Titles people recommend alongside this one; the page's "Community" rail.
    #[serde(default)]
    users_recommendations: Option<Vec<RelatedRecord>>,
}

/// One title of a `similar` / `users_recommendations` list: enough for a card,
/// keyed by the IMDb id the rest of Watch resolves titles by.
#[derive(Deserialize)]
struct RelatedRecord {
    #[serde(default)]
    title: String,
    #[serde(rename = "en_title", default)]
    english: Option<String>,
    #[serde(default)]
    year: Option<u32>,
    #[serde(default)]
    poster: Option<String>,
    #[serde(default)]
    fanart: Option<String>,
    /// Simkl's own word for the kind: `movie`, `tv`, `anime`.
    #[serde(rename = "type", default)]
    kind: Option<String>,
    /// What an anime is: `tv`, `movie`, `ova`…
    #[serde(rename = "anime_type", default)]
    anime_kind: Option<String>,
    /// How many people recommend it; only the community list carries it.
    #[serde(default)]
    users_count: Option<u32>,
    #[serde(default)]
    ids: Option<RelatedIds>,
}

/// The ids Simkl knows a title by; it prints the numbers as text.
#[derive(Deserialize, Default)]
struct RelatedIds {
    #[serde(default)]
    imdb: Option<String>,
    #[serde(default, deserialize_with = "number")]
    anilist: Option<u64>,
    #[serde(default, deserialize_with = "number")]
    kitsu: Option<u64>,
    #[serde(default, deserialize_with = "number")]
    mal: Option<u64>,
}

/// A number written as one or as text; anything else is none.
fn number<'de, D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Option<u64>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(from)?;
    Ok(value.and_then(|value| value.as_u64().or_else(|| value.as_str()?.trim().parse().ok())).filter(|id| *id > 0))
}

impl RelatedIds {
    fn imdb(&self) -> Option<String> {
        self.imdb.as_deref().map(str::trim).filter(|id| id.starts_with("tt")).map(str::to_owned)
    }

    /// The id the Anime tab keys the title by: AniList's, else Kitsu's, else MAL's.
    fn anime(&self) -> Option<String> {
        let id = |space: &str, id: Option<u64>| id.map(|id| format!("{space}:{id}"));
        id("anilist", self.anilist).or_else(|| id("kitsu", self.kitsu)).or_else(|| id("mal", self.mal))
    }
}

#[derive(Deserialize)]
struct TrailerRecord {
    #[serde(default)]
    name: Option<String>,
    /// The YouTube video id, not a URL.
    #[serde(default)]
    youtube: String,
    #[serde(rename = "type", default)]
    kind: Option<String>,
}

impl Record {
    /// The IMDb score when Simkl carries one, else its own, with whose it is.
    fn rating(&self) -> Option<(String, String)> {
        let ratings = self.ratings.as_ref()?;
        let named = |score: Option<Score>, name: &str| Some((score_of(score)?, name.to_owned()));
        named(ratings.imdb, "IMDb").or_else(|| named(ratings.simkl, DESCRIPTOR.name))
    }
}

/// A score to one decimal, `None` when there is none.
fn score_of(score: Option<Score>) -> Option<String> {
    score?.rating.filter(|rating| *rating > 0.0).map(|rating| format!("{rating:.1}"))
}

#[derive(Deserialize, Default)]
struct Ratings {
    #[serde(default)]
    imdb: Option<Score>,
    #[serde(default)]
    simkl: Option<Score>,
}

#[derive(Clone, Copy, Deserialize)]
struct Score {
    #[serde(default)]
    rating: Option<f64>,
}

/// One entry of `/tv/episodes/{id}`.
#[derive(Deserialize)]
struct EpisodeRecord {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    description: Option<String>,
    /// Absent on an anime's numbered episodes; 0 is the specials.
    #[serde(default)]
    season: Option<u32>,
    #[serde(default)]
    episode: u32,
    /// `episode` or `special`.
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    ratings: Option<Ratings>,
    #[serde(default)]
    img: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Answers by path, a `Location` for the redirect, and remembers what it was
    /// asked.
    struct Fake {
        location: &'static str,
        answers: HashMap<&'static str, &'static str>,
        seen: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new() -> Self {
            let mut answers = HashMap::new();
            answers.insert(
                "/movies/472214",
                r#"{
                    "title":"Inception","year":2010,"type":"movie","ids":{"simkl":472214},
                    "released":"2010-07-16","runtime":148,"director":"Christopher Nolan",
                    "certification":"PG-13","budget":160000000,
                    "overview":"A thief who steals corporate secrets through dream-sharing.",
                    "genres":["Action","Science Fiction"],"country":"US","original_language":"EN",
                    "poster":"74/74415673dcdc9cdd","fanart":"a0/a0bc38fad2b1ded3",
                    "ratings":{"simkl":{"rating":8.6,"votes":100},"imdb":{"rating":8.8,"votes":200}},
                    "trailers":[{"name":"Official Trailer","youtube":"YoHD9XEInc0","size":1080,"type":"trailer"},
                                {"name":null,"youtube":"","type":"teaser"}],
                    "similar":[
                        {"title":"Interstellar","year":2014,"poster":"11/111","fanart":"22/222","type":"movie",
                         "ids":{"simkl":1,"imdb":"tt0816692","tmdb":"157336"}},
                        {"title":"No IMDb Here","type":"movie","ids":{"simkl":2}},
                        {"title":"","year":2020,"ids":{"imdb":"tt0000001"}},
                        {"title":"Memento","year":2000,"type":"movie","ids":{"imdb":"tt0209144"}}
                    ],
                    "users_recommendations":[
                        {"title":"The Prestige","year":2006,"type":"movie","users_count":42,"users_percent":37,
                         "ids":{"imdb":"tt0482571"}},
                        {"title":"Anime Pick","type":"anime","users_count":0,"ids":{"imdb":"tt9999999"}}
                    ]
                }"#,
            );
            Self { location: "https://simkl.com/movies/472214/inception", answers, seen: Mutex::new(Vec::new()) }
        }

        fn series() -> Self {
            let mut fake = Self::new();
            fake.location = "https://simkl.com/tv/17465/game-of-thrones";
            fake.answers.insert(
                "/tv/17465",
                r#"{
                    "title":"Game of Thrones","year":2011,"type":"show","ids":{"simkl":17465},
                    "year_start_end":"2011–2019","first_aired":"2011-04-17T21:00:00-04:00",
                    "runtime":60,"network":"HBO","status":"ended","country":"US",
                    "genres":["Drama","Fantasy"],"overview":"Noble families vie for the Iron Throne.",
                    "poster":"57/5742576cd8f59fcb0","ratings":{"imdb":{"rating":9.2}}
                }"#,
            );
            fake.answers.insert(
                "/tv/episodes/17465",
                r#"[
                    {"title":"Winter Is Coming","description":"The Starks host the king.","season":1,"episode":1,
                     "img":"54/546b1b0d0dbd0d6a","date":"2011-04-17T21:00:00-04:00","type":"episode"},
                    {"title":"A special","season":0,"episode":1,"type":"episode"},
                    {"title":"The Kingsroad","season":1,"episode":2,"type":"episode"}
                ]"#,
            );
            fake
        }

        fn asked(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            self.answers
                .get(url.path())
                .map(|body| body.as_bytes().to_vec())
                .ok_or_else(|| anyhow!("the fake has no answer for {}", url.path()))
        }
        fn get_location(&self, url: &Url) -> Result<Option<String>> {
            self.seen.lock().unwrap().push(format!("LOCATION {url}"));
            Ok((!self.location.is_empty()).then(|| self.location.to_owned()))
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!("a metadata source reads")
        }
    }

    struct NoCredentials;

    impl Credentials for NoCredentials {
        fn get(&self, _: &str) -> Result<Option<Secret>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &Secret) -> Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    struct WithCredentials(Secret);

    impl Credentials for WithCredentials {
        fn get(&self, provider: &str) -> Result<Option<Secret>> {
            Ok((provider == "simkl").then(|| self.0.clone()))
        }
        fn set(&self, _: &str, _: &Secret) -> Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    fn credentials() -> WithCredentials {
        WithCredentials(Secret::new(serde_json::json!({"clientId": "client-1"})))
    }

    fn title(kind: &str) -> TitleRef {
        TitleRef {
            provider: "stremio".into(),
            id: "tt1375666".into(),
            kind: kind.into(),
            title: "Inception".into(),
            year: Some("2010".into()),
        }
    }

    #[test]
    fn a_film_is_resolved_through_the_redirect_then_read() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = MetaCtx { http: &fake, credentials: Some(&credentials), show: &[] };
        let details = SimklMeta.details(&ctx, &title("movie")).unwrap().expect("the fake answers");
        assert_eq!(details.name, "Inception");
        assert_eq!(details.year.as_deref(), Some("2010"));
        assert_eq!(details.released.as_deref(), Some("2010-07-16"), "a day, not a timestamp");
        assert_eq!(details.runtime.as_deref(), Some("148 min"));
        assert_eq!(details.rating.as_deref(), Some("8.8"), "the IMDb score when Simkl carries one");
        assert_eq!(details.genres, ["Action", "Science Fiction"]);
        assert_eq!(details.directors, ["Christopher Nolan"]);
        assert!(details.description.is_some());
        assert_eq!(details.trailers.len(), 1, "the video without an id is not a page to open");
        let trailer = &details.trailers[0];
        assert_eq!(trailer.name, "Official Trailer");
        assert_eq!(trailer.kind, "trailer");
        assert_eq!(trailer.url, "https://www.youtube.com/watch?v=YoHD9XEInc0");
        assert_eq!(
            trailer.stills,
            [
                "https://i.ytimg.com/vi/YoHD9XEInc0/maxresdefault.jpg",
                "https://i.ytimg.com/vi/YoHD9XEInc0/hq720.jpg",
                "https://i.ytimg.com/vi/YoHD9XEInc0/mqdefault.jpg",
            ],
            "wide sizes only, best first"
        );
        assert_eq!(details.poster.as_deref(), Some("https://wsrv.nl/?url=https://simkl.in/posters/74/74415673dcdc9cdd_m.webp&q=90"));
        assert!(details.background.is_some());
        let facts: Vec<(&str, &str)> = details.extras.iter().map(|fact| (fact.id.as_str(), fact.value.as_str())).collect();
        assert_eq!(
            facts,
            [("network", "HBO"), ("certification", "PG-13"), ("budget", "$160000000"), ("original_language", "EN")]
                .into_iter()
                .filter(|(id, _)| *id != "network")
                .collect::<Vec<_>>(),
            "a film has no network: {facts:?}"
        );
        let asked = fake.asked();
        assert!(asked[0].starts_with("LOCATION https://api.simkl.com/redirect?"), "{}", asked[0]);
        assert!(asked[0].contains("to=simkl") && asked[0].contains("imdb=tt1375666"), "{}", asked[0]);
        assert!(asked[0].contains("client_id=client-1") && asked[0].contains("app-name=hearthdeck-hero"), "{}", asked[0]);
        assert_eq!(asked.len(), 2, "the record is the second call — no search: {asked:?}");
        assert!(asked[1].contains("/movies/472214?"), "{}", asked[1]);
    }

    #[test]
    fn a_series_brings_its_seasons_and_skips_the_specials() {
        let fake = Fake::series();
        let credentials = credentials();
        let ctx = MetaCtx { http: &fake, credentials: Some(&credentials), show: &[] };
        let mut title = title("series");
        title.id = "tt0944947".into();
        title.title = "Game of Thrones".into();
        let details = SimklMeta.details(&ctx, &title).unwrap().expect("the fake answers");
        assert_eq!(details.year.as_deref(), Some("2011–2019"), "the span the card shows");
        assert_eq!(details.released.as_deref(), Some("2011-04-17"));
        assert_eq!(details.series_status.as_deref(), Some("Ended"));
        assert_eq!(details.episodes.len(), 2, "season 0 is not the picker's");
        assert_eq!(details.episodes[0].id, "tt0944947:1:1");
        assert_eq!(details.episodes[0].season, 1);
        assert_eq!(details.episodes[1].number, 2);
        assert!(details.episodes[0].thumbnail.is_some());
        assert_eq!(details.episodes[0].released.as_deref(), Some("2011-04-17"));
        assert_eq!(details.extras.iter().find(|fact| fact.id == "network").map(|fact| fact.value.as_str()), Some("HBO"));
        assert!(fake.asked().iter().any(|url| url.contains("/tv/episodes/17465?")), "{:?}", fake.asked());
    }

    fn attack_on_titan() -> Fake {
        let mut fake = Fake::new();
        fake.location = "https://simkl.com/anime/39687/shingeki-no-kyojin";
        fake.answers.insert(
            "/anime/39687",
            r#"{"title":"Shingeki no Kyojin","en_title":"Attack on Titan","year":2013,"type":"anime","anime_type":"tv",
                "ids":{"simkl":39687,"mal":"16498","imdb":"tt2560140","anilist":"16498","kitsu":"7442"},
                "fanart":"23/23575f8af8a01be","status":"ended","certification":"R",
                "ratings":{"simkl":{"rating":8.7},"mal":{"rating":8.6}},
                "similar":[
                    {"title":"Shingeki no Kyojin Season 2","en_title":"Attack on Titan Season 2","type":"anime","anime_type":"tv",
                     "ids":{"simkl":439744,"anilist":"20958","imdb":"tt2560140"}},
                    {"title":"A film","type":"anime","anime_type":"movie","ids":{"mal":"23777","imdb":"tt3646946"}},
                    {"title":"Live action","type":"movie","ids":{"imdb":"tt2072230"}}]}"#,
        );
        fake.answers.insert(
            "/anime/episodes/39687",
            r#"[{"title":"To You","episode":1,"type":"episode","img":"26/26148581d640c58b8","date":"2013-04-07T01:58:00+09:00",
                 "ratings":{"imdb":{"rating":9.2}}},
                {"title":"That Day","episode":2,"type":"episode"},
                {"title":"Recap","season":0,"episode":1,"type":"special"}]"#,
        );
        fake
    }

    fn anime_details(fake: &Fake, id: &str, kind: &str) -> TitleDetails {
        let credentials = credentials();
        let mut wanted = title(kind);
        wanted.id = id.into();
        SimklMeta.details(&MetaCtx { http: fake, credentials: Some(&credentials), show: &[] }, &wanted).unwrap().expect("the fake answers")
    }

    #[test]
    fn an_anime_is_found_by_its_anime_id_and_numbered_as_kitsu_does() {
        let fake = attack_on_titan();
        let details = anime_details(&fake, "anilist:16498", "series");
        assert!(fake.asked()[0].contains("anilist=16498") && !fake.asked()[0].contains("imdb="), "{:?}", fake.asked());
        assert_eq!(details.id, "anilist:16498", "the page keeps its own id");
        assert_eq!(details.name, "Attack on Titan", "the English name, not the romaji one");
        assert_eq!((details.rating.as_deref(), details.rating_source.as_deref()), (Some("8.7"), Some("Simkl")));
        let episodes: Vec<(&str, u32, u32)> = details.episodes.iter().map(|e| (e.id.as_str(), e.season, e.number)).collect();
        assert_eq!(episodes, [("kitsu:7442:1", 1, 1), ("kitsu:7442:2", 1, 2)], "no season means the first; specials are left out");
        assert_eq!(details.episodes[0].rating.as_deref(), Some("9.2"));
        let similar: Vec<(&str, &str, &str)> =
            details.similar.iter().map(|card| (card.id.as_str(), card.kind.as_str(), card.name.as_str())).collect();
        assert_eq!(
            similar,
            [
                ("anilist:20958", "series", "Attack on Titan Season 2"),
                ("mal:23777", "movie", "A film"),
                ("tt2072230", "movie", "Live action")
            ],
            "a later season is its own card, not the show's shared IMDb id"
        );
    }

    #[test]
    fn a_season_never_stands_for_the_whole_shows_episodes() {
        let fake = attack_on_titan();
        assert!(anime_details(&fake, "tt2560140", "series").episodes.is_empty(), "the IMDb id is every season's");
        let film = anime_details(&attack_on_titan(), "anilist:16498", "movie");
        assert_eq!((film.kind.as_str(), film.episodes.len(), film.series_status), ("movie", 0, None));
        assert_eq!(fake.asked().len(), 2, "and none are asked for");
    }

    #[test]
    fn an_id_of_no_database_simkl_maps_is_not_asked() {
        let fake = Fake::new();
        for id in ["tmdb:12", "kitsu:12:3", "anilist:x", ""] {
            let mut other = title("series");
            other.id = id.into();
            assert_eq!(SimklMeta.details(&MetaCtx::new(&fake), &other).unwrap(), None, "{id}");
        }
        assert!(fake.asked().is_empty());
    }

    #[test]
    fn a_title_simkl_does_not_know_is_no_answer() {
        let mut fake = Fake::new();
        fake.location = "";
        let ctx = MetaCtx { http: &fake, credentials: Some(&credentials()), show: &[] };
        assert_eq!(SimklMeta.details(&ctx, &title("movie")).unwrap(), None);
        assert_eq!(fake.asked().len(), 1, "the record is never asked without an id");
    }

    #[test]
    fn the_redirect_names_the_id_and_the_catalog_it_lives_in() {
        assert_eq!(
            found_in("https://simkl.com/movies/472214/inception").map(|found| (found.id, found.kind)),
            Some((472214, "movie".into()))
        );
        assert_eq!(found_in("https://simkl.com/tv/17465/game-of-thrones").map(|found| found.kind), Some("tv".into()));
        assert_eq!(found_in("https://simkl.com/anime/831411/demon-slayer").map(|found| found.kind), Some("anime".into()));
        assert!(found_in("https://simkl.com/oauth/authorize?x=1").is_none(), "not a title page");
        assert!(found_in("https://simkl.com/tv/not-a-number").is_none());
        assert!(found_in("").is_none());
    }

    #[test]
    fn a_title_without_an_imdb_id_is_not_asked() {
        let fake = Fake::new();
        let ctx = MetaCtx { http: &fake, credentials: Some(&credentials()), show: &[] };
        let mut title = title("movie");
        title.id = "simkl:42".into();
        assert_eq!(SimklMeta.details(&ctx, &title).unwrap(), None);
        assert!(fake.asked().is_empty(), "no request for an id the redirect cannot take");
    }

    #[test]
    fn the_record_carries_simkls_two_rails_as_cards() {
        let http = Fake::new();
        let credentials = credentials();
        let ctx = MetaCtx { http: &http, credentials: Some(&credentials), show: &[] };
        let details = SimklMeta.details(&ctx, &title("movie")).unwrap().unwrap();

        let similar: Vec<(&str, &str, Option<&str>)> =
            details.similar.iter().map(|related| (related.id.as_str(), related.kind.as_str(), related.year.as_deref())).collect();
        assert_eq!(
            similar,
            [("tt0816692", "movie", Some("2014")), ("tt0209144", "movie", Some("2000"))],
            "a title with no IMDb id or no name is no card"
        );
        let poster = details.similar[0].poster.as_deref().unwrap_or_default();
        assert!(poster.contains("posters/11/111_m.webp"), "a portrait poster, like every other Simkl image: {poster}");
        assert_eq!(details.similar[0].users, None, "a similar list has no vote count");

        let recommended: Vec<(&str, Option<u32>)> =
            details.recommended.iter().map(|related| (related.id.as_str(), related.users)).collect();
        assert_eq!(
            recommended,
            [("tt0482571", Some(42)), ("tt9999999", None)],
            "a community card says how many people recommend it, and an anime is a series"
        );
        assert_eq!(details.recommended[1].kind, "series", "Simkl's `anime` is Watch's series");
        assert_eq!(details.recommended[0].kind, "movie");
        assert_eq!(details.similar[0].source.as_deref(), Some("simkl"), "the card's tile says where it came from");
    }

    #[test]
    fn without_a_client_id_it_says_where_one_comes_from() {
        let fake = Fake::new();
        let credentials = NoCredentials;
        let ctx = MetaCtx { http: &fake, credentials: Some(&credentials), show: &[] };
        let error = SimklMeta.details(&ctx, &title("movie")).unwrap_err();
        // With none stored, the build's own is the fallback; a test binary has
        // none, so this is the message a self-built copy shows.
        if crate::built_in_client_id().is_none() {
            assert!(format!("{error:#}").contains("client id"), "{error:#}");
        }
    }
}
