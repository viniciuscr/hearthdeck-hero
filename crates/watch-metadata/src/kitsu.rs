//! Anime Kitsu, the Stremio addon, as a Watch metadata source for anime.
//!
//! Same protocol as Cinemeta (`meta/{type}/{id}.json`), a different id space:
//! it answers for `kitsu:`, `anilist:`, `mal:` and `anidb:` ids, and for those
//! alone. An IMDb title is never asked here, so turning the source on costs a
//! film no extra request. Its episodes carry `kitsu:ID:EP` video ids with
//! **absolute** numbers, and the IMDb season and episode beside them: a stream
//! addon may know either, so [`Kitsu::stream_ids`] gives both.

use std::collections::HashMap;

use anyhow::Result;
use heronite_watch_addon::addon::AddonClient;
use heronite_watch_core::http::Transport;
use heronite_watch_core::metadata::{MetaCtx, MetaDescriptor, TitleDetails, TitleRef, WatchMetadataSource};

/// Where Anime Kitsu lives. The source keeps its own copy of the host the
/// catalogue source uses, so neither depends on the other.
pub const MANIFEST: &str = "https://anime-kitsu.strem.fun/manifest.json";

/// The id spaces the addon declares in `idPrefixes`.
const PREFIXES: [&str; 4] = ["kitsu:", "anilist:", "mal:", "anidb:"];

const DESCRIPTOR: MetaDescriptor = MetaDescriptor { id: "kitsu", name: "Kitsu", applies_to: &[] };

/// A source over the Anime Kitsu addon's `meta` resource.
pub struct Kitsu {
    manifest: &'static str,
}

impl Kitsu {
    /// The addon at `manifest`, for a test or a mirror.
    pub const fn at(manifest: &'static str) -> Self {
        Self { manifest }
    }

    /// The public Anime Kitsu.
    pub const fn builtin() -> Self {
        Self::at(MANIFEST)
    }
}

/// The other ids a stream addon may know an anime by.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamIds {
    /// The title's own (`kitsu:43683`, `tt10766468`): what a film is asked by.
    pub title: Vec<String>,
    /// An episode's IMDb id (`tt2560140:3:13`) by its Kitsu one (`kitsu:41982:1`).
    pub episodes: HashMap<String, String>,
}

impl Kitsu {
    /// The ids the addon knows `id` (a title's, of an anime database) by. Empty
    /// for a title it does not have.
    pub fn stream_ids(&self, http: &dyn Transport, kind: &str, id: &str) -> Result<StreamIds> {
        let Some(meta) = AddonClient::new(http, self.manifest)?.meta(kind, id)? else { return Ok(StreamIds::default()) };
        let own = meta.id.filter(|id| id.starts_with("kitsu:"));
        let imdb = meta.imdb_id.and_then(|id| Some(id.as_str()?.to_owned())).filter(|id| id.starts_with("tt"));
        let episodes = meta.videos.into_iter().filter_map(|video| Some((video.id.clone()?, video.imdb_video_id()?))).collect();
        Ok(StreamIds { title: own.into_iter().chain(imdb).collect(), episodes })
    }
}

impl WatchMetadataSource for Kitsu {
    fn descriptor(&self) -> &MetaDescriptor {
        &DESCRIPTOR
    }

    /// The addon's record of an anime id. The details carry the id that was
    /// asked, not the `kitsu:` one the addon answers with for an `anilist:` id:
    /// it is the key the cache and the page know the title by.
    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>> {
        if !PREFIXES.iter().any(|prefix| title.id.starts_with(prefix)) {
            return Ok(None);
        }
        AddonClient::new(ctx.http, self.manifest)?.details(&title.kind, &title.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use url::Url;

    const META: &str = include_str!("../tests/fixtures/kitsu_meta.json");

    struct Fake {
        seen: Mutex<Vec<String>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            Ok(META.as_bytes().to_vec())
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            Err(anyhow::anyhow!("unexpected POST"))
        }
    }

    #[test]
    fn an_anilist_id_is_asked_and_the_episodes_keep_kitsu_ids_and_names() {
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let title = TitleRef::new("stremio", "anilist:21", "series");
        let details = Kitsu::builtin().details(&MetaCtx::new(&fake), &title).unwrap().expect("the fixture answers");
        assert_eq!(*fake.seen.lock().unwrap(), ["https://anime-kitsu.strem.fun/meta/series/anilist:21.json"]);
        assert_eq!(details.id, "anilist:21", "the id that was asked");
        assert_eq!(details.name, "One Piece");
        assert_eq!(details.rating.as_deref(), Some("8.4"));
        assert_eq!(details.episodes.len(), 3);
        let first = &details.episodes[0];
        assert_eq!((first.id.as_str(), first.season, first.number), ("kitsu:12:1", 1, 1));
        assert_eq!(first.name, "I'm Luffy! The Man Who's Gonna Be King of the Pirates!", "Kitsu says `title`, not `name`");
        assert_eq!(first.released.as_deref(), Some("1999-10-20"));
        assert_eq!(details.trailers.len(), 1, "the addon's trailers are read now");
        assert_eq!(details.trailers[0].url, "https://www.youtube.com/watch?v=CmTeYj2FmRc");
        assert_eq!(details.trailers[0].kind, "trailer");
    }

    #[test]
    fn a_title_and_its_episodes_are_known_by_their_imdb_ids_too() {
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        let ids = Kitsu::builtin().stream_ids(&fake, "series", "anilist:21").unwrap();
        assert_eq!(ids.title, ["kitsu:12", "tt0388629"]);
        assert_eq!(ids.episodes.get("kitsu:12:2").map(String::as_str), Some("tt0388629:1:2"));
    }

    #[test]
    fn only_anime_ids_are_asked() {
        let fake = Fake { seen: Mutex::new(Vec::new()) };
        for id in ["tt0388629", "tmdb:603", ""] {
            let title = TitleRef::new("stremio", id, "series");
            assert_eq!(Kitsu::builtin().details(&MetaCtx::new(&fake), &title).unwrap(), None);
        }
        assert!(fake.seen.lock().unwrap().is_empty(), "an IMDb title costs no request");
        for id in ["kitsu:12", "mal:21", "anidb:69"] {
            let title = TitleRef::new("stremio", id, "series");
            assert!(Kitsu::builtin().details(&MetaCtx::new(&fake), &title).unwrap().is_some(), "{id}");
        }
    }
}
