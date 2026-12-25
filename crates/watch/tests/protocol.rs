//! End-to-end protocol tests against fixtures and a fake transport. No test
//! here reaches the network.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::{anyhow, Result};
use serde_json::Value;
use url::Url;

use heronite_watch::playback;
use heronite_watch_addon::addon::{AddonClient, StreamAnswer};
use heronite_watch_core::auth::AuthKey;
use heronite_watch_core::http::{HttpStatus, Transport};
use heronite_watch_core::provider::{Ctx, StreamOrigin, WatchProvider};
use heronite_watch_core::types::{MovieProgress, StreamChoice};
use heronite_watch_state::store;
use heronite_watch_state::store::StoreCredentials;
use heronite_watch_stremio::account::{addon_collection, create_link, read_link, LinkPoll};
use heronite_watch_stremio::datastore::{continue_watching, probe_put, write_progress, DatastoreClient, Probe};
use heronite_watch_stremio::endpoints::Endpoints;
use heronite_watch_stremio::streaming::StreamingServer;
use heronite_watch_stremio::Stremio;

const HASH: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";
/// The collection's second addon: the deployment is gone and answers 404
/// to everything.
const GONE: &str = "gone.example";

struct Fake {
    calls: Mutex<Vec<(String, Option<Value>)>>,
    /// How often the gone addon's stream endpoint was asked.
    gone_streams: AtomicUsize,
}

impl Fake {
    fn new() -> Self {
        Self { calls: Mutex::new(Vec::new()), gone_streams: AtomicUsize::new(0) }
    }

    fn body(&self, suffix: &str) -> Value {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .find(|(path, body)| path.ends_with(suffix) && body.is_some())
            .and_then(|(_, body)| body.clone())
            .unwrap_or_else(|| panic!("no request body ending in {suffix}"))
    }
}

impl Transport for Fake {
    fn get(&self, url: &Url) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push((url.path().to_owned(), None));
        if url.host_str() == Some(GONE) {
            self.gone_streams.fetch_add(1, Ordering::Relaxed);
            return Err(HttpStatus::new(url, 404).into());
        }
        let body = match url.path() {
            "/api/create" => include_str!("fixtures/link_create.json"),
            "/api/read" => include_str!("fixtures/link_linked.json"),
            path if path.ends_with("/manifest.json") => include_str!("fixtures/manifest.json"),
            path if path.ends_with("/settings") => include_str!("fixtures/settings.json"),
            path if path.contains("/catalog/") => include_str!("fixtures/catalog_top.json"),
            path if path.contains("/stream/") => include_str!("fixtures/streams.json"),
            other => return Err(anyhow!("unexpected GET path {other}")),
        };
        Ok(body.as_bytes().to_vec())
    }

    fn post_json(&self, url: &Url, body: &Value) -> Result<Vec<u8>> {
        self.calls.lock().unwrap().push((url.path().to_owned(), Some(body.clone())));
        if url.path().ends_with("addonCollectionGet") {
            Ok(include_str!("fixtures/addon_collection.json").as_bytes().to_vec())
        } else if url.path().ends_with("datastorePut") {
            Ok(br#"{"result":{"success":true}}"#.to_vec())
        } else {
            Ok(include_str!("fixtures/datastore.json").as_bytes().to_vec())
        }
    }
}

#[test]
fn link_flow_returns_a_code_and_a_session_key() {
    let fake = Fake::new();
    let base = Url::parse("https://link.stremio.com").unwrap();
    let offer = create_link(&fake, &base).unwrap();
    assert_eq!(offer.code, "GYWV");
    assert_eq!(offer.link, "https://link.stremio.com/GYWV");
    assert!(offer.qrcode.is_some());
    assert!(matches!(read_link(&fake, &base, "GYWV").unwrap(), LinkPoll::Linked(_)));
}

#[test]
fn the_library_keeps_unknown_fields_and_continue_watching_works() {
    let fake = Fake::new();
    let endpoints = Endpoints::default();
    let client = DatastoreClient::new(&fake, &endpoints, AuthKey::new("test-session-key"));
    let items = client.get_all().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "tt26657236");
    assert_eq!(items[0].extra.get("futureTop"), Some(&Value::Bool(true)));
    assert_eq!(items[0].state.extra.get("futureState"), Some(&Value::from(7)));
    assert_eq!(continue_watching(&items).len(), 1);

    client.put(&items).unwrap();
    let body = fake.body("datastorePut");
    assert_eq!(body["collection"], "libraryItem");
    assert_eq!(body["authKey"], "test-session-key");
    assert_eq!(body["changes"][0]["_id"], "tt26657236");
    assert_eq!(body["changes"][0]["futureTop"], true);
}

#[test]
fn an_addon_keeps_its_configured_path_and_parses_streams() {
    let fake = Fake::new();
    let mut client = AddonClient::new(&fake, "https://streams.example.invalid/options=quality/manifest.json").unwrap();
    let manifest = client.manifest().unwrap();
    assert_eq!(manifest.id, "org.example.streams");
    assert!(manifest.has_resource("stream"));

    let StreamAnswer::Streams(streams) = client.stream("movie", "tt26657236").unwrap() else {
        panic!("the fixture serves streams");
    };
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].addon, "org.example.streams");
    assert_eq!(streams[0].info_hash.as_deref(), Some(HASH));
    assert_eq!(streams[0].file_idx, Some(0));
    assert_eq!(streams[0].seeders, Some(123));
    assert_eq!(streams[0].size_bytes, Some(1_500_000_000));
    assert!(fake.calls.lock().unwrap().iter().any(|(path, _)| path.starts_with("/options=quality/stream/")));
}

#[test]
fn the_streaming_server_creates_a_torrent_and_builds_the_stream_url() {
    let fake = Fake::new();
    let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
    assert_eq!(server.base_url().unwrap().as_str(), "http://127.0.0.1:11470/");
    server.create(HASH, &[], None).unwrap();
    assert_eq!(fake.body("/create")["torrent"]["infoHash"], HASH);
    let url = StreamingServer::stream_url(&Url::parse("http://127.0.0.1:11470/").unwrap(), HASH, Some(1)).unwrap();
    assert_eq!(url.as_str(), format!("http://127.0.0.1:11470/{HASH}/1"));
}

#[test]
fn the_account_addon_collection_keeps_stream_addons() {
    let fake = Fake::new();
    let endpoints = Endpoints::default();
    let addons = addon_collection(&fake, &endpoints.api, &AuthKey::new("test-session-key")).unwrap();
    assert_eq!(addons.len(), 2);
    assert!(addons.iter().all(|addon| addon.serves("stream")));
    assert_eq!(addons[0].transport_url, "https://streams.example.invalid/manifest.json");
    assert_eq!(addons[1].transport_url, "https://gone.example/manifest.json");
}

#[test]
fn streams_come_from_the_accounts_installed_addons() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    store::write_auth(&app, &AuthKey::new("test-session-key")).unwrap();
    let streams = playback::streams_with(&fake, &app, "stremio", "movie", "tt26657236").unwrap();
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].info_hash.as_deref(), Some(HASH));
    assert_eq!(streams[0].addon, "Example Streams");
    assert!(fake.calls.lock().unwrap().iter().any(|(path, _)| path.contains("/stream/movie/")));
}

#[test]
fn an_addon_that_404s_has_no_streams_and_is_not_a_fault() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    store::write_auth(&app, &AuthKey::new("test-session-key")).unwrap();

    // The collection holds Example Streams and an addon whose deployment is gone:
    // the gone addon's 404 must not cost the person Example Streams's stream.
    let streams = playback::streams_with(&fake, &app, "stremio", "movie", "tt26657236").unwrap();
    assert_eq!(fake.gone_streams.load(Ordering::Relaxed), 1, "the gone addon was asked");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].info_hash.as_deref(), Some(HASH));
    assert_eq!(streams[0].addon, "Example Streams");
}

#[test]
fn streams_need_a_linked_account() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    assert!(playback::streams_with(&fake, &app, "stremio", "movie", "tt26657236").is_err());
}

#[test]
fn progress_writes_the_full_record_and_the_probe_is_a_no_op() {
    let fake = Fake::new();
    let endpoints = Endpoints::default();
    let client = DatastoreClient::new(&fake, &endpoints, AuthKey::new("test-session-key"));
    let progress = MovieProgress {
        provider: "stremio".into(),
        id: "tt26657236".into(),
        position_ms: 100,
        duration_ms: 200,
        updated_at: chrono::Utc::now(),
        finished: false,
        video_id: None,
        imdb: None,
        episodes: Default::default(),
        ..Default::default()
    };
    let item = write_progress(&client, &progress, "Backrooms", "movie").unwrap();
    assert_eq!(item.id, "tt26657236");
    assert_eq!(item.state.time_offset, 100);
    let body = fake.body("datastorePut");
    assert_eq!(body["changes"][0]["futureTop"], true);
    assert_eq!(body["changes"][0]["state"]["timeOffset"], 100);
    assert_eq!(probe_put(&client).unwrap(), Probe::Verified { items: 1 });
}

#[test]
fn a_new_progress_record_is_named_for_the_title_and_never_for_its_id() {
    let fake = Fake::new();
    let endpoints = Endpoints::default();
    let client = DatastoreClient::new(&fake, &endpoints, AuthKey::new("test-session-key"));
    let progress = MovieProgress {
        provider: "stremio".into(),
        id: "tt35538033".into(),
        position_ms: 100,
        duration_ms: 200,
        updated_at: chrono::Utc::now(),
        ..Default::default()
    };
    let item = write_progress(&client, &progress, "Resident Evil", "movie").unwrap();
    assert_eq!(item.id, "tt35538033");
    assert_eq!(item.name, "Resident Evil", "the record names the film, not its id");
    let body = fake.body("datastorePut");
    assert_eq!(body["changes"][0]["name"], "Resident Evil");
    assert_eq!(body["changes"][0]["type"], "movie");

    let show = MovieProgress { id: "tt0944947".into(), video_id: Some("tt0944947:1:2".into()), ..progress };
    let item = write_progress(&client, &show, "A Show", "series").unwrap();
    assert_eq!(item.kind, "series", "a show is never created as a movie");
}

#[test]
fn stremio_resolves_a_direct_url_as_remote_and_a_torrent_through_the_service() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    let credentials = StoreCredentials::new(&app);
    let ctx = Ctx { http: &fake, credentials: &credentials };

    let direct = StreamChoice { url: Some("https://debrid.example/film".into()), ..StreamChoice::default() };
    let resolved = Stremio.resolve(&ctx, &direct, None).unwrap();
    assert_eq!(resolved.origin, StreamOrigin::Remote);
    assert_eq!(resolved.url.as_str(), "https://debrid.example/film");

    let torrent = StreamChoice { info_hash: Some(HASH.into()), file_idx: Some(1), ..StreamChoice::default() };
    let resolved = Stremio.resolve(&ctx, &torrent, None).unwrap();
    assert_eq!(resolved.origin, StreamOrigin::LocalService);
    assert!(resolved.origin.allows(&resolved.url), "{}", resolved.url);
}

#[test]
fn stremio_reads_the_progress_of_a_title_from_the_datastore() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    store::write_auth(&app, &AuthKey::new("test-session-key")).unwrap();
    let credentials = StoreCredentials::new(&app);
    let ctx = Ctx { http: &fake, credentials: &credentials };

    let progress = Stremio.read_progress(&ctx, "tt26657236").unwrap().expect("the record exists");
    assert_eq!(progress.provider, "stremio");
    assert_eq!(progress.id, "tt26657236");
    assert_eq!(progress.position_ms, 2_271_644);
    assert_eq!(progress.duration_ms, 6_628_768);
    assert_eq!(progress.video_id.as_deref(), Some("tt26657236"));
    assert!(!progress.finished);
    assert!(Stremio.read_progress(&ctx, "tt_nope").unwrap().is_none());
}

#[test]
fn stremio_browses_nothing_but_its_own_continue_watching() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    store::write_auth(&app, &AuthKey::new("test-session-key")).unwrap();
    let credentials = StoreCredentials::new(&app);
    let ctx = Ctx { http: &fake, credentials: &credentials };
    let rails = Stremio.browse(&ctx).unwrap();

    assert_eq!(rails.len(), 1, "browsing is the catalogue sources' job, not the provider's");
    assert_eq!(rails[0].catalog.id, "continue-watching");
    let ids: Vec<&str> = rails[0].items.iter().map(|title| title.key.id.as_str()).collect();
    assert_eq!(ids, ["tt26657236"]);
    assert!(!rails[0].items[0].top, "a library record is not a top catalogue item");
}

#[test]
fn an_addon_added_in_settings_gives_streams_without_an_account() {
    let fake = Fake::new();
    let dir = tempfile::tempdir().unwrap();
    let app = heronite_data::paths::AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
    heronite_watch::addons::add(&app, "stremio://streams.example.invalid/options=quality").unwrap();
    // No account is linked: the list the facade saved is what the provider asks.
    let choices = playback::streams_with(&fake, &app, "stremio", "movie", "tt26657236").unwrap();
    assert_eq!(choices.len(), 1);
    assert_eq!(choices[0].addon, "Example Streams");
    let paths: Vec<String> = fake.calls.lock().unwrap().iter().map(|(path, _)| path.clone()).collect();
    assert!(paths.iter().any(|path| path == "/options=quality/stream/movie/tt26657236.json"), "{paths:?}");
}
