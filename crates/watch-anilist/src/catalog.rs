//! AniList as a **catalogue**: what anime there is to browse.
//!
//! Four catalogues (trending, popular, top rated, this season) and a search, all
//! on the Anime tab (`kind: "anime"`). Each title is keyed by its AniList id
//! (`anilist:N`) under Stremio, which plays it: the Kitsu metadata addon resolves
//! that id to episodes (`kitsu:ID:EP`), and the person's own stream addons answer
//! for those.
//!
//! One request is one page of 50, asked when the person scrolls: this crate never
//! walks the catalogue (AniList's terms forbid hoarding and its limit is 30 a
//! minute while degraded). Adult media is always excluded.

use anyhow::Result;
use chrono::{Datelike, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use heronite_watch_core::catalog::{
    CatalogCtx, CatalogDescriptor, CatalogFilter, CatalogPage, CatalogRequest, CatalogSort, CatalogSourceDescriptor, WatchCatalogSource,
};
use heronite_watch_core::title::{Art, ProviderId, Title, TitleKey};

use crate::client::graphql;
use crate::media::{Media, FIELDS};

/// The media provider that can play what AniList describes (AniList plays nothing).
const PLAYS_WITH: &str = "stremio";
/// AniList's page size limit; the catalogue always asks for a full one.
pub const PAGE: u32 = 50;

const DESCRIPTOR: CatalogSourceDescriptor = CatalogSourceDescriptor { id: "anilist", name: "AniList" };

/// AniList's genres, fixed: the live `GenreCollection` also lists Hentai, which
/// this app never offers, and a request for the list would cost one of 30.
const GENRES: [&str; 18] = [
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Horror",
    "Mahou Shoujo",
    "Mecha",
    "Music",
    "Mystery",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Supernatural",
    "Thriller",
];

/// One catalogue: its id, how its chip is named, and the order it is read in.
struct Shelf {
    id: &'static str,
    name: &'static str,
    sort: CatalogSort,
    /// AniList's `MediaSort`.
    order: &'static str,
}

const SHELVES: [Shelf; 4] = [
    Shelf { id: "trending", name: "Trending", sort: CatalogSort::Popular, order: "TRENDING_DESC" },
    Shelf { id: "popular", name: "Popular", sort: CatalogSort::Popular, order: "POPULARITY_DESC" },
    Shelf { id: "top", name: "Top rated", sort: CatalogSort::Rating, order: "SCORE_DESC" },
    Shelf { id: "season", name: "This season", sort: CatalogSort::Newest, order: "START_DATE_DESC" },
];

const QUERY: &str = "query($page:Int,$perPage:Int,$sort:[MediaSort],$search:String,$season:MediaSeason,$seasonYear:Int,$genre:String){\
Page(page:$page,perPage:$perPage){pageInfo{hasNextPage} media(type:ANIME,isAdult:false,sort:$sort,search:$search,\
season:$season,seasonYear:$seasonYear,genre:$genre){";

/// AniList as a catalogue source. Stateless.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnilistCatalog;

impl WatchCatalogSource for AnilistCatalog {
    fn descriptor(&self) -> &CatalogSourceDescriptor {
        &DESCRIPTOR
    }

    fn catalogs(&self, _: &CatalogCtx<'_>) -> Result<Vec<CatalogDescriptor>> {
        let genre = CatalogFilter {
            id: "genre".into(),
            label: "Genre".into(),
            values: GENRES.iter().map(|genre| (*genre).to_owned()).collect(),
            required: false,
        };
        Ok(SHELVES
            .iter()
            .map(|shelf| CatalogDescriptor {
                id: shelf.id.into(),
                name: shelf.name.into(),
                kind: "anime".into(),
                sorts: vec![shelf.sort],
                filters: vec![genre.clone()],
                search: true,
                paging: true,
            })
            .collect())
    }

    /// One page. `skip` becomes AniList's page number; `consumed` is what the
    /// page held, so the caller's next `skip` lands on the next page.
    fn catalog(&self, ctx: &CatalogCtx<'_>, request: &CatalogRequest) -> Result<CatalogPage> {
        if request.kind != "anime" {
            // The wrong tab, or a request from another build: no titles rather
            // than someone else's list.
            return Ok(CatalogPage::default());
        }
        let search = request.search.as_deref().map(str::trim).filter(|query| !query.is_empty());
        let shelf = SHELVES.iter().find(|shelf| shelf.id == request.catalog);
        if shelf.is_none() && search.is_none() {
            return Ok(CatalogPage::default());
        }
        let variables = variables(shelf, search, request, Utc::now().date_naive());
        let query = format!("{QUERY}{FIELDS}}}}}}}");
        let data = graphql(ctx.http, None, &query, &variables)?;
        let page: Page = serde_json::from_value(data.get("Page").cloned().unwrap_or(Value::Null))?;
        let consumed = u32::try_from(page.media.len()).unwrap_or(PAGE);
        let items = page.media.iter().filter_map(title_of).collect();
        Ok(CatalogPage { items, more: page.info.has_next_page && consumed > 0, consumed })
    }
}

/// The request's variables. A search ignores the chosen catalogue's order and
/// its season (it looks across all anime, best match first); a genre narrows
/// both.
fn variables(shelf: Option<&Shelf>, search: Option<&str>, request: &CatalogRequest, today: NaiveDate) -> Value {
    let mut variables = Map::new();
    variables.insert("perPage".into(), json!(PAGE));
    variables.insert("page".into(), json!(request.skip / PAGE + 1));
    if let Some(search) = search {
        variables.insert("search".into(), json!(search));
        variables.insert("sort".into(), json!(["SEARCH_MATCH"]));
    } else if let Some(shelf) = shelf {
        variables.insert("sort".into(), json!([shelf.order]));
        if shelf.id == "season" {
            let (season, year) = season_of(today);
            variables.insert("season".into(), json!(season));
            variables.insert("seasonYear".into(), json!(year));
        }
    }
    let genre = request.filters.iter().find(|(id, _)| id == "genre").map(|(_, value)| value.trim());
    if let Some(genre) = genre.filter(|genre| GENRES.contains(genre)) {
        variables.insert("genre".into(), json!(genre));
    }
    Value::Object(variables)
}

/// AniList's season for a day: winter is January to March, and so on.
pub fn season_of(day: NaiveDate) -> (&'static str, i32) {
    let season = match day.month() {
        1..=3 => "WINTER",
        4..=6 => "SPRING",
        7..=9 => "SUMMER",
        _ => "FALL",
    };
    (season, day.year())
}

#[derive(Default, Deserialize)]
struct Page {
    #[serde(default, rename = "pageInfo")]
    info: PageInfo,
    #[serde(default)]
    media: Vec<Media>,
}

#[derive(Default, Deserialize)]
struct PageInfo {
    #[serde(default, rename = "hasNextPage")]
    has_next_page: bool,
}

/// One media as a catalogue title; `None` for one with no name or id.
fn title_of(media: &Media) -> Option<Title> {
    let name = media.name()?;
    if media.id == 0 || media.adult {
        return None;
    }
    let provider = ProviderId::declared(PLAYS_WITH);
    let key = TitleKey::of_source(media.kind(), &format!("anilist:{}", media.id), &provider);
    let mut title = Title::new(key, &name).plays(provider);
    title.release = media.year();
    title.released = media.released();
    title.art = Art { poster: media.poster(), background: media.background(), logo: None };
    title.description = media.text();
    title.genres = media.genre_list();
    Some(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::fake::{Fake, Reply};
    use heronite_watch_core::provider::{Credentials, Secret};
    use heronite_watch_core::title::{IdSpace, TitleKind};

    const PAGE_FIXTURE: &str = include_str!("../tests/fixtures/page.json");

    struct NoCredentials;

    impl Credentials for NoCredentials {
        fn get(&self, _: &str) -> heronite_watch_core::Result<Option<Secret>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &Secret) -> heronite_watch_core::Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> heronite_watch_core::Result<()> {
            Ok(())
        }
    }

    fn ask(fake: &Fake, request: &CatalogRequest) -> CatalogPage {
        let ctx = CatalogCtx { http: fake, credentials: &NoCredentials, cache: None };
        AnilistCatalog.catalog(&ctx, request).unwrap()
    }

    fn request(catalog: &str, skip: u32) -> CatalogRequest {
        CatalogRequest { kind: "anime".into(), catalog: catalog.into(), skip, ..CatalogRequest::default() }
    }

    #[test]
    fn four_catalogues_all_anime_all_searchable_with_a_genre() {
        let fake = Fake::new(vec![]);
        let ctx = CatalogCtx { http: &fake, credentials: &NoCredentials, cache: None };
        let catalogs = AnilistCatalog.catalogs(&ctx).unwrap();
        let ids: Vec<_> = catalogs.iter().map(|catalog| catalog.id.as_str()).collect();
        assert_eq!(ids, ["trending", "popular", "top", "season"]);
        assert!(catalogs.iter().all(|catalog| catalog.kind == "anime" && catalog.search && catalog.paging));
        assert_eq!(catalogs[2].sorts, [CatalogSort::Rating]);
        assert_eq!(catalogs[3].sorts, [CatalogSort::Newest]);
        assert!(catalogs[0].filters[0].values.contains(&"Slice of Life".to_owned()));
        assert!(!catalogs[0].filters[0].values.contains(&"Hentai".to_owned()), "adult genres are never offered");
    }

    #[test]
    fn a_page_maps_to_titles_and_skip_to_a_page_number() {
        let fake = Fake::new(vec![Reply::ok(PAGE_FIXTURE)]);
        let page = ask(&fake, &request("trending", 100));
        assert_eq!(page.consumed, 3);
        assert!(page.more);
        assert_eq!(fake.variables(0)["page"], 3, "skip 100 of 50 per page is the third page");
        assert_eq!(fake.variables(0)["perPage"], 50);
        assert_eq!(fake.variables(0)["sort"], json!(["TRENDING_DESC"]));
        assert!(fake.query(0).contains("isAdult:false"));
        assert_eq!(fake.tokens.lock().unwrap()[0], None, "reads carry no token");
        let first = &page.items[0];
        assert_eq!(first.name, "Overgeared");
        assert_eq!(first.key.kind, TitleKind::Series, "an ONA is a series");
        assert_eq!(first.key.id.as_str(), "anilist:212888");
        assert!(matches!(&first.key.id.space, IdSpace::Provider(provider) if provider.as_str() == "stremio"));
        assert!(first.played_by(&ProviderId::declared("stremio")));
        assert!(first.art.poster.as_deref().unwrap().contains("anilist"));
        assert!(!first.genres.is_empty());
    }

    #[test]
    fn the_description_loses_its_html() {
        let fake = Fake::new(vec![Reply::ok(PAGE_FIXTURE)]);
        let page = ask(&fake, &request("trending", 0));
        let blue_box = &page.items[2];
        let text = blue_box.description.as_deref().unwrap();
        assert!(!text.contains('<') && !text.contains("<br>"), "{text}");
        assert!(text.starts_with("The second season of Ao no Hako."), "{text}");
    }

    #[test]
    fn a_film_is_a_movie_and_a_missing_english_name_falls_back() {
        let body = r#"{"data":{"Page":{"pageInfo":{"hasNextPage":false},"media":[
            {"id":5,"title":{"romaji":"Eiga","english":null,"userPreferred":"Eiga (pref)"},"format":"MOVIE","startDate":{"year":2020,"month":null,"day":null}},
            {"id":6,"title":{"romaji":"Rooma","english":null,"userPreferred":null},"format":"TV","seasonYear":2019},
            {"id":7,"title":{"romaji":null,"english":null,"userPreferred":null},"format":"TV"}]}}}"#;
        let fake = Fake::new(vec![Reply::ok(body)]);
        let page = ask(&fake, &request("popular", 0));
        assert_eq!(page.consumed, 3, "a dropped row is still paged through");
        assert_eq!(page.items.len(), 2);
        assert!(!page.more);
        assert_eq!(page.items[0].key.kind, TitleKind::Movie);
        assert_eq!(page.items[0].name, "Eiga (pref)");
        assert_eq!(page.items[0].release.as_deref(), Some("2020"));
        assert_eq!(page.items[1].name, "Rooma");
        assert_eq!(page.items[1].release.as_deref(), Some("2019"));
    }

    #[test]
    fn this_season_is_computed_from_the_date() {
        let day = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        assert_eq!(season_of(day(1, 1)), ("WINTER", 2026));
        assert_eq!(season_of(day(3, 31)), ("WINTER", 2026));
        assert_eq!(season_of(day(4, 1)), ("SPRING", 2026));
        assert_eq!(season_of(day(8, 15)), ("SUMMER", 2026));
        assert_eq!(season_of(day(12, 6)), ("FALL", 2026));
        let vars = variables(SHELVES.iter().find(|s| s.id == "season"), None, &request("season", 0), day(12, 6));
        assert_eq!(vars["season"], "FALL");
        assert_eq!(vars["seasonYear"], 2026);
        assert_eq!(vars["sort"], json!(["START_DATE_DESC"]));
    }

    #[test]
    fn a_search_ignores_the_catalogue_order_and_season_and_keeps_the_genre() {
        let mut asked = request("season", 50);
        asked.search = Some("  bleach ".into());
        asked.filters = vec![("genre".into(), "Action".into())];
        let fake = Fake::new(vec![Reply::ok(PAGE_FIXTURE)]);
        ask(&fake, &asked);
        let vars = fake.variables(0);
        assert_eq!(vars["search"], "bleach");
        assert_eq!(vars["sort"], json!(["SEARCH_MATCH"]));
        assert_eq!(vars["page"], 2);
        assert_eq!(vars["genre"], "Action");
        assert!(vars.get("season").is_none());
    }

    #[test]
    fn a_genre_that_is_not_offered_is_not_sent() {
        let mut asked = request("top", 0);
        asked.filters = vec![("genre".into(), "Hentai".into())];
        let vars = variables(SHELVES.iter().find(|s| s.id == "top"), None, &asked, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert!(vars.get("genre").is_none());
        assert_eq!(vars["sort"], json!(["SCORE_DESC"]));
    }

    #[test]
    fn another_kind_or_an_unknown_catalogue_asks_nothing() {
        let fake = Fake::new(vec![]);
        let mut movies = request("trending", 0);
        movies.kind = "movie".into();
        assert!(ask(&fake, &movies).items.is_empty());
        assert!(ask(&fake, &request("stale", 0)).items.is_empty());
        assert_eq!(fake.requests(), 0);
    }
}
