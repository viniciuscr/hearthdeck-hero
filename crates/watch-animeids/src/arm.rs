//! The ARM mapping API: one request turns one known id into all of them.
//!
//! `GET https://arm.haglund.dev/api/v2/ids?source=<db>&id=<n>` answers the
//! anime's ids in every database ARM knows (`null` where it has none), or a
//! `null` body when it does not know the id. Looking up by IMDb id is refused by
//! the API, so only the anime databases are asked.

use anyhow::{Context, Result};
use heronite_watch_core::http::Transport;
use heronite_watch_core::tracker::AnimeIds;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

/// Where ARM lives.
pub const BASE: &str = "https://arm.haglund.dev/api/v2/ids";

/// What ARM knows about one anime: its anime databases' ids, and the IMDb and
/// TMDB ids when it has them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mapping {
    pub anime: AnimeIds,
    pub imdb: Option<String>,
    pub tmdb: Option<u64>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    anilist: Option<u64>,
    #[serde(default)]
    myanimelist: Option<u64>,
    #[serde(default)]
    kitsu: Option<u64>,
    #[serde(default)]
    anidb: Option<u64>,
    #[serde(default)]
    imdb: Option<String>,
    #[serde(default)]
    themoviedb: Option<u64>,
}

/// The ids `known` lacks, filled from ARM: asked by the first id it has, in
/// the order AniList, MyAnimeList, Kitsu, AniDB. An id already known is kept
/// over ARM's. `Ok(None)` when `known` names no database or ARM does not know
/// the anime; an error when ARM could not be asked.
pub fn resolve(http: &dyn Transport, known: &AnimeIds) -> Result<Option<Mapping>> {
    resolve_at(http, BASE, known)
}

/// [`resolve`] against another deployment, for a test.
pub fn resolve_at(http: &dyn Transport, base: &str, known: &AnimeIds) -> Result<Option<Mapping>> {
    let Some((source, id)) = asked_by(known) else { return Ok(None) };
    let mut url = Url::parse(base).context("the ARM address")?;
    url.query_pairs_mut().append_pair("source", source).append_pair("id", &id.to_string());
    let body = http.get(&url).context("asking ARM for an anime's ids")?;
    let value: Value = serde_json::from_slice(&body).context("ARM's answer")?;
    if value.is_null() {
        return Ok(None);
    }
    let answer: Answer = serde_json::from_value(value).context("ARM's answer")?;
    let mut anime = known.clone();
    anime.fill(&AnimeIds { anilist: answer.anilist, mal: answer.myanimelist, kitsu: answer.kitsu, anidb: answer.anidb });
    let imdb = answer.imdb.filter(|imdb| imdb.starts_with("tt"));
    Ok(Some(Mapping { anime, imdb, tmdb: answer.themoviedb }))
}

/// The database and id ARM is asked by.
fn asked_by(known: &AnimeIds) -> Option<(&'static str, u64)> {
    known
        .anilist
        .map(|id| ("anilist", id))
        .or(known.mal.map(|id| ("myanimelist", id)))
        .or(known.kitsu.map(|id| ("kitsu", id)))
        .or(known.anidb.map(|id| ("anidb", id)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        body: &'static str,
        seen: Mutex<Vec<String>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            Ok(self.body.as_bytes().to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
    }

    const ONE_PIECE: &str = r#"{"anidb":69,"anilist":21,"anime-planet":"one-piece","imdb":"tt0388629","kitsu":12,"myanimelist":21,"themoviedb":37854,"thetvdb":81797}"#;

    #[test]
    fn a_kitsu_id_is_filled_with_every_other_database() {
        let fake = Fake { body: ONE_PIECE, seen: Mutex::new(Vec::new()) };
        let known = AnimeIds { kitsu: Some(12), ..AnimeIds::default() };
        let mapping = resolve(&fake, &known).unwrap().unwrap();
        assert_eq!(mapping.anime, AnimeIds { kitsu: Some(12), anilist: Some(21), mal: Some(21), anidb: Some(69) });
        assert_eq!(mapping.imdb.as_deref(), Some("tt0388629"));
        assert_eq!(mapping.tmdb, Some(37854));
        assert_eq!(fake.seen.lock().unwrap()[0], "https://arm.haglund.dev/api/v2/ids?source=kitsu&id=12");
    }

    #[test]
    fn anilist_is_asked_first_and_a_known_id_wins() {
        let fake = Fake { body: ONE_PIECE, seen: Mutex::new(Vec::new()) };
        let known = AnimeIds { anilist: Some(21), kitsu: Some(99), ..AnimeIds::default() };
        let mapping = resolve(&fake, &known).unwrap().unwrap();
        assert_eq!(mapping.anime.kitsu, Some(99), "the id the title carries is kept");
        assert!(fake.seen.lock().unwrap()[0].contains("source=anilist&id=21"));
    }

    #[test]
    fn nothing_known_asks_nothing_and_an_unknown_anime_is_none() {
        let fake = Fake { body: "null", seen: Mutex::new(Vec::new()) };
        assert_eq!(resolve(&fake, &AnimeIds::default()).unwrap(), None);
        assert!(fake.seen.lock().unwrap().is_empty());
        assert_eq!(resolve(&fake, &AnimeIds { mal: Some(1), ..AnimeIds::default() }).unwrap(), None);
    }
}
