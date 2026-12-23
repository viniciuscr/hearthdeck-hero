//! AniList as a **catalogue**: what anime there is to browse.
//!
//! One catalogue and a search on the Anime tab (`kind: "anime"`): trending, airing,
//! popular and the rest are its orders. Each title is keyed by its AniList id
//! (`anilist:N`) under Stremio, which plays it: the Kitsu metadata addon resolves
//! that id to episodes (`kitsu:ID:EP`), and the person's own stream addons answer
//! for those.
//!
//! One request is one page of 50, asked when the person scrolls: this crate never
//! walks the catalogue (AniList's terms forbid hoarding and its limit is 30 a
//! minute while degraded). Adult media is always excluded.
//!
//! `Page.media` takes any `sort` with any mix of filters, so AniList does the work
//! server-side, one request a page.

use anyhow::Result;
use chrono::{Datelike, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use heronite_watch_core::catalog::{
    CatalogCtx, CatalogDescriptor, CatalogFilter, CatalogPage, CatalogRequest, CatalogSort, CatalogSourceDescriptor, WatchCatalogSource,
};
use heronite_watch_core::title::{Art, ProviderId, Title, TitleKey, TitleKind};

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

/// The seasons, as the chip shows them and as AniList's `MediaSeason` names them.
const SEASONS: [(&str, &str); 4] = [("Winter", "WINTER"), ("Spring", "SPRING"), ("Summer", "SUMMER"), ("Fall", "FALL")];
/// The Season value for the one on now, whose year goes with it.
pub const THIS_SEASON: &str = "This season";
/// The formats a series comes in (`MediaFormat` also has MUSIC, MANGA and NOVEL,
/// which are not anime to watch). A film is the type filter's.
const FORMATS: [(&str, &str); 5] = [("TV", "TV"), ("OVA", "OVA"), ("ONA", "ONA"), ("Special", "SPECIAL"), ("TV Short", "TV_SHORT")];
/// The airing states, as `MediaStatus` (CANCELLED and HIATUS are not offered).
const STATUSES: [(&str, &str); 3] = [("Airing", "RELEASING"), ("Finished", "FINISHED"), ("Upcoming", "NOT_YET_RELEASED")];
/// The oldest year the Year filter reaches.
const FIRST_YEAR: i32 = 1960;

/// The one catalogue's id.
pub const CATALOG: &str = "browse";
/// The orders it takes.
const SORTS: [CatalogSort; 6] =
    [CatalogSort::Trending, CatalogSort::Popular, CatalogSort::Airing, CatalogSort::Rating, CatalogSort::Newest, CatalogSort::Title];

/// AniList's `MediaSort` for a sort. Airing is the popular order over what
/// is on now. Title goes by the romaji
/// name: every media has one, while the English one is often null and would
/// sort those first.
fn order_of(sort: CatalogSort) -> &'static str {
    match sort {
        CatalogSort::Trending => "TRENDING_DESC",
        CatalogSort::Popular | CatalogSort::Airing => "POPULARITY_DESC",
        CatalogSort::Rating => "SCORE_DESC",
        CatalogSort::Newest => "START_DATE_DESC",
        CatalogSort::Title => "TITLE_ROMAJI",
    }
}

const QUERY: &str = "query($page:Int,$perPage:Int,$sort:[MediaSort],$search:String,$season:MediaSeason,$seasonYear:Int,$genre:String,\
$format:[MediaFormat],$status:MediaStatus){\
Page(page:$page,perPage:$perPage){pageInfo{hasNextPage} media(type:ANIME,isAdult:false,sort:$sort,search:$search,\
season:$season,seasonYear:$seasonYear,genre:$genre,format_in:$format,status:$status){";

/// AniList as a catalogue source. Stateless.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnilistCatalog;

impl WatchCatalogSource for AnilistCatalog {
    fn descriptor(&self) -> &CatalogSourceDescriptor {
        &DESCRIPTOR
    }

    fn catalogs(&self, _: &CatalogCtx<'_>) -> Result<Vec<CatalogDescriptor>> {
        Ok(vec![CatalogDescriptor {
            id: CATALOG.into(),
            name: DESCRIPTOR.name.into(),
            kind: "anime".into(),
            sorts: SORTS.to_vec(),
            filters: filters_of(Utc::now().date_naive()),
            search: true,
            paging: true,
        }])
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
        if search.is_none() && !matches!(request.catalog.as_str(), "" | CATALOG) {
            return Ok(CatalogPage::default());
        }
        let variables = variables(search, request, Utc::now().date_naive());
        let query = format!("{QUERY}{FIELDS}}}}}}}");
        let data = graphql(ctx.http, None, &query, &variables)?;
        let page: Page = serde_json::from_value(data.get("Page").cloned().unwrap_or(Value::Null))?;
        let consumed = u32::try_from(page.media.len()).unwrap_or(PAGE);
        let items = page.media.iter().filter_map(title_of).collect();
        Ok(CatalogPage { items, more: page.info.has_next_page && consumed > 0, consumed })
    }
}

/// Every filter the catalogue offers.
fn filters_of(today: NaiveDate) -> Vec<CatalogFilter> {
    let filter = |id: &str, label: &str, values: Vec<String>| CatalogFilter { id: id.into(), label: label.into(), values, required: false };
    let labels = |pairs: &[(&str, &str)]| pairs.iter().map(|(label, _)| (*label).to_owned()).collect::<Vec<_>>();
    // Next year first: AniList lists what is announced for it.
    let years = (FIRST_YEAR..=today.year() + 1).rev().map(|year| year.to_string()).collect();
    let mut seasons = labels(&SEASONS);
    seasons.insert(0, THIS_SEASON.to_owned());
    vec![
        CatalogFilter::title_type(),
        filter("genre", "Genre", GENRES.iter().map(|genre| (*genre).to_owned()).collect()),
        filter("year", "Year", years),
        filter("season", "Season", seasons),
        filter("format", "Format", labels(&FORMATS)),
        filter("status", "Status", labels(&STATUSES)),
    ]
}

/// The AniList enum a chosen label stands for; `None` for one this build does not
/// offer, which is then not sent.
fn enum_of(filters: &[(String, String)], id: &str, pairs: &[(&'static str, &'static str)]) -> Option<&'static str> {
    let wanted = filters.iter().find(|(filter, _)| filter == id)?.1.trim();
    pairs.iter().find(|(label, _)| *label == wanted).map(|(_, value)| *value)
}

/// The request's variables. A search ignores the order (it looks across all anime,
/// best match first); the filters narrow both.
fn variables(search: Option<&str>, request: &CatalogRequest, today: NaiveDate) -> Value {
    let mut variables = Map::new();
    variables.insert("perPage".into(), json!(PAGE));
    variables.insert("page".into(), json!(request.skip / PAGE + 1));
    if let Some(search) = search {
        variables.insert("search".into(), json!(search));
        variables.insert("sort".into(), json!(["SEARCH_MATCH"]));
    } else {
        variables.insert("sort".into(), json!([order_of(request.sort)]));
    }
    if let Some(genre) = request.filter("genre").filter(|genre| GENRES.contains(genre)) {
        variables.insert("genre".into(), json!(genre));
    }
    if request.filter("season") == Some(THIS_SEASON) {
        let (season, year) = season_of(today);
        variables.insert("season".into(), json!(season));
        variables.insert("seasonYear".into(), json!(year));
    } else {
        let year = request.filter("year").and_then(|year| year.parse::<i32>().ok());
        if let Some(year) = year.filter(|year| (FIRST_YEAR..=today.year() + 1).contains(year)) {
            variables.insert("seasonYear".into(), json!(year));
        }
        if let Some(season) = enum_of(&request.filters, "season", &SEASONS) {
            variables.insert("season".into(), json!(season));
        }
    }
    // A film has one format, so the type decides before the format does.
    let format = enum_of(&request.filters, "format", &FORMATS);
    match (request.title_type(), format) {
        (Some(TitleKind::Movie), _) => _ = variables.insert("format".into(), json!(["MOVIE"])),
        (_, Some(format)) => _ = variables.insert("format".into(), json!([format])),
        (Some(TitleKind::Series), None) => {
            _ = variables.insert("format".into(), json!(FORMATS.map(|(_, format)| format)));
        }
        (None, None) => {}
    }
    if search.is_none() && request.sort == CatalogSort::Airing {
        variables.insert("status".into(), json!("RELEASING"));
    } else if let Some(status) = enum_of(&request.filters, "status", &STATUSES) {
        variables.insert("status".into(), json!(status));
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
    use heronite_watch_core::title::IdSpace;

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
    fn one_searchable_catalogue_with_every_order_and_filter() {
        let fake = Fake::new(vec![]);
        let ctx = CatalogCtx { http: &fake, credentials: &NoCredentials, cache: None };
        let catalogs = AnilistCatalog.catalogs(&ctx).unwrap();
        assert_eq!(catalogs.len(), 1);
        let catalog = &catalogs[0];
        assert_eq!((catalog.id.as_str(), catalog.name.as_str(), catalog.kind.as_str()), ("browse", "AniList", "anime"));
        assert!(catalog.search && catalog.paging);
        assert_eq!(catalog.sorts, SORTS);
        let ids: Vec<&str> = catalog.filters.iter().map(|filter| filter.id.as_str()).collect();
        assert_eq!(ids, ["type", "genre", "year", "season", "format", "status"]);
        let values = |id: &str| catalog.filters.iter().find(|filter| filter.id == id).unwrap().values.clone();
        assert!(values("genre").contains(&"Slice of Life".to_owned()));
        assert!(!values("genre").contains(&"Hentai".to_owned()), "adult genres are never offered");
        let years = values("year");
        assert_eq!(years.last().map(String::as_str), Some("1960"));
        assert_eq!(years[0].parse::<i32>().unwrap(), Utc::now().year() + 1, "next year first");
        assert_eq!(values("season"), ["This season", "Winter", "Spring", "Summer", "Fall"]);
        assert_eq!(values("format"), ["TV", "OVA", "ONA", "Special", "TV Short"]);
        assert_eq!(values("status"), ["Airing", "Finished", "Upcoming"]);
    }

    #[test]
    fn films_and_series_are_told_apart_by_format() {
        let format = |filters: &[(&str, &str)]| browse(CatalogSort::Popular, filters).get("format").cloned();
        assert_eq!(format(&[]), None, "both, unless one is chosen");
        assert_eq!(format(&[("type", "Movie")]), Some(json!(["MOVIE"])));
        assert_eq!(format(&[("type", "Series")]), Some(json!(["TV", "OVA", "ONA", "SPECIAL", "TV_SHORT"])));
        assert_eq!(format(&[("type", "Series"), ("format", "ONA")]), Some(json!(["ONA"])));
        assert_eq!(format(&[("type", "Movie"), ("format", "ONA")]), Some(json!(["MOVIE"])));
    }

    #[test]
    fn airing_is_the_popular_order_over_what_is_on() {
        let vars = browse(CatalogSort::Airing, &[("status", "Finished")]);
        assert_eq!((vars["sort"].clone(), vars["status"].clone()), (json!(["POPULARITY_DESC"]), json!("RELEASING")));
        assert!(browse(CatalogSort::Popular, &[]).get("status").is_none());
    }

    fn browse(sort: CatalogSort, filters: &[(&str, &str)]) -> Value {
        let mut asked = request("browse", 0);
        asked.sort = sort;
        asked.filters = filters.iter().map(|(id, value)| ((*id).to_owned(), (*value).to_owned())).collect();
        variables(None, &asked, NaiveDate::from_ymd_opt(2026, 12, 6).unwrap())
    }

    #[test]
    fn browse_sends_the_sort_it_was_asked_for() {
        assert_eq!(browse(CatalogSort::Trending, &[])["sort"], json!(["TRENDING_DESC"]));
        assert_eq!(browse(CatalogSort::Popular, &[])["sort"], json!(["POPULARITY_DESC"]));
        assert_eq!(browse(CatalogSort::Rating, &[])["sort"], json!(["SCORE_DESC"]));
        assert_eq!(browse(CatalogSort::Newest, &[])["sort"], json!(["START_DATE_DESC"]));
        assert_eq!(browse(CatalogSort::Title, &[])["sort"], json!(["TITLE_ROMAJI"]));
    }

    #[test]
    fn every_browse_filter_reaches_the_query_variables_and_costs_one_request() {
        let fake = Fake::new(vec![Reply::ok(PAGE_FIXTURE)]);
        let mut asked = request("browse", 0);
        asked.sort = CatalogSort::Rating;
        asked.filters = [("genre", "Action"), ("year", "2020"), ("season", "Fall"), ("format", "TV Short"), ("status", "Airing")]
            .iter()
            .map(|(id, value)| ((*id).to_owned(), (*value).to_owned()))
            .collect();
        ask(&fake, &asked);
        assert_eq!(fake.requests(), 1);
        let vars = fake.variables(0);
        assert_eq!(vars["sort"], json!(["SCORE_DESC"]));
        assert_eq!(vars["genre"], "Action");
        assert_eq!(vars["seasonYear"], 2020);
        assert_eq!(vars["season"], "FALL");
        assert_eq!(vars["format"], json!(["TV_SHORT"]));
        assert_eq!(vars["status"], "RELEASING");
        let query = fake.query(0);
        assert!(query.contains("format_in:$format") && query.contains("status:$status") && query.contains("seasonYear:$seasonYear"));
    }

    #[test]
    fn a_filter_value_that_is_not_offered_is_not_sent() {
        let vars = browse(
            CatalogSort::Popular,
            &[("year", "1959"), ("season", "Monsoon"), ("format", "MANGA"), ("status", "RELEASING"), ("genre", "Hentai"), ("year", "abc")],
        );
        for key in ["seasonYear", "season", "format", "status", "genre"] {
            assert!(vars.get(key).is_none(), "{key} was sent: {vars}");
        }
        assert!(browse(CatalogSort::Popular, &[("year", "2099")]).get("seasonYear").is_none(), "beyond next year");
        assert_eq!(browse(CatalogSort::Popular, &[("year", "2027")])["seasonYear"], 2027, "next year is offered");
    }

    #[test]
    fn a_page_maps_to_titles_and_skip_to_a_page_number() {
        let fake = Fake::new(vec![Reply::ok(PAGE_FIXTURE)]);
        let page = ask(&fake, &CatalogRequest { sort: CatalogSort::Trending, ..request("browse", 100) });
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
        let page = ask(&fake, &request("browse", 0));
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
        let page = ask(&fake, &request("browse", 0));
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
        let mut asked = request("browse", 0);
        asked.filters = vec![("year".into(), "2010".into()), ("season".into(), THIS_SEASON.into())];
        let vars = variables(None, &asked, day(12, 6));
        assert_eq!(vars["season"], "FALL");
        assert_eq!(vars["seasonYear"], 2026, "its own year, whatever Year says");
    }

    #[test]
    fn a_search_ignores_the_catalogue_order_and_keeps_the_genre() {
        let mut asked = request("browse", 50);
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
        let mut asked = request("browse", 0);
        asked.filters = vec![("genre".into(), "Hentai".into())];
        let vars = variables(None, &asked, NaiveDate::from_ymd_opt(2026, 1, 1).unwrap());
        assert!(vars.get("genre").is_none());
    }

    #[test]
    fn another_kind_or_an_unknown_catalogue_asks_nothing() {
        let fake = Fake::new(vec![]);
        let mut movies = request("browse", 0);
        movies.kind = "movie".into();
        assert!(ask(&fake, &movies).items.is_empty());
        assert!(ask(&fake, &request("stale", 0)).items.is_empty());
        assert_eq!(fake.requests(), 0);
    }
}
