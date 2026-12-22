//! The Stremio provider: the linked account's library and catalogs, its stream
//! addons, the local service, and its datastore.
//!
//! Everything arrives through `Ctx`; the provider reads no file. That includes
//! the addon URLs the person added: they come through the credentials port.

use anyhow::{anyhow, bail, Context, Result};
use url::Url;

use heronite_watch_addon::addon::{AddonClient, StreamAnswer};
use heronite_watch_core::auth::AuthKey;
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

/// An addon to ask for streams: its name for the picker and its transport URL,
/// which is only ever handed to `AddonClient`.
struct Asked {
    name: String,
    transport: String,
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

    fn streams(&self, ctx: &Ctx<'_>, kind: &str, id: &str) -> Result<Vec<StreamChoice>> {
        let endpoints = Endpoints::default();
        endpoints.validate()?;
        // Two lists, asked the same way: the linked account's addons (when there
        // is an account) and the ones the person added by URL.
        let mut asked: Vec<Asked> = Vec::new();
        if let Some(key) = key(ctx)? {
            let addons = addon_collection(ctx.http, &endpoints.api, &key).context("reading the addons of the linked account")?;
            for addon in addons {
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
                asked.push(Asked { name: manifest.name.clone(), transport: addon.transport_url.clone() });
            }
        }
        let own = own_addons(ctx)?;
        for transport in own {
            // The account's copy of the same addon already answers.
            if asked.iter().any(|known| same_addon(&known.transport, &transport)) {
                continue;
            }
            let mut client = match AddonClient::new(ctx.http, &transport) {
                Ok(client) => client,
                Err(error) => {
                    log::warn!("watch addon (added by URL): {error:#}");
                    continue;
                }
            };
            let manifest = match client.manifest() {
                Ok(manifest) => manifest,
                Err(error) => {
                    log::warn!("watch addon ({}): manifest: {error:#}", client.host());
                    continue;
                }
            };
            if !manifest.has_resource("stream") || !manifest.types.iter().any(|t| t == kind) {
                log::debug!("watch addon {}: does not serve {kind}", manifest.name);
                continue;
            }
            asked.push(Asked { name: manifest.name, transport });
        }

        let mut choices = Vec::new();
        let sources = asked.len();
        let mut offered = 0;
        for addon in asked {
            // The transport URL may carry the person's configuration; the error
            // names the addon, never the URL.
            let client = match AddonClient::new(ctx.http, &addon.transport) {
                Ok(client) => client,
                Err(error) => {
                    log::warn!("watch addon {}: {error:#}", addon.name);
                    continue;
                }
            };
            match client.stream(kind, id) {
                Ok(StreamAnswer::Streams(mut streams)) => {
                    log::debug!("watch addon {}: {} stream(s) for {kind} {id}", addon.name, streams.len());
                    offered += streams.len();
                    for stream in &mut streams {
                        stream.addon.clone_from(&addon.name);
                    }
                    choices.append(&mut streams);
                }
                Ok(StreamAnswer::NotServed) => {
                    log::debug!("watch addon {} ({}): does not serve {kind} {id}", addon.name, client.host());
                }
                Err(error) => log::warn!("watch addon {}: {kind} {id}: {error:#}", addon.name),
            }
        }

        if sources == 0 {
            bail!("No addon that provides streams is set up. Add one in Settings → Watch, or link a Stremio account.");
        }
        choices.retain(StreamChoice::is_playable);
        // Why a search came back empty is the one thing a report about "no
        // stream" needs: what was asked, what answered, what the picker refused.
        log::debug!("watch streams: {kind} {id}: {sources} addon(s) asked, {offered} stream(s) offered, {} playable", choices.len());
        choices.sort_by(|a, b| {
            b.seeders
                .unwrap_or(0)
                .cmp(&a.seeders.unwrap_or(0))
                .then_with(|| b.size_bytes.unwrap_or(0).cmp(&a.size_bytes.unwrap_or(0)))
                .then_with(|| a.addon.cmp(&b.addon))
        });
        Ok(choices)
    }

    fn resolve(&self, ctx: &Ctx<'_>, stream: &StreamChoice) -> Result<ResolvedStream> {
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
        server.create(hash, &[]).context("The Stremio service refused the torrent")?;
        let url = StreamingServer::stream_url(&base, hash, stream.file_idx)?;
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
        let Some(item) = client.get_all()?.into_iter().find(|item| item.id == id) else {
            return Ok(None);
        };
        Ok(Some(MovieProgress {
            provider: ID.into(),
            id: item.id.clone(),
            position_ms: item.state.time_offset,
            duration_ms: item.state.duration,
            // Never "now": a record nobody watched must not beat the one kept here.
            updated_at: item.state.last_watched.unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC),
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
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use heronite_watch_core::http::Transport;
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
}
