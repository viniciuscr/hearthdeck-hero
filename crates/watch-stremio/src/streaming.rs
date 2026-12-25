//! The installed Stremio service's local streaming server.
//!
//! **Probe-gated** (docs/WATCH.md): `/settings` and `/{hash}/create` follow
//! `stremio-core`, but the exact playback URL is confirmed on the target
//! machine before Phase 5 ships. The service is a separate process; "localhost"
//! is not first-party.

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use heronite_watch_core::http::Transport;

pub struct StreamingServer<'a> {
    http: &'a dyn Transport,
    base: Url,
}

impl<'a> StreamingServer<'a> {
    pub fn new(http: &'a dyn Transport, base: Url) -> Result<Self> {
        let host = base.host_str().unwrap_or_default();
        if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") {
            bail!("streaming server must be on loopback");
        }
        Ok(Self { http, base: directory(base) })
    }

    /// The service's playback base, always on loopback: the host it answers is
    /// not used (the service advertises the machine's LAN address there, for
    /// other devices on the network), only its port, on the loopback URL we
    /// already asked.
    pub fn base_url(&self) -> Result<Url> {
        #[derive(Deserialize)]
        struct Envelope {
            #[serde(rename = "baseUrl")]
            base_url: Url,
        }
        let body = self.http.get(&self.base.join("settings")?)?;
        let envelope: Envelope = serde_json::from_slice(&body).context("streaming server settings")?;
        if !matches!(envelope.base_url.scheme(), "http" | "https") {
            bail!("streaming server must speak http or https");
        }
        let host = envelope.base_url.host_str().unwrap_or_default();
        if !matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") {
            log::debug!("streaming server advertises {host}; streaming from loopback");
        }
        let mut base = self.base.clone();
        if let Some(port) = envelope.base_url.port() {
            base.set_port(Some(port)).map_err(|()| anyhow!("streaming server port"))?;
        }
        Ok(directory(base))
    }

    /// Asks the service to fetch and seed a torrent. The service manages the
    /// cache and peers; we only read the resulting HTTP stream. `announce` is
    /// what the addon named (`tracker:…`, `dht:…`); anything else is left out.
    ///
    /// With `guess` (`{season, episode}`, or `{}` for a film) the service also
    /// says which of the torrent's files that is, when it can tell.
    pub fn create(&self, info_hash: &str, announce: &[String], guess: Option<Value>) -> Result<Option<u16>> {
        validate_hash(info_hash)?;
        let url = self.base.join(&format!("{info_hash}/create"))?;
        let mut body = json!({"torrent": {"infoHash": info_hash}});
        let mut sources = vec![format!("dht:{info_hash}")];
        for source in announce {
            if (source.starts_with("tracker:") || source.starts_with("dht:")) && !sources.contains(source) {
                sources.push(source.clone());
            }
        }
        if sources.len() > 1 {
            body["peerSearch"] = json!({"sources": sources, "min": 40, "max": 200});
        }
        if let Some(guess) = guess {
            body["guessFileIdx"] = guess;
        }
        let answer: Value = serde_json::from_slice(&self.http.post_json(&url, &body)?).unwrap_or(Value::Null);
        // `-1` is "none of them".
        Ok(answer.get("guessedFileIdx").and_then(Value::as_u64).and_then(|index| u16::try_from(index).ok()))
    }

    /// The URL a player opens for `info_hash`'s file at `file_idx`.
    pub fn stream_url(base: &Url, info_hash: &str, file_idx: Option<u16>) -> Result<Url> {
        validate_hash(info_hash)?;
        directory(base.clone()).join(&format!("{info_hash}/{}", file_idx.unwrap_or(0))).context("stream url")
    }
}

fn directory(mut url: Url) -> Url {
    if !url.path().ends_with('/') {
        let mut path = url.path().to_owned();
        path.push('/');
        url.set_path(&path);
    }
    url
}

fn validate_hash(info_hash: &str) -> Result<()> {
    if info_hash.len() != 40 || !info_hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("invalid info hash");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        settings: Vec<u8>,
        body: Mutex<Option<Value>>,
    }

    impl Transport for Fake {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            Ok(self.settings.clone())
        }
        fn post_json(&self, _: &Url, body: &Value) -> Result<Vec<u8>> {
            *self.body.lock().unwrap() = Some(body.clone());
            Ok(b"{}".to_vec())
        }
    }

    const HASH: &str = "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c";

    #[test]
    fn settings_returns_the_playback_base() {
        let fake = Fake { settings: br#"{"baseUrl":"http://127.0.0.1:11470/","values":{}}"#.to_vec(), body: Mutex::new(None) };
        let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
        assert_eq!(server.base_url().unwrap().as_str(), "http://127.0.0.1:11470/");
    }

    #[test]
    fn create_sends_the_hash_and_trackers() {
        let fake = Fake { settings: Vec::new(), body: Mutex::new(None) };
        let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
        let named = ["tracker:udp://tracker.invalid:80".to_owned(), format!("dht:{HASH}"), "file:///etc/passwd".to_owned()];
        assert_eq!(server.create(HASH, &named, None).unwrap(), None);
        let body = fake.body.lock().unwrap().clone().unwrap();
        assert_eq!(body["torrent"]["infoHash"], HASH);
        assert!(body.get("guessFileIdx").is_none(), "nothing to guess");
        assert_eq!(body["peerSearch"]["sources"][0], format!("dht:{HASH}"));
        assert_eq!(body["peerSearch"]["sources"][1], "tracker:udp://tracker.invalid:80");
        assert_eq!(body["peerSearch"]["sources"].as_array().unwrap().len(), 2, "the hash once, and nothing that is no peer source");
    }

    #[test]
    fn the_service_says_which_file_the_episode_is() {
        struct Pack(&'static str);
        impl Transport for Pack {
            fn get(&self, _: &Url) -> Result<Vec<u8>> {
                bail!("nothing is read")
            }
            fn post_json(&self, _: &Url, body: &Value) -> Result<Vec<u8>> {
                assert_eq!(body["guessFileIdx"], json!({ "season": 2, "episode": 5 }));
                Ok(self.0.as_bytes().to_vec())
            }
        }
        let ask = |answer| {
            let pack = Pack(answer);
            let server = StreamingServer::new(&pack, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
            server.create(HASH, &[], Some(json!({ "season": 2, "episode": 5 }))).unwrap()
        };
        assert_eq!(ask(r#"{"guessedFileIdx":7}"#), Some(7));
        assert_eq!(ask(r#"{"guessedFileIdx":-1}"#), None, "none of them");
        assert_eq!(ask("{}"), None, "an older service");
    }

    #[test]
    fn stream_url_uses_the_base_and_file_index() {
        let url = StreamingServer::stream_url(&Url::parse("http://127.0.0.1:11470").unwrap(), HASH, Some(2)).unwrap();
        assert_eq!(url.as_str(), format!("http://127.0.0.1:11470/{HASH}/2"));
    }

    #[test]
    fn a_lan_answer_is_served_on_loopback() {
        // Stremio advertises the machine's LAN address there, for other devices;
        // the player only ever fetches from loopback.
        let fake = Fake { settings: br#"{"baseUrl":"http://192.168.178.100:11470/","values":{}}"#.to_vec(), body: Mutex::new(None) };
        let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
        assert_eq!(server.base_url().unwrap().as_str(), "http://127.0.0.1:11470/");
    }

    #[test]
    fn an_answer_on_another_port_keeps_that_port_on_loopback() {
        let fake = Fake { settings: br#"{"baseUrl":"http://10.0.0.5:11600/","values":{}}"#.to_vec(), body: Mutex::new(None) };
        let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
        assert_eq!(server.base_url().unwrap().as_str(), "http://127.0.0.1:11600/");
    }

    #[test]
    fn an_answer_that_is_not_http_is_refused() {
        let fake = Fake { settings: br#"{"baseUrl":"ftp://127.0.0.1:11470/","values":{}}"#.to_vec(), body: Mutex::new(None) };
        let server = StreamingServer::new(&fake, Url::parse("http://127.0.0.1:11470").unwrap()).unwrap();
        assert!(server.base_url().is_err());
    }

    #[test]
    fn a_remote_service_is_refused() {
        let fake = Fake { settings: Vec::new(), body: Mutex::new(None) };
        assert!(StreamingServer::new(&fake, Url::parse("http://192.0.2.1:11470").unwrap()).is_err());
    }

    #[test]
    fn a_bad_hash_is_refused() {
        assert!(StreamingServer::stream_url(&Url::parse("http://127.0.0.1:11470").unwrap(), "nope", None).is_err());
    }
}
