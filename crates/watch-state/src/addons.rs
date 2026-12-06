//! The stream addons the person added by URL, kept as one secret.
//!
//! A transport URL can carry the person's own configuration (a debrid key, a
//! preference path), so the list lives where credentials do: written through
//! [`StoreCredentials`], a `0600` file made atomically, and read back by the
//! provider through the same `Credentials` port, so the protocol crate reads no
//! file of its own. No error or log line here quotes a URL.

use std::net::IpAddr;

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use heronite_data::paths::AppPaths;
use heronite_watch_core::provider::{Credentials, Secret};

use crate::store::StoreCredentials;

/// The credential name the list is kept under (`addons-auth.json`). The Stremio
/// provider reads the same name through its `Ctx`; a facade test pins the pair.
pub const CREDENTIAL: &str = "addons";

#[derive(Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    urls: Vec<String>,
}

/// The person's addon URLs, in the order they were added. A missing or unreadable
/// file is an empty list: streams then come from the account alone.
pub fn read(app: &AppPaths) -> Vec<String> {
    load(&StoreCredentials::new(app)).unwrap_or_else(|error| {
        log::warn!("watch addons: the list could not be read: {error:#}");
        Vec::new()
    })
}

/// Adds `url`; `false` when the addon is already in the list. Fails, naming the
/// rule and never the URL, when it is not an addon address.
pub fn add(app: &AppPaths, url: &str) -> Result<bool> {
    let url = normalize(url)?;
    let store = StoreCredentials::new(app);
    // An unreadable file is not "empty": writing over it would lose the list.
    let mut urls = load(&store)?;
    if urls.iter().any(|known| same(known, &url)) {
        return Ok(false);
    }
    urls.push(url);
    save(&store, urls)?;
    Ok(true)
}

/// Removes `url` (in any spelling [`add`] accepts); `false` when it was not there.
pub fn remove(app: &AppPaths, url: &str) -> Result<bool> {
    let Ok(url) = normalize(url) else {
        return Ok(false);
    };
    let store = StoreCredentials::new(app);
    let mut urls = load(&store)?;
    let before = urls.len();
    urls.retain(|known| !same(known, &url));
    if urls.len() == before {
        return Ok(false);
    }
    if urls.is_empty() {
        store.clear(CREDENTIAL)?;
    } else {
        save(&store, urls)?;
    }
    Ok(true)
}

fn load(store: &StoreCredentials<'_>) -> Result<Vec<String>> {
    let Some(secret) = store.get(CREDENTIAL)? else {
        return Ok(Vec::new());
    };
    Ok(secret.decode::<Stored>().map_err(|_| anyhow!("the addon list is not in the expected shape"))?.urls)
}

fn save(store: &StoreCredentials<'_>, urls: Vec<String>) -> Result<()> {
    store.set(CREDENTIAL, &Secret::new(serde_json::to_value(Stored { urls })?))
}

/// Exact: both sides are [`normalize`]d, which already lowercases the scheme and
/// host, and the path is the addon's configuration — case can be a key in it.
fn same(a: &str, b: &str) -> bool {
    a == b
}

/// The one spelling an addon is kept (and compared) under: `https`, no fragment,
/// and the manifest address (`…/manifest.json`), the form Stremio's own transport
/// URLs have and `AddonClient` strips back to the base.
///
/// `https` is the rule, as for a stream the player opens; `http` is accepted only
/// for an addon on this machine or the local network, which is how people run one
/// of their own and never crosses the internet in the clear.
fn normalize(input: &str) -> Result<String> {
    let input = input.trim();
    let text = match input.get(..10) {
        Some(scheme) if scheme.eq_ignore_ascii_case("stremio://") => format!("https://{}", &input[10..]),
        _ => input.to_owned(),
    };
    let mut url = Url::parse(&text).map_err(|_| anyhow!("that is not an address"))?;
    url.set_fragment(None);
    match url.scheme() {
        "https" => {}
        "http" if is_local(&url) => {}
        "http" => bail!("an addon address must be https (http is only for an addon on this network)"),
        _ => bail!("an addon address starts with https://"),
    }
    if url.host().is_none() {
        bail!("that address has no host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("an addon address does not carry a login; put it in the addon's own configuration");
    }
    let path = url.path().strip_suffix("manifest.json").unwrap_or(url.path()).trim_end_matches('/').to_owned();
    url.set_path(&format!("{path}/manifest.json"));
    Ok(url.into())
}

/// Loopback, a private or link-local address, or a single-label / `.local` name.
fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => ip.is_loopback() || (ip.segments()[0] & 0xfe00) == 0xfc00 || (ip.segments()[0] & 0xffc0) == 0xfe80,
        Some(Host::Domain(name)) => {
            let name = name.to_ascii_lowercase();
            name == "localhost"
                || name.ends_with(".local")
                || name.ends_with(".localhost")
                || (!name.contains('.') && name.parse::<IpAddr>().is_err())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(root: &std::path::Path) -> AppPaths {
        AppPaths { config: root.join("config"), cache: root.join("cache") }
    }

    #[test]
    fn an_added_addon_is_kept_in_its_manifest_form_and_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        assert!(read(&app).is_empty());
        assert!(add(&app, " stremio://streams.example.invalid/opts=a/manifest.json ").unwrap());
        assert!(!add(&app, "https://streams.example.invalid/opts=a").unwrap(), "same addon, other spelling");
        assert!(!add(&app, "https://STREAMS.example.invalid/opts=a/manifest.json#x").unwrap());
        assert!(add(&app, "https://other.example.invalid/").unwrap());
        assert!(add(&app, "https://streams.example.invalid/opts=A/manifest.json").unwrap(), "a path's case can be a key: another addon");
        assert_eq!(
            read(&app),
            [
                "https://streams.example.invalid/opts=a/manifest.json",
                "https://other.example.invalid/manifest.json",
                "https://streams.example.invalid/opts=A/manifest.json"
            ]
        );
    }

    #[test]
    fn remove_takes_any_spelling_and_the_last_one_clears_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        add(&app, "https://a.example.invalid/manifest.json").unwrap();
        add(&app, "https://b.example.invalid/manifest.json").unwrap();
        assert!(remove(&app, "stremio://a.example.invalid").unwrap());
        assert!(!remove(&app, "https://a.example.invalid").unwrap());
        assert!(!remove(&app, "nonsense").unwrap());
        assert_eq!(read(&app), ["https://b.example.invalid/manifest.json"]);
        assert!(remove(&app, "https://b.example.invalid/manifest.json").unwrap());
        assert!(read(&app).is_empty());
        assert!(!crate::store::auth_path_for(&app, CREDENTIAL).exists());
    }

    #[test]
    fn only_https_or_a_local_http_addon_is_accepted_and_errors_name_no_url() {
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        for ok in [
            "https://a.example.invalid/x",
            "http://127.0.0.1:7000/manifest.json",
            "http://192.168.1.5/m",
            "http://nas.local/m",
            "http://localhost:3000",
        ] {
            assert!(add(&app, ok).unwrap(), "{ok}");
        }
        for bad in [
            "http://a.example.invalid/secret-key",
            "ftp://a.example.invalid/secret-key",
            "secret-key",
            "",
            "https://user:secret-key@a.example.invalid/",
        ] {
            let error = add(&app, bad).unwrap_err().to_string();
            assert!(!error.contains("secret-key") && !error.contains("example"), "{error}");
        }
        assert_eq!(read(&app).len(), 5);
    }

    #[cfg(unix)]
    #[test]
    fn the_list_is_a_private_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        add(&app, "https://a.example.invalid/manifest.json").unwrap();
        let mode = std::fs::metadata(crate::store::auth_path_for(&app, CREDENTIAL)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
