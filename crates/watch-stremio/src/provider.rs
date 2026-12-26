//! The Stremio provider: the linked account's library and catalogs, its stream
//! addons, the local service, and its datastore.
//!
//! Everything arrives through `Ctx`; the provider reads no file. That includes
//! the addon URLs the person added: they come through the credentials port.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use url::Url;

use heronite_watch_addon::addon::{AddonClient, StreamAnswer};
use heronite_watch_core::auth::AuthKey;
use heronite_watch_core::http::Transport;
use heronite_watch_core::provider::{Ctx, Rail, RailDescriptor, ResolvedStream, StreamOrigin, WatchProvider};
use heronite_watch_core::title::Title;
use heronite_watch_core::types::{MovieProgress, StreamChoice};

use crate::account::addon_collection;
use crate::catalog::from_library;
use crate::datastore::{self, DatastoreClient};
use crate::endpoints::Endpoints;
use crate::streaming::StreamingServer;
use crate::ID;

const CONTINUE_WATCHING: RailDescriptor = RailDescriptor { id: "continue-watching", kind: "" };

pub struct Stremio;

/// The session key, as the link flow or the credential file stores it.
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredAuth {
    Object {
        #[serde(rename = "authKey")]
        key: String,
    },
    Bare(String),
}

fn key(ctx: &Ctx<'_>) -> Result<Option<AuthKey>> {
    let Some(secret) = ctx.credentials.get(ID)? else {
        return Ok(None);
    };
    let stored: StoredAuth = secret.decode()?;
    let key = match stored {
        StoredAuth::Object { key } | StoredAuth::Bare(key) => key,
    };
    Ok((!key.is_empty()).then(|| AuthKey::new(key)))
}

/// The credential name `heronite_watch_state::addons` keeps the person's addon
/// URLs under; the protocol crate reads them through `Ctx` and no file of its own.
const OWN_ADDONS: &str = "addons";

/// How many requests to addons run at the same time: enough that a few addons that
/// never answer, each asked by every id, do not keep the others waiting.
const AT_ONCE: usize = 16;

/// How long the other addons get once one has found something to play.
const GRACE: Duration = Duration::from_secs(1);

/// An addon to ask for streams: its transport URL, which is only ever handed to
/// `AddonClient`, and the name the account knows it by. One added by URL has no
/// name until its manifest is read.
struct Candidate {
    transport: String,
    name: Option<String>,
}

/// The linked account's addons that serve `kind`; none without an account.
fn account_addons(ctx: &Ctx<'_>, endpoints: &Endpoints, kind: &str) -> Result<Vec<Candidate>> {
    let Some(key) = key(ctx)? else {
        return Ok(Vec::new());
    };
    let mut candidates = Vec::new();
    for addon in addon_collection(ctx.http, &endpoints.api, &key)? {
        let Some(manifest) = &addon.manifest else {
            log::warn!("watch addon: no manifest, skipped");
            continue;
        };
        if !addon.serves("stream") || !manifest.types.iter().any(|t| t == kind) {
            log::debug!("watch addon {}: does not serve {kind}", manifest.name);
            continue;
        }
        // A protected or half-configured addon has no transport to ask.
        if addon.transport_url.is_empty() {
            log::debug!("watch addon {}: no transport to ask", manifest.name);
            continue;
        }
        candidates.push(Candidate { name: Some(manifest.name.clone()), transport: addon.transport_url.clone() });
    }
    Ok(candidates)
}

/// One addon's streams, or `None` when it turned out not to be an addon to ask:
/// one added by URL whose manifest fails or does not offer this kind.
fn ask(http: &dyn Transport, addon: &Candidate, kind: &str, id: &str) -> Option<Vec<StreamChoice>> {
    // The transport URL may carry the person's configuration; a log line names
    // the addon or its host, never the URL.
    let mut client = match AddonClient::new(http, &addon.transport) {
        Ok(client) => client,
        Err(error) => {
            log::warn!("watch addon {}: {error:#}", addon.name.as_deref().unwrap_or("(added by URL)"));
            // The account's addon was to be asked all the same.
            return addon.name.as_ref().map(|_| Vec::new());
        }
    };
    let name = match &addon.name {
        Some(name) => name.clone(),
        None => {
            let manifest = match client.manifest() {
                Ok(manifest) => manifest,
                Err(error) => {
                    log::warn!("watch addon ({}): manifest: {error:#}", client.host());
                    return None;
                }
            };
            if !manifest.has_resource("stream") || !manifest.types.iter().any(|t| t == kind) {
                log::debug!("watch addon {}: does not serve {kind}", manifest.name);
                return None;
            }
            manifest.name
        }
    };
    Some(match client.stream(kind, id) {
        Ok(StreamAnswer::Streams(mut streams)) => {
            log::debug!("watch addon {name}: {} stream(s) for {kind} {id}", streams.len());
            for stream in &mut streams {
                stream.addon.clone_from(&name);
            }
            streams
        }
        Ok(StreamAnswer::NotServed) => {
            log::debug!("watch addon {name} ({}): does not serve {kind} {id}", client.host());
            Vec::new()
        }
        Err(error) => {
            log::warn!("watch addon {name}: {kind} {id}: {error:#}");
            Vec::new()
        }
    })
}

/// One answer: which ask it is for (an addon's for each id, then the next
/// addon's), and what [`ask`] said.
type Answer = (usize, Option<Vec<StreamChoice>>);

/// [`ask`]s every addon for every id, [`AT_ONCE`] at a time, so a slow one does
/// not hold back the others. It returns when all have answered, each request
/// bounded by the transport's own timeout. `early` hears the answers so far, once,
/// when something can be played and [`GRACE`] has passed with asks still out.
fn ask_all(http: &dyn Transport, addons: &[Candidate], kind: &str, ids: &[String], early: &mut dyn FnMut(&[Answer])) -> Vec<Answer> {
    let asks: Vec<(&Candidate, &str)> = addons.iter().flat_map(|addon| ids.iter().map(move |id| (addon, id.as_str()))).collect();
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel();
    let work = |tx: mpsc::Sender<Answer>| {
        while let Some((index, (addon, id))) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|i| Some((i, asks.get(i)?))) {
            // The receiver outlives every worker.
            let _ = tx.send((index, ask(http, addon, kind, id)));
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..asks.len().min(AT_ONCE) {
            let tx = tx.clone();
            scope.spawn(|| work(tx));
        }
        drop(tx);
        let mut answers: Vec<Answer> = Vec::new();
        let mut due: Option<Instant> = None;
        let mut told = false;
        loop {
            let answer = match due.filter(|_| !told) {
                Some(due) => rx.recv_timeout(due.saturating_duration_since(Instant::now())),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match answer {
                Ok(answer) => {
                    if due.is_none() && answer.1.iter().flatten().any(StreamChoice::is_playable) {
                        due = Some(Instant::now() + GRACE);
                    }
                    answers.push(answer);
                }
                Err(RecvTimeoutError::Timeout) => {
                    told = true;
                    early(&answers);
                }
                Err(RecvTimeoutError::Disconnected) => return answers,
            }
        }
    })
}

/// The playable streams of `answers`, best first, without those in `known`. A
/// stream an addon gives under two ids is listed once.
fn playable(answers: &[Answer], ids: usize, known: &[StreamChoice]) -> Vec<StreamChoice> {
    let mut answers: Vec<&Answer> = answers.iter().collect();
    answers.sort_by_key(|(index, _)| *index);
    let mut choices: Vec<StreamChoice> = Vec::new();
    for stream in answers.into_iter().filter_map(|(_, streams)| streams.as_ref()).flatten().filter(|stream| stream.is_playable()) {
        let twice = |listed: &[StreamChoice]| listed.iter().any(|listed| same_stream(listed, stream));
        if !twice(known) && (ids == 1 || !twice(&choices)) {
            choices.push(stream.clone());
        }
    }
    choices.sort_by(|a, b| {
        b.seeders
            .unwrap_or(0)
            .cmp(&a.seeders.unwrap_or(0))
            .then_with(|| b.size_bytes.unwrap_or(0).cmp(&a.size_bytes.unwrap_or(0)))
            .then_with(|| a.addon.cmp(&b.addon))
    });
    choices
}

/// The addon URLs the person added. An unreadable list is no list: the account's
/// addons still answer.
fn own_addons(ctx: &Ctx<'_>) -> Result<Vec<String>> {
    #[derive(serde::Deserialize)]
    struct Stored {
        #[serde(default)]
        urls: Vec<String>,
    }
    let Some(secret) = ctx.credentials.get(OWN_ADDONS)? else {
        return Ok(Vec::new());
    };
    Ok(secret.decode::<Stored>().map(|stored| stored.urls).unwrap_or_else(|_| {
        log::warn!("watch addons: the list of addons added by URL is not readable");
        Vec::new()
    }))
}

/// Whether two answers of one addon are the same stream.
fn same_stream(a: &StreamChoice, b: &StreamChoice) -> bool {
    a.addon == b.addon && a.url == b.url && a.info_hash == b.info_hash && a.file_idx == b.file_idx
}

/// Whether two transport URLs are one addon: the manifest address and the base
/// are the same, and so is the case of the host.
fn same_addon(a: &str, b: &str) -> bool {
    fn canonical(url: &str) -> Option<String> {
        let url = Url::parse(url).ok()?;
        let path = url.path().strip_suffix("manifest.json").unwrap_or(url.path()).trim_end_matches('/').to_owned();
        Some(format!(
            "{}://{}{}{path}{}",
            url.scheme(),
            url.host_str()?,
            url.port().map(|p| format!(":{p}")).unwrap_or_default(),
            url.query().map(|q| format!("?{q}")).unwrap_or_default()
        ))
    }
    match (canonical(a), canonical(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// The linked account's films and series, in Continue Watching order.
fn continue_watching(ctx: &Ctx<'_>, endpoints: &Endpoints) -> Result<Vec<Title>> {
    let Some(key) = key(ctx)? else {
        return Ok(Vec::new());
    };
    let client = DatastoreClient::new(ctx.http, endpoints, key);
    Ok(datastore::continue_watching(&client.get_all()?)
        .into_iter()
        .filter(|item| item.kind == "movie" || item.kind == "series")
        .map(from_library)
        .collect())
}

impl WatchProvider for Stremio {
    fn id(&self) -> &'static str {
        ID
    }

    fn name(&self) -> &'static str {
        "Stremio"
    }

    /// What the linked account knows: where the person stopped. Browsing is the
    /// catalogue sources' job, so a media provider never goes looking for
    /// something to discover — and never reaches a catalogue on its own.
    fn browse(&self, ctx: &Ctx<'_>) -> Result<Vec<Rail>> {
        let endpoints = Endpoints::default();
        endpoints.validate()?;
        Ok(vec![Rail { catalog: CONTINUE_WATCHING, items: continue_watching(ctx, &endpoints)? }])
    }

    fn streams_by(&self, ctx: &Ctx<'_>, kind: &str, ids: &[String], early: &mut dyn FnMut(&[StreamChoice])) -> Result<Vec<StreamChoice>> {
        let endpoints = Endpoints::default();
        endpoints.validate()?;
        // Two lists, asked the same way: the linked account's addons (when there
        // is an account) and the ones the person added by URL. An account that
        // cannot be read does not take the person's own addons with it.
        let (mut asked, account_error) = match account_addons(ctx, &endpoints, kind) {
            Ok(addons) => (addons, None),
            Err(error) => {
                let error = error.context("reading the addons of the linked account");
                log::warn!("watch addons: {error:#}");
                (Vec::new(), Some(error))
            }
        };
        for transport in own_addons(ctx)? {
            // The account's copy of the same addon already answers.
            if !asked.iter().any(|known| same_addon(&known.transport, &transport)) {
                asked.push(Candidate { transport, name: None });
            }
        }

        let mut choices: Vec<StreamChoice> = Vec::new();
        let answered = ask_all(ctx.http, &asked, kind, ids, &mut |answers| {
            choices = playable(answers, ids.len(), &[]);
            early(&choices);
        });
        let answers = answered.iter().filter(|(_, streams)| streams.is_some()).count();
        let offered: usize = answered.iter().filter_map(|(_, streams)| streams.as_ref()).map(Vec::len).sum();

        if answers == 0 {
            // With nobody else to ask, the account's failure is the answer.
            if let Some(error) = account_error {
                return Err(error);
            }
            bail!("No addon that provides streams is set up. Add one in Settings → Watch, or link a Stremio account.");
        }
        // What came after an early answer goes under it: the person may already be
        // picking from it.
        let late = playable(&answered, ids.len(), &choices);
        choices.extend(late);
        // Why a search came back empty is the one thing a report about "no
        // stream" needs: what was asked, what answered, what the picker refused.
        let id = ids.join(", ");
        log::debug!("watch streams: {kind} {id}: {answers} answer(s), {offered} stream(s) offered, {} playable", choices.len());
        Ok(choices)
    }

    fn resolve(&self, ctx: &Ctx<'_>, stream: &StreamChoice, episode: Option<(u32, u32)>) -> Result<ResolvedStream> {
        let endpoints = Endpoints::default();
        endpoints.validate()?;
        if let Some(url) = &stream.url {
            let url = Url::parse(url).context("stream URL")?;
            // The picker only offers what the player would accept.
            if !StreamOrigin::Remote.allows(&url) {
                bail!("refusing a stream that is not https: {}://{}", url.scheme(), url.host_str().unwrap_or("?"));
            }
            return Ok(ResolvedStream { url, origin: StreamOrigin::Remote });
        }
        let hash = stream.info_hash.as_deref().ok_or_else(|| anyhow!("This stream has nothing to play."))?;
        let server = StreamingServer::new(ctx.http, endpoints.streaming_server.clone())?;
        let base = server.base_url().context("The Stremio service is not running")?;
        // A season's torrent whose addon names no file: the service, which has the
        // list, finds the episode's (the largest video for a film).
        let guess = stream.file_idx.is_none().then(|| match episode {
            Some((season, episode)) => serde_json::json!({ "season": season, "episode": episode }),
            None => serde_json::json!({}),
        });
        let guessed = server.create(hash, &stream.sources, guess).context("The Stremio service refused the torrent")?;
        let url = StreamingServer::stream_url(&base, hash, stream.file_idx.or(guessed))?;
        Ok(ResolvedStream { url, origin: StreamOrigin::LocalService })
    }

    /// Read-merge-write of the full record; a failed write is the caller's to
    /// keep locally and retry. Without a linked account there is nothing to do.
    fn read_progress(&self, ctx: &Ctx<'_>, id: &str) -> Result<Option<MovieProgress>> {
        let Some(key) = key(ctx)? else {
            return Ok(None);
        };
        let endpoints = Endpoints::default();
        let client = DatastoreClient::new(ctx.http, &endpoints, key);
        let Some(item) = client.get_one(id)? else {
            return Ok(None);
        };
        let cleared = item.state.time_offset == 0 && item.state.flagged_watched == 0;
        Ok(Some(MovieProgress {
            provider: ID.into(),
            id: item.id.clone(),
            position_ms: item.state.time_offset,
            duration_ms: item.state.duration,
            // Never "now": a record nobody watched must not beat the one kept here,
            // and neither must one whose position was only taken away (the title
            // left Continue watching): it does not say where to start.
            updated_at: item.state.last_watched.filter(|_| !cleared).unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC),
            finished: false,
            video_id: item.state.video_id.clone(),
            // Another device's record says where it stopped, not which episodes
            // were finished: that is only known here.
            imdb: Some(item.id.clone()).filter(|id| id.starts_with("tt")),
            episodes: std::collections::BTreeMap::new(),
            ..Default::default()
        }))
    }

    fn write_progress(&self, ctx: &Ctx<'_>, progress: &MovieProgress, title: &str, kind: &str) -> Result<()> {
        let Some(key) = key(ctx)? else {
            return Ok(());
        };
        let endpoints = Endpoints::default();
        let client = DatastoreClient::new(ctx.http, &endpoints, key);
        datastore::write_progress(&client, progress, title, kind).map(|_| ())
    }

    fn leave_continue(&self, ctx: &Ctx<'_>, id: &str) -> Result<()> {
        let Some(key) = key(ctx)? else {
            return Ok(());
        };
        let endpoints = Endpoints::default();
        datastore::clear_position(&DatastoreClient::new(ctx.http, &endpoints, key), id)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Condvar, Mutex};
    use std::time::Duration;

    use heronite_watch_core::provider::{Credentials, Secret};
    use serde_json::{json, Value};

    use super::*;

    /// Credentials in a map; the made-up hosts below are `.invalid`.
    #[derive(Default)]
    struct Memory(Mutex<HashMap<String, Secret>>);

    impl Credentials for Memory {
        fn get(&self, provider: &str) -> Result<Option<Secret>> {
            Ok(self.0.lock().unwrap().get(provider).cloned())
        }
        fn set(&self, provider: &str, secret: &Secret) -> Result<()> {
            self.0.lock().unwrap().insert(provider.into(), secret.clone());
            Ok(())
        }
        fn clear(&self, provider: &str) -> Result<()> {
            self.0.lock().unwrap().remove(provider);
            Ok(())
        }
    }

    /// Two made-up addons: `movies` serves films, `shows` serves series only.
    /// Every asked path is recorded.
    #[derive(Default)]
    struct Fake {
        asked: Mutex<Vec<String>>,
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.asked.lock().unwrap().push(format!("{}{}", url.host_str().unwrap_or(""), url.path()));
            let host = url.host_str().unwrap_or("");
            let (name, types) =
                if host.starts_with("shows") { ("Example Shows", json!(["series"])) } else { ("Example Movies", json!(["movie"])) };
            let body: Value = if url.path().ends_with("/manifest.json") {
                json!({"id": format!("org.example.{host}"), "name": name, "resources": ["stream"], "types": types})
            } else {
                json!({"streams": [{"name": "Hit", "title": "1080p\n👤 10", "infoHash": "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c"}]})
            };
            Ok(serde_json::to_vec(&body)?)
        }
        /// The linked account has the films addon installed.
        fn post_json(&self, url: &Url, _: &Value) -> Result<Vec<u8>> {
            anyhow::ensure!(url.path().ends_with("addonCollectionGet"), "unexpected POST");
            let addon = json!({"transportUrl": "https://movies.example.invalid/a/manifest.json",
                "manifest": {"id": "org.example.movies", "name": "Example Movies", "resources": ["stream"], "types": ["movie"]}});
            Ok(serde_json::to_vec(&json!({"result": {"addons": [addon]}}))?)
        }
    }

    fn own(urls: &[&str]) -> Memory {
        let credentials = Memory::default();
        credentials.set(OWN_ADDONS, &Secret::new(json!({ "urls": urls }))).unwrap();
        credentials
    }

    fn ask(fake: &Fake, credentials: &Memory, kind: &str) -> Result<Vec<StreamChoice>> {
        Stremio.streams(&Ctx { http: fake, credentials }, kind, "tt1")
    }

    #[test]
    fn own_addons_give_streams_without_an_account() {
        let fake = Fake::default();
        let credentials = own(&["https://movies.example.invalid/key-in-the-path/manifest.json"]);
        let choices = ask(&fake, &credentials, "movie").unwrap();
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].addon, "Example Movies", "named by its manifest, never its URL");
    }

    #[test]
    fn a_title_with_two_ids_is_asked_by_both_and_a_stream_is_listed_once() {
        let fake = Fake::default();
        let credentials = own(&["https://movies.example.invalid"]);
        let ids = ["anilist:114129".to_owned(), "kitsu:43683".to_owned()];
        let choices = Stremio.streams_by(&Ctx { http: &fake, credentials: &credentials }, "movie", &ids, &mut |_| {}).unwrap();
        assert_eq!(choices.len(), 1, "the same torrent under both ids");
        let asked = fake.asked.lock().unwrap();
        for id in &ids {
            assert!(asked.iter().any(|path| path.ends_with(&format!("/stream/movie/{id}.json"))), "{id}: {asked:?}");
        }
    }

    #[test]
    fn an_addon_in_both_lists_is_asked_once() {
        let fake = Fake::default();
        let credentials = own(&["https://movies.example.invalid/a", "https://shows.example.invalid/b/manifest.json"]);
        credentials.set(ID, &Secret::new(json!({"authKey": "test-session-key"}))).unwrap();
        let choices = ask(&fake, &credentials, "movie").unwrap();
        assert_eq!(choices.len(), 1, "the account's copy answers; the same URL added by hand does not ask twice");
        let asks = fake.asked.lock().unwrap().iter().filter(|p| p.contains("/stream/")).count();
        assert_eq!(asks, 1);
        assert!(same_addon("https://x.example.invalid/a/manifest.json", "https://x.example.invalid/a/"));
        assert!(!same_addon("https://x.example.invalid/a/manifest.json", "https://x.example.invalid/b/manifest.json"));
    }

    #[test]
    fn an_own_addon_that_does_not_serve_the_kind_is_skipped_and_the_error_is_neutral() {
        let fake = Fake::default();
        let credentials = own(&["https://shows.example.invalid/secret-key/manifest.json"]);
        let error = ask(&fake, &credentials, "movie").unwrap_err().to_string();
        assert!(!error.contains("secret-key") && !error.contains("example"), "{error}");
        assert!(!fake.asked.lock().unwrap().iter().any(|p| p.contains("/stream/")), "no stream request for a kind it does not serve");
        assert_eq!(ask(&fake, &credentials, "series").unwrap().len(), 1);
    }

    #[test]
    fn no_account_and_no_own_addon_is_a_neutral_error() {
        let fake = Fake::default();
        let error = ask(&fake, &Memory::default(), "movie").unwrap_err().to_string();
        assert!(error.contains("No addon"), "{error}");
    }

    fn linked(credentials: Memory) -> Memory {
        credentials.set(ID, &Secret::new(json!({"authKey": "test-session-key"}))).unwrap();
        credentials
    }

    /// The account cannot be read; the addons added by URL still answer.
    struct AccountDown(Fake);

    impl Transport for AccountDown {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.0.get(url)
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(br#"{"error":{"message":"Session does not exist"}}"#.to_vec())
        }
    }

    #[test]
    fn an_account_that_cannot_be_read_leaves_the_own_addons() {
        let down = AccountDown(Fake::default());
        let credentials = linked(own(&["https://movies.example.invalid/a/manifest.json"]));
        let ctx = Ctx { http: &down, credentials: &credentials };
        assert_eq!(Stremio.streams(&ctx, "movie", "tt1").unwrap().len(), 1);
    }

    #[test]
    fn with_no_other_addon_to_ask_the_account_failure_is_the_error() {
        let down = AccountDown(Fake::default());
        // None added, and one added that does not serve films.
        for credentials in [linked(Memory::default()), linked(own(&["https://shows.example.invalid/b/manifest.json"]))] {
            let ctx = Ctx { http: &down, credentials: &credentials };
            let error = format!("{:#}", Stremio.streams(&ctx, "movie", "tt1").unwrap_err());
            assert!(error.contains("linked account") && error.contains("Session does not exist"), "{error}");
        }
    }

    /// Holds each request to `first` until the same request to `second` has
    /// arrived, which only happens when both are in flight at once. The wait is
    /// bounded: asked one after another, `first` fails instead of hanging.
    #[derive(Default)]
    struct Together {
        arrived: Mutex<HashSet<String>>,
        changed: Condvar,
    }

    impl Transport for Together {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            let second = url.host_str() == Some("second.example.invalid");
            let resource = if url.path().ends_with("/manifest.json") { "manifest" } else { "stream" };
            let mut arrived = self.arrived.lock().unwrap();
            if second {
                arrived.insert(resource.into());
                self.changed.notify_all();
            } else {
                let (guard, wait) =
                    self.changed.wait_timeout_while(arrived, Duration::from_secs(5), |arrived| !arrived.contains(resource)).unwrap();
                arrived = guard;
                anyhow::ensure!(!wait.timed_out(), "the two {resource} requests were not in flight together");
            }
            drop(arrived);
            let body = if resource == "manifest" {
                json!({"name": "Example", "resources": ["stream"], "types": ["movie"]})
            } else {
                json!({"streams": [{"name": url.host_str(), "infoHash": "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c"}]})
            };
            Ok(serde_json::to_vec(&body)?)
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }

    #[test]
    fn addons_are_asked_together_and_answered_in_the_order_asked() {
        let together = Together::default();
        let credentials = own(&["https://first.example.invalid", "https://second.example.invalid"]);
        let ctx = Ctx { http: &together, credentials: &credentials };
        let choices = Stremio.streams(&ctx, "movie", "tt1").unwrap();
        // Nothing for the sort to tell apart, so this is the order asked.
        let names: Vec<_> = choices.iter().filter_map(|choice| choice.name.as_deref()).collect();
        assert_eq!(names, ["first.example.invalid", "second.example.invalid"]);
    }

    /// `quick` answers at once; `slow` only once the early list was heard, or after
    /// a bounded wait.
    #[derive(Default)]
    struct OneSlow {
        heard: Mutex<bool>,
        changed: Condvar,
    }

    impl Transport for OneSlow {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            let host = url.host_str().unwrap_or_default();
            if url.path().ends_with("/manifest.json") {
                return Ok(serde_json::to_vec(&json!({"name": host, "resources": ["stream"], "types": ["movie"]}))?);
            }
            let slow = host.starts_with("slow");
            if slow {
                let heard = self.heard.lock().unwrap();
                let (_heard, wait) = self.changed.wait_timeout_while(heard, Duration::from_secs(10), |heard| !*heard).unwrap();
                anyhow::ensure!(!wait.timed_out(), "the quick addon's streams waited for the slow one");
            }
            // The slow one is the better one, which must not put it first.
            let title = if slow { "👤 900" } else { "👤 10" };
            Ok(serde_json::to_vec(&json!({"streams": [{"title": title, "infoHash": "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c"}]}))?)
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!()
        }
    }

    #[test]
    fn a_slow_addon_does_not_hold_back_the_others_and_its_streams_come_after() {
        let http = OneSlow::default();
        let credentials = own(&["https://slow.example.invalid", "https://quick.example.invalid"]);
        let mut early = Vec::new();
        let choices = Stremio
            .streams_by(&Ctx { http: &http, credentials: &credentials }, "movie", &["tt1".to_owned()], &mut |streams| {
                early.push(streams.to_vec());
                *http.heard.lock().unwrap() = true;
                http.changed.notify_all();
            })
            .unwrap();
        assert_eq!(early.len(), 1, "told once");
        assert_eq!(early[0].len(), 1);
        assert_eq!(choices[..1], early[0][..], "a row the person may be on keeps its place");
        let addons: Vec<_> = choices.iter().map(|choice| choice.addon.as_str()).collect();
        assert_eq!(addons, ["quick.example.invalid", "slow.example.invalid"]);
    }

    /// A datastore that answers one record to a read of one id, and refuses a
    /// read of the whole library.
    #[derive(Default)]
    struct OneRecord {
        put: Mutex<Vec<Value>>,
    }

    impl Transport for OneRecord {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_json(&self, url: &Url, body: &Value) -> Result<Vec<u8>> {
            if url.path().ends_with("datastorePut") {
                self.put.lock().unwrap().push(body["changes"][0].clone());
                return Ok(br#"{"result":{"success":true}}"#.to_vec());
            }
            anyhow::ensure!(body["all"] == false && body["ids"].as_array().is_some_and(|ids| ids.len() == 1), "read one id only");
            let records = if body["ids"][0] == "tt1" {
                json!([{"_id": "tt1", "name": "A Film", "type": "movie", "futureTop": true, "state": {"timeOffset": 5, "futureState": 7}}])
            } else {
                json!([])
            };
            Ok(serde_json::to_vec(&json!({ "result": records }))?)
        }
    }

    #[test]
    fn progress_reads_one_record_and_writes_it_back_whole() {
        let store = OneRecord::default();
        let credentials = linked(Memory::default());
        let ctx = Ctx { http: &store, credentials: &credentials };
        assert_eq!(Stremio.read_progress(&ctx, "tt1").unwrap().unwrap().position_ms, 5);
        assert!(Stremio.read_progress(&ctx, "tt2").unwrap().is_none());

        let progress = MovieProgress { provider: ID.into(), id: "tt1".into(), position_ms: 100, duration_ms: 200, ..Default::default() };
        Stremio.write_progress(&ctx, &progress, "A Film", "movie").unwrap();
        let put = store.put.lock().unwrap()[0].clone();
        assert_eq!((&put["futureTop"], &put["state"]["futureState"]), (&json!(true), &json!(7)));
        assert_eq!(put["state"]["timeOffset"], 100);
    }

    #[test]
    fn leaving_continue_watching_only_takes_the_position_away() {
        let store = OneRecord::default();
        let credentials = linked(Memory::default());
        let ctx = Ctx { http: &store, credentials: &credentials };
        Stremio.leave_continue(&ctx, "tt1").unwrap();
        Stremio.leave_continue(&ctx, "tt2").unwrap();
        let puts = store.put.lock().unwrap();
        assert_eq!(puts.len(), 1, "a title the account does not have is not created");
        assert_eq!((&puts[0]["state"]["timeOffset"], &puts[0]["state"]["futureState"]), (&json!(0), &json!(7)));
        assert_eq!((&puts[0]["name"], &puts[0]["futureTop"]), (&json!("A Film"), &json!(true)));
    }

    /// A server whose short read misses a record the library has.
    #[derive(Default)]
    struct Misses(Mutex<Vec<Value>>);

    impl Transport for Misses {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_json(&self, url: &Url, body: &Value) -> Result<Vec<u8>> {
            if url.path().ends_with("datastorePut") {
                self.0.lock().unwrap().push(body["changes"][0].clone());
                return Ok(br#"{"result":{"success":true}}"#.to_vec());
            }
            let all = json!([{"_id": "tt1", "name": "A Film", "type": "movie", "futureTop": true}]);
            Ok(serde_json::to_vec(&json!({ "result": if body["all"] == true { all } else { json!([]) } }))?)
        }
    }

    #[test]
    fn a_record_is_only_created_when_the_whole_library_has_none() {
        let store = Misses::default();
        let credentials = linked(Memory::default());
        let ctx = Ctx { http: &store, credentials: &credentials };
        let progress = MovieProgress { provider: ID.into(), id: "tt1".into(), position_ms: 100, duration_ms: 200, ..Default::default() };
        Stremio.write_progress(&ctx, &progress, "A Film", "movie").unwrap();
        assert_eq!(store.0.lock().unwrap()[0]["futureTop"], json!(true), "the real record, not a new one over it");
    }
}
