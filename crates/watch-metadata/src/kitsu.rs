//! Anime Kitsu, the Stremio addon, as a Watch metadata source for anime.
//!
//! Same protocol as Cinemeta (`meta/{type}/{id}.json`), a different id space:
//! it answers for `kitsu:`, `anilist:`, `mal:` and `anidb:` ids, and for those
//! alone. An IMDb title is never asked here, so turning the source on costs a
//! film no extra request. Its episodes carry `kitsu:ID:EP` video ids with
//! **absolute** numbers (and the IMDb season and episode beside them, which the
//! protocol reader does not use yet): the id the person's own stream addons are
//! asked for.

use anyhow::Result;
use heronite_watch_addon::addon::AddonClient;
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
    use heronite_watch_core::http::Transport;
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
