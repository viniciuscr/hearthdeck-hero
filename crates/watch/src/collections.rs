//! The Shelf tab's provider rails: what the sources declare, and one rail's page.
//!
//! A collection is a saved query a source answers with its own catalogue, so this
//! is the catalogue facade with a different question — no new network path, no new
//! cache. The person turns rails on in Settings; the tab draws the ones that are on.

use anyhow::Result;
use heronite_data::paths::AppPaths;
use heronite_watch_core::catalog::CatalogCtx;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::title::Title;
use heronite_watch_state::catalog_cache::CatalogIds;
use heronite_watch_state::store::StoreCredentials;

pub use heronite_watch_core::collections::{mark, CollectionDescriptor, CollectionSourceDescriptor, WatchCollectionSource};

/// The collection sources this build has, in the order Settings lists them.
pub fn sources() -> &'static [&'static dyn WatchCollectionSource] {
    heronite_watch_catalogs::collection_sources()
}

/// How Settings names the source `id` (`tmdb` → TMDB), or the id when this build
/// does not have it.
pub fn source_name(id: &str) -> String {
    sources().iter().find(|source| source.descriptor().id == id).map_or_else(|| id.to_owned(), |source| source.descriptor().name.to_owned())
}

/// Every rail the registered sources declare, with the source that answers it.
pub fn descriptors(app: &AppPaths) -> Vec<(String, CollectionDescriptor)> {
    let http = UreqTransport::new();
    descriptors_with(&http, app)
}

/// [`descriptors`] with an injected transport, for tests.
pub fn descriptors_with(http: &dyn Transport, app: &AppPaths) -> Vec<(String, CollectionDescriptor)> {
    let credentials = StoreCredentials::new(app);
    let ids = CatalogIds::at(app);
    let ctx = CatalogCtx { http, credentials: &credentials, cache: Some(&ids) };
    let mut rails = Vec::new();
    for source in heronite_watch_catalogs::collection_sources() {
        match source.collections(&ctx) {
            Ok(declared) => rails.extend(declared.into_iter().map(|rail| (source.descriptor().id.to_owned(), rail))),
            // A source that cannot list its rails (a missing key) is said in the
            // log; the others still declare.
            Err(error) => log::warn!("watch collections {}: {error:#}", source.descriptor().id),
        }
    }
    rails
}

/// The **collection** rails the settings turned on, in the person's order: a
/// `continue:<provider>` id names a provider's own Continue watching instead, and
/// is skipped here (the first page draws those itself). An id this build does not
/// have is skipped, the way every other settings list treats one, and a list that
/// names one rail twice draws it once (it is hand-editable).
pub fn enabled(app: &AppPaths) -> Vec<(String, CollectionDescriptor)> {
    let wanted = heronite_watch_state::settings::read(app).home_rails;
    let declared = descriptors(app);
    let mut rails: Vec<(String, CollectionDescriptor)> = Vec::new();
    for id in &wanted {
        if rails.iter().any(|(_, rail)| rail.id == *id) {
            continue;
        }
        if let Some((source, rail)) = declared.iter().find(|(_, rail)| rail.id == *id) {
            rails.push((source.clone(), rail.clone()));
        }
    }
    rails
}

/// One rail's titles: its rule, asked of the source that declared it.
pub fn rail(app: &AppPaths, source: &str, descriptor: &CollectionDescriptor) -> Result<Vec<Title>> {
    let http = UreqTransport::new();
    rail_with(&http, app, source, descriptor)
}

/// [`rail`] with an injected transport, for tests.
pub fn rail_with(http: &dyn Transport, app: &AppPaths, source: &str, descriptor: &CollectionDescriptor) -> Result<Vec<Title>> {
    Ok(crate::catalog::page_with(http, app, source, &descriptor.rule)?.items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::sync::Mutex;
    use url::Url;

    struct Fake {
        seen: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new() -> Self {
            Self { seen: Mutex::new(Vec::new()) }
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(url.as_str().to_owned());
            // The IMDb id TMDB holds for the title on the page: without it the
            // source drops the result (it could not be played).
            if url.path().contains("external_ids") {
                return Ok(br#"{"id":603,"imdb_id":"tt0133093"}"#.to_vec());
            }
            // `discover` answers `results`, not Cinemeta's `metas`: a `metas` body
            // parses as an empty page, which is what a naive fixture gets.
            Ok(br#"{"page":1,"total_pages":1,"results":[{"id":603,"title":"The Matrix","release_date":"1999-03-31"}]}"#.to_vec())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(b"{}".to_vec())
        }
    }

    fn app(root: &std::path::Path) -> AppPaths {
        AppPaths { config: root.join("config"), cache: root.join("cache") }
    }

    #[test]
    fn tmdb_declares_its_rails_without_a_key_and_without_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Fake::new();
        let rails = descriptors_with(&fake, &app(dir.path()));
        let ids: Vec<&str> = rails.iter().filter(|(source, _)| source == "tmdb").map(|(_, rail)| rail.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                // The two the account answers, declared even signed out: the
                // switch is the person's, and the resolver says what it needs.
                "tmdb:recommended:movie",
                "tmdb:recommended:series",
                "tmdb:top-rated:movie",
                "tmdb:popular:movie",
                "tmdb:top-rated:series",
                "tmdb:popular:series",
            ]
        );
        assert_eq!(rails[0].0, "tmdb", "the source that answers it");
        assert!(fake.seen.lock().unwrap().is_empty(), "declaring costs nothing");
    }

    #[test]
    fn an_anime_rail_is_a_query_its_sources_catalog_declares() {
        for (source, rail) in descriptors_with(&Fake::new(), &app(tempfile::tempdir().unwrap().path())) {
            if rail.kind != "anime" {
                continue;
            }
            assert!(rail.id.starts_with(&format!("{source}:")), "{}", rail.id);
            assert!(heronite_watch_catalogs::find(&source).is_some(), "{source} answers it");
            assert_eq!(rail.rule.kind, "anime");
        }
        let dir = tempfile::tempdir().unwrap();
        let ids: Vec<String> = descriptors_with(&Fake::new(), &app(dir.path())).into_iter().map(|(_, rail)| rail.id).collect();
        for id in ["anilist:trending:anime", "anilist:season:anime", "kitsu:airing:anime", "simkl:trending:anime"] {
            assert!(ids.iter().any(|known| known == id), "{id}");
        }
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn a_rail_is_its_rules_page() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        // Answering a rule needs the source's key; declaring one did not.
        heronite_watch_state::store::write_tmdb_key(&app, "test-key").unwrap();
        let fake = Fake::new();
        let (source, rail) =
            descriptors_with(&fake, &app).into_iter().find(|(_, rail)| rail.id == "tmdb:top-rated:movie").expect("TMDB declares it");

        let items = rail_with(&fake, &app, &source, &rail).unwrap();
        assert_eq!(items.len(), 1, "the page's title, kept because TMDB holds an IMDb id for it");
        assert_eq!(items[0].key.id.as_str(), "tt0133093", "the id the rest of Watch resolves a title by");
        assert_eq!(items[0].name, "The Matrix");
        assert_eq!(items[0].key.kind.as_str(), "movie");
        assert!(items[0].played_by(&heronite_watch_core::title::ProviderId::declared("stremio")), "TMDB describes; Stremio plays");
        assert!(!items[0].rails.is_empty(), "a page's items carry the feed they came from");

        let asked = fake.seen.lock().unwrap().clone();
        let discover = asked.iter().find(|url| url.contains("/discover/movie")).expect("the rule is a discover page");
        assert!(discover.contains("sort_by=vote_average.desc"), "“Top rated” is TMDB's rating order: {discover}");
        assert!(discover.contains("vote_count.gte=200"), "an order over the whole catalogue needs a floor: {discover}");
        assert!(asked.iter().any(|url| url.contains("external_ids")), "and each title is resolved to its IMDb id: {asked:?}");
    }

    #[test]
    fn settings_can_name_a_source_by_its_id() {
        let ids: Vec<&str> = sources().iter().map(|source| source.descriptor().id).collect();
        assert_eq!(ids, ["tmdb", "anilist", "kitsu", "simkl"]);
        assert_eq!(source_name("tmdb"), "TMDB");
        assert_eq!(source_name("gone"), "gone", "an id this build does not have is its own name");
    }

    #[test]
    fn only_the_enabled_rails_are_listed_in_the_persons_order() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let settings = crate::settings::Settings {
            home_rails: vec![
                "tmdb:popular:series".to_owned(),
                "gone".to_owned(),
                "tmdb:top-rated:movie".to_owned(),
                "tmdb:popular:series".to_owned(),
            ],
            ..Default::default()
        };
        crate::settings::write(&app, &settings).unwrap();
        let rails = enabled(&app);
        let ids: Vec<&str> = rails.iter().map(|(_, rail)| rail.id.as_str()).collect();
        assert_eq!(
            ids,
            ["tmdb:popular:series", "tmdb:top-rated:movie"],
            "the order is the person's, unknown ids skipped, and a repeated id drawn once"
        );
    }
}
