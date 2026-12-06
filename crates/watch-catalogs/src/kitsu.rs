//! Anime Kitsu as a catalog source: the Stremio addon that browses anime.
//!
//! It is an addon like Cinemeta, so it is read the same way: the manifest says
//! which catalogs there are, and a page is one request to one of them. What
//! differs is the vocabulary. Its type is `anime`, which is the tab's kind; the
//! items it lists say `series` or `movie`, and that is what their titles carry.
//! It plays nothing: its items name Stremio as the provider, and an episode is
//! `kitsu:ID:EP`, which the person's own stream addons are asked for.
//!
//! Its catalogs and the order each stands for (a chip per order, as Cinemeta's):
//!
//! | Catalog | Order | Notes |
//! |---|---|---|
//! | `kitsu-anime-trending` | Popular | the default; one page of 50, no paging |
//! | `kitsu-anime-popular` | Popular | by id only: Kitsu's all-time order |
//! | `kitsu-anime-rating` | Rating | |
//! | `kitsu-anime-airing` | Newest | what is airing now, the closest it has to "new" |
//!
//! `kitsu-anime-list` is the search. It *requires* a search, so it is no chip:
//! a request with a search goes to it whatever catalog was open. The
//! `kitsu-anime-last-videos` catalog (a `series` list keyed by the ids the
//! caller has watched) is not browsing and is left out.

use anyhow::Result;
use heronite_watch_addon::addon::{AddonClient, Catalog};
use heronite_watch_core::catalog::{
    CatalogCtx, CatalogDescriptor, CatalogFilter, CatalogPage, CatalogRequest, CatalogSort, CatalogSourceDescriptor, WatchCatalogSource,
};
use heronite_watch_core::title::{ProviderId, Title};
use serde_json::Value;

/// Where Anime Kitsu lives: its manifest. Like Cinemeta's, the source keeps its
/// own copy, so it depends on no media provider crate.
pub const MANIFEST: &str = "https://anime-kitsu.strem.fun/manifest.json";
/// The media provider that can play what Kitsu describes.
const PLAYS_WITH: &str = "stremio";
/// The kind of the tab, and of the catalogs the addon declares for it.
const KIND: &str = "anime";

const TRENDING: &str = "kitsu-anime-trending";
const POPULAR: &str = "kitsu-anime-popular";
const RATING: &str = "kitsu-anime-rating";
const AIRING: &str = "kitsu-anime-airing";
/// The catalog that takes the search.
const LIST: &str = "kitsu-anime-list";

const DESCRIPTOR: CatalogSourceDescriptor = CatalogSourceDescriptor { id: "kitsu", name: "Kitsu" };

/// The catalogue of one Anime Kitsu deployment.
pub struct Kitsu {
    manifest: &'static str,
}

impl Kitsu {
    /// A deployment of it, for a test or a mirror.
    pub const fn at(manifest: &'static str) -> Self {
        Self { manifest }
    }

    /// The public Anime Kitsu.
    pub const fn builtin() -> Self {
        Self::at(MANIFEST)
    }
}

impl WatchCatalogSource for Kitsu {
    fn descriptor(&self) -> &CatalogSourceDescriptor {
        &DESCRIPTOR
    }

    fn catalogs(&self, ctx: &CatalogCtx<'_>) -> Result<Vec<CatalogDescriptor>> {
        let mut addon = AddonClient::new(ctx.http, self.manifest)?;
        let manifest = addon.manifest()?;
        Ok(manifest.catalogs.iter().filter_map(descriptor_of).collect())
    }

    /// A page of Kitsu's catalog. The sort picks the catalog when none is named
    /// (`trending`, `rating`, `airing`); a search always goes to the list.
    fn catalog(&self, ctx: &CatalogCtx<'_>, request: &CatalogRequest) -> Result<CatalogPage> {
        if request.kind != KIND {
            return Ok(CatalogPage::default());
        }
        let search = request.search.as_deref().map(str::trim).filter(|search| !search.is_empty());
        let catalog = match (search, request.catalog.trim()) {
            (Some(_), _) => LIST,
            (None, "") => match request.sort {
                CatalogSort::Rating => RATING,
                CatalogSort::Newest => AIRING,
                CatalogSort::Popular | CatalogSort::Title => TRENDING,
            },
            (None, named) => named,
        };
        // Trending is one fixed page: asking past it would be the same 50 again,
        // and a screen that pages on "more" would never stop.
        let pages = catalog != TRENDING;
        if !pages && request.skip > 0 {
            return Ok(CatalogPage::default());
        }
        let addon = AddonClient::new(ctx.http, self.manifest)?;
        let skip = request.skip.to_string();
        let mut extra: Vec<(&str, &str)> = Vec::new();
        if pages && request.skip > 0 {
            extra.push(("skip", skip.as_str()));
        }
        match search {
            Some(search) => extra.push(("search", search)),
            // The list takes no genre; the other pages that do take it as Cinemeta does.
            None if pages => {
                for (id, value) in &request.filters {
                    let value = value.trim();
                    if id == "genre" && !value.is_empty() {
                        extra.push(("genre", value));
                    }
                }
            }
            None => {}
        }
        let provider = ProviderId::declared(PLAYS_WITH);
        let items: Vec<Title> = addon.catalog(KIND, catalog, &extra)?.into_iter().map(|preview| preview.into_title(&provider)).collect();
        // Kitsu does not say how many a catalog holds: an empty page is the end.
        let more = pages && !items.is_empty();
        let consumed = items.len() as u32;
        Ok(CatalogPage { items, more, consumed })
    }
}

/// One manifest catalog as a descriptor, for the `anime` catalogs the tab can
/// page. The list (search only) and anything this build has no order for are left out.
fn descriptor_of(catalog: &Catalog) -> Option<CatalogDescriptor> {
    if catalog.kind != KIND {
        return None;
    }
    let sort = match catalog.id.as_str() {
        TRENDING | POPULAR => CatalogSort::Popular,
        RATING => CatalogSort::Rating,
        AIRING => CatalogSort::Newest,
        _ => return None,
    };
    let extras: &[Value] = catalog.extra.as_array().map_or(&[], Vec::as_slice);
    let filters = extras
        .iter()
        .filter(|extra| extra["name"].as_str() == Some("genre"))
        .filter_map(|extra| {
            let values: Vec<String> = extra["options"]
                .as_array()
                .map(|options| options.iter().filter_map(|value| value.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            (!values.is_empty()).then(|| CatalogFilter {
                id: "genre".to_owned(),
                label: "genre".to_owned(),
                values,
                required: extra["isRequired"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    Some(CatalogDescriptor {
        id: catalog.id.clone(),
        name: catalog.name.clone().unwrap_or_else(|| catalog.id.clone()),
        kind: catalog.kind.clone(),
        sorts: vec![sort],
        filters,
        // Any open catalog can be searched: the search is answered by the list.
        search: true,
        paging: extras.iter().any(|extra| extra["name"].as_str() == Some("skip")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};
    use std::sync::Mutex;
    use url::Url;

    const MANIFEST_BODY: &str = include_str!("../tests/fixtures/kitsu_manifest.json");
    const TRENDING_BODY: &str = include_str!("../tests/fixtures/kitsu_trending.json");

    struct Fake {
        seen: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new() -> Self {
            Self { seen: Mutex::new(Vec::new()) }
        }

        /// The catalog requests asked, without the manifest.
        fn asked(&self) -> Vec<String> {
            self.seen.lock().unwrap().iter().filter(|url| !url.ends_with("manifest.json")).cloned().collect()
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            let body = if url.path().ends_with("manifest.json") { MANIFEST_BODY } else { TRENDING_BODY };
            Ok(body.as_bytes().to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(b"{}".to_vec())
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

    fn page(request: &CatalogRequest) -> (CatalogPage, Vec<String>) {
        let http = Fake::new();
        let credentials = NoCredentials;
        let ctx = CatalogCtx { http: &http, credentials: &credentials, cache: None };
        let page = Kitsu::builtin().catalog(&ctx, request).unwrap();
        (page, http.asked())
    }

    #[test]
    fn the_manifest_decides_the_anime_catalogs_and_their_controls() {
        let http = Fake::new();
        let credentials = NoCredentials;
        let ctx = CatalogCtx { http: &http, credentials: &credentials, cache: None };
        let catalogs = Kitsu::builtin().catalogs(&ctx).unwrap();
        let ids: Vec<(&str, &str)> = catalogs.iter().map(|catalog| (catalog.kind.as_str(), catalog.id.as_str())).collect();
        assert_eq!(
            ids,
            [("anime", TRENDING), ("anime", AIRING), ("anime", POPULAR), ("anime", RATING)],
            "the search-only list and the series feed of last videos are no chips"
        );
        assert_eq!(catalogs[0].sorts, [CatalogSort::Popular]);
        assert!(catalogs[0].filters.is_empty() && !catalogs[0].paging, "trending is one page with no extras");
        let airing = &catalogs[1];
        assert_eq!(airing.sorts, [CatalogSort::Newest]);
        assert!(airing.paging && airing.search);
        assert_eq!(airing.filters[0].id, "genre");
        assert_eq!(catalogs[3].sorts, [CatalogSort::Rating]);
    }

    #[test]
    fn the_default_is_trending_and_its_items_are_played_by_stremio_with_their_own_kind() {
        let (page, asked) = page(&CatalogRequest::first("anime"));
        assert_eq!(asked, ["https://anime-kitsu.strem.fun/catalog/anime/kitsu-anime-trending.json"]);
        assert_eq!(page.items.len(), 2);
        assert!(page.items[0].played_by(&ProviderId::declared(PLAYS_WITH)), "Kitsu describes; Stremio plays");
        assert_eq!(page.items[0].name, "Attack on Titan");
        assert_eq!(page.consumed, 2);
        assert!(!page.more, "trending is a single page");
    }

    #[test]
    fn the_sort_picks_the_catalog_and_the_extras_ride_along() {
        let mut request = CatalogRequest::first("anime");
        request.sort = CatalogSort::Rating;
        request.filters = vec![("genre".into(), "Slice of Life".into())];
        request.skip = 20;
        let (page, asked) = page(&request);
        assert_eq!(asked, ["https://anime-kitsu.strem.fun/catalog/anime/kitsu-anime-rating/skip=20&genre=Slice%20of%20Life.json"]);
        assert!(page.more, "a page with items says another may follow");

        let mut named = CatalogRequest::first("anime");
        named.catalog = POPULAR.into();
        assert_eq!(self::page(&named).1, ["https://anime-kitsu.strem.fun/catalog/anime/kitsu-anime-popular.json"]);
    }

    #[test]
    fn a_search_goes_to_the_list_whatever_catalog_was_open() {
        let mut request = CatalogRequest::first("anime");
        request.catalog = AIRING.into();
        request.search = Some(" one piece ".into());
        request.filters = vec![("genre".into(), "Action".into())];
        let (_, asked) = page(&request);
        assert_eq!(asked, ["https://anime-kitsu.strem.fun/catalog/anime/kitsu-anime-list/search=one%20piece.json"]);
    }

    #[test]
    fn trending_has_no_second_page_and_other_kinds_are_not_asked() {
        let mut request = CatalogRequest::first("anime");
        request.skip = 50;
        let (page, asked) = page(&request);
        assert!(page.items.is_empty() && !page.more && asked.is_empty());
        let (page, asked) = self::page(&CatalogRequest::first("movie"));
        assert!(page.items.is_empty() && asked.is_empty(), "movies and series are Cinemeta's");
    }
}
