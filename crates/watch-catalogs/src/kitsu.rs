//! Anime Kitsu as a catalog source: the Stremio addon that browses anime.
//!
//! It is an addon like Cinemeta, so it is read the same way: the manifest says
//! which catalogs there are, and a page is one request to one of them. What
//! differs is the vocabulary. Its type is `anime`, which is the tab's kind; the
//! items it lists say `series` or `movie`, and that is what their titles carry.
//! It plays nothing: its items name Stremio as the provider, and an episode is
//! `kitsu:ID:EP`, which the person's own stream addons are asked for.
//!
//! Its lists are one catalog here, [`CATALOG`], and the order picks the list:
//!
//! | List | Order | Notes |
//! |---|---|---|
//! | `kitsu-anime-trending` | Trending | one page of 50, no paging |
//! | `kitsu-anime-popular` | Popular | Kitsu's all-time order |
//! | `kitsu-anime-rating` | Rating | |
//! | `kitsu-anime-airing` | Airing | |
//!
//! It filters by genre only (Trending by nothing), so films or series alone are
//! picked here, from as many pages as it takes to fill one ([`READS`]).
//!
//! `kitsu-anime-list` is the search. It *requires* a search, so it is no order:
//! a request with a search goes to it whatever the order. The
//! `kitsu-anime-last-videos` catalog (a `series` list keyed by the ids the
//! caller has watched) is not browsing and is left out.

use anyhow::Result;
use heronite_watch_addon::addon::{AddonClient, Catalog};
use heronite_watch_core::catalog::{
    CatalogCtx, CatalogDescriptor, CatalogFilter, CatalogPage, CatalogRequest, CatalogSort, CatalogSourceDescriptor, WatchCatalogSource,
};
use heronite_watch_core::title::{ProviderId, Title, TitleKind};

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

/// The one catalog the lists make.
pub const CATALOG: &str = "browse";
/// The order each list stands for, as the tab offers them.
const LISTS: [(CatalogSort, &str); 4] =
    [(CatalogSort::Trending, TRENDING), (CatalogSort::Popular, POPULAR), (CatalogSort::Airing, AIRING), (CatalogSort::Rating, RATING)];
/// How many titles a page of films (or series) alone should have, and how many of
/// Kitsu's pages of 20 may be read for it: about one title in seven is a film.
const ENOUGH: usize = 10;
const READS: usize = 5;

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
        Ok(descriptor_of(&manifest.catalogs).into_iter().collect())
    }

    /// A page of the list the order names; a search always goes to the search list.
    /// A list named by its own id (a feed from before they were one) is read too.
    fn catalog(&self, ctx: &CatalogCtx<'_>, request: &CatalogRequest) -> Result<CatalogPage> {
        if request.kind != KIND {
            return Ok(CatalogPage::default());
        }
        let search = request.search.as_deref().map(str::trim).filter(|search| !search.is_empty());
        let list = match (search, request.catalog.trim()) {
            (Some(_), _) => LIST,
            (None, "" | CATALOG) => LISTS.iter().find(|(sort, _)| *sort == request.sort).map_or(POPULAR, |(_, list)| list),
            (None, named) => named,
        };
        let addon = AddonClient::new(ctx.http, self.manifest)?;
        let genre = request.filter("genre");
        let wanted = request.title_type();
        // Trending is one fixed page: asking past it would be the same 50 again,
        // and a screen that pages on "more" would never stop.
        if list == TRENDING {
            if request.skip > 0 {
                return Ok(CatalogPage::default());
            }
            let mut page = read(&addon, list, &[])?;
            page.more = false;
            page.items.retain(|title| {
                is_type(title, wanted) && genre.is_none_or(|genre| title.genres.iter().any(|known| known.eq_ignore_ascii_case(genre)))
            });
            return Ok(page);
        }
        let mut page = CatalogPage::default();
        for _ in 0..READS {
            let skip = (request.skip + page.consumed).to_string();
            let mut extra: Vec<(&str, &str)> = Vec::new();
            if skip != "0" {
                extra.push(("skip", skip.as_str()));
            }
            match (search, genre) {
                // The search list takes no genre.
                (Some(search), _) => extra.push(("search", search)),
                (None, Some(genre)) => extra.push(("genre", genre)),
                (None, None) => {}
            }
            let next = match read(&addon, list, &extra) {
                Ok(next) => next,
                // What was read already is a page; the next one asks again.
                Err(error) if !page.items.is_empty() => {
                    log::warn!("watch catalogs kitsu: {error:#}");
                    break;
                }
                Err(error) => return Err(error),
            };
            page.items.extend(next.items.into_iter().filter(|title| is_type(title, wanted)));
            page.consumed += next.consumed;
            page.more = next.more;
            if wanted.is_none() || !page.more || page.items.len() >= ENOUGH {
                break;
            }
        }
        Ok(page)
    }
}

/// One of Kitsu's own pages.
fn read(addon: &AddonClient<'_>, list: &str, extra: &[(&str, &str)]) -> Result<CatalogPage> {
    let provider = ProviderId::declared(PLAYS_WITH);
    let items: Vec<Title> = addon.catalog(KIND, list, extra)?.into_iter().map(|preview| preview.into_title(&provider)).collect();
    // Kitsu does not say how many a list holds: an empty page is the end.
    Ok(CatalogPage { more: !items.is_empty(), consumed: items.len() as u32, items })
}

fn is_type(title: &Title, wanted: Option<TitleKind>) -> bool {
    wanted.is_none_or(|kind| title.key.kind == kind)
}

/// The manifest's `anime` lists as one catalog: the orders it has a list for, and
/// the genres they take. `None` when it has none of them.
fn descriptor_of(catalogs: &[Catalog]) -> Option<CatalogDescriptor> {
    let of = |list: &str| catalogs.iter().find(|catalog| catalog.kind == KIND && catalog.id == list);
    let lists: Vec<(CatalogSort, &Catalog)> = LISTS.iter().filter_map(|(sort, list)| Some((*sort, of(list)?))).collect();
    let genres = lists.iter().find_map(|(_, catalog)| {
        let extra = catalog.extra.as_array()?.iter().find(|extra| extra["name"].as_str() == Some("genre"))?;
        let values: Vec<String> = extra["options"].as_array()?.iter().filter_map(|value| value.as_str().map(str::to_owned)).collect();
        (!values.is_empty()).then_some(values)
    });
    let mut filters = vec![CatalogFilter::title_type()];
    filters.extend(genres.map(|values| CatalogFilter { id: "genre".to_owned(), label: "genre".to_owned(), values, required: false }));
    (!lists.is_empty()).then(|| CatalogDescriptor {
        id: CATALOG.to_owned(),
        name: DESCRIPTOR.name.to_owned(),
        kind: KIND.to_owned(),
        sorts: lists.iter().map(|(sort, _)| *sort).collect(),
        filters,
        search: true,
        paging: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};
    use serde_json::Value;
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
        assert_eq!(catalogs.len(), 1, "the search-only list and the series feed of last videos add nothing");
        let catalog = &catalogs[0];
        assert_eq!((catalog.id.as_str(), catalog.name.as_str(), catalog.kind.as_str()), (CATALOG, "Kitsu", "anime"));
        assert_eq!(catalog.sorts, LISTS.map(|(sort, _)| sort));
        assert!(catalog.paging && catalog.search);
        let filters: Vec<&str> = catalog.filters.iter().map(|filter| filter.id.as_str()).collect();
        assert_eq!(filters, ["type", "genre"]);
    }

    /// A list of 3 pages of 20 whose every tenth title is a film.
    struct Pages(Mutex<Vec<String>>);

    impl Transport for Pages {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.0.lock().unwrap().push(url.as_str().to_owned());
            let skip: usize = url.path().split("skip=").nth(1).map_or(0, |skip| skip.trim_end_matches(".json").parse().unwrap());
            let metas: Vec<Value> = (skip..60.min(skip + 20))
                .map(|n| serde_json::json!({"id": format!("kitsu:{n}"), "name": format!("{n}"), "type": if n % 10 == 0 { "movie" } else { "series" }}))
                .collect();
            Ok(serde_json::to_vec(&serde_json::json!({ "metas": metas }))?)
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }

    #[test]
    fn films_alone_are_gathered_from_several_pages_and_the_offset_counts_them_all() {
        let http = Pages(Mutex::new(Vec::new()));
        let credentials = NoCredentials;
        let ctx = CatalogCtx { http: &http, credentials: &credentials, cache: None };
        let mut request = CatalogRequest::first("anime");
        request.filters = vec![("type".into(), "Movie".into())];
        let page = Kitsu::builtin().catalog(&ctx, &request).unwrap();
        let ids: Vec<&str> = page.items.iter().map(|title| title.key.id.as_str()).collect();
        assert_eq!(ids, ["kitsu:0", "kitsu:10", "kitsu:20", "kitsu:30", "kitsu:40", "kitsu:50"]);
        assert_eq!((page.consumed, page.more), (60, false));
        assert_eq!(http.0.lock().unwrap().len(), 4, "until the list ends");

        request.filters = vec![("type".into(), "Series".into())];
        let page = Kitsu::builtin().catalog(&ctx, &request).unwrap();
        assert_eq!((page.items.len(), page.consumed, page.more), (18, 20, true), "one page is enough");
    }

    #[test]
    fn trending_is_one_page_whose_items_are_played_by_stremio_with_their_own_kind() {
        let (page, asked) = page(&CatalogRequest { sort: CatalogSort::Trending, ..CatalogRequest::first("anime") });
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

        let popular = ["https://anime-kitsu.strem.fun/catalog/anime/kitsu-anime-popular.json"];
        assert_eq!(self::page(&CatalogRequest::first("anime")).1, popular, "the default order");
        let mut named = CatalogRequest::first("anime");
        named.catalog = POPULAR.into();
        assert_eq!(self::page(&named).1, popular, "a list by its own id");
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
        let mut request = CatalogRequest { sort: CatalogSort::Trending, ..CatalogRequest::first("anime") };
        request.skip = 50;
        let (page, asked) = page(&request);
        assert!(page.items.is_empty() && !page.more && asked.is_empty());
        let (page, asked) = self::page(&CatalogRequest::first("movie"));
        assert!(page.items.is_empty() && asked.is_empty(), "movies and series are Cinemeta's");
    }
}
