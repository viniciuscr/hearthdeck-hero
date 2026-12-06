//! Signing in to AniList, as the app asks for it.
//!
//! AniList's implicit grant: the person approves this app's client in a browser
//! and AniList sends the browser back to the registered redirect with a token
//! that lasts a year (no refresh). The client id is the app's (or whoever runs
//! their own build: `anilist-client-id` in the config folder, or
//! `HEARTHDECK_ANILIST_CLIENT_ID` when building); its redirect URL must be
//! [`loopback::redirect_url`]`("anilist")`.
//!
//! Three ways the token arrives, the first that works wins:
//! - the browser on this machine comes back to the loopback listener
//!   ([`finish_in_browser`]);
//! - the person pastes the address or the token ([`finish_with_text`]): a
//!   browser elsewhere, or AniList's PIN page;
//! - whoever set the machine up leaves it in `anilist-token` in the config folder
//!   ([`adopt_token_file`]).
//!
//! Every token is checked with AniList (`Viewer`) before it is kept.

use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use heronite_data::paths::AppPaths;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::provider::{Credentials, Secret};
use heronite_watch_state::store::StoreCredentials;
use serde_json::json;

use crate::loopback;

pub use heronite_watch_anilist::auth::Viewer;
pub use heronite_watch_anilist::PROVIDER;

/// The config file a self-built copy keeps its AniList client id in.
pub const CLIENT_ID_FILE: &str = "anilist-client-id";
/// The config file a token may be left in by whoever set the machine up.
pub const TOKEN_FILE: &str = "anilist-token";

/// How long the browser has to come back.
const WAIT: Duration = Duration::from_secs(300);

/// Whether AniList can be signed in to in this build: a client id to send.
pub fn configured(app: &AppPaths) -> bool {
    client_id(app).is_some()
}

/// The page the person approves this app on; `None` without a client id.
pub fn authorize_url(app: &AppPaths) -> Option<String> {
    client_id(app).map(|id| heronite_watch_anilist::auth::authorize_url(&id))
}

/// Waits for the browser on this machine to come back with the token, then
/// keeps it. Blocking (up to five minutes): call it off the UI thread.
pub fn finish_in_browser(app: &AppPaths) -> Result<Viewer> {
    let query = loopback::catch("anilist", WAIT)?;
    finish_with_text(app, &query)
}

/// Keeps the token in what the person pasted (the address, its fragment, or
/// the bare token) once AniList accepts it.
pub fn finish_with_text(app: &AppPaths, text: &str) -> Result<Viewer> {
    finish_with(&UreqTransport::new(), app, text)
}

fn finish_with(http: &dyn Transport, app: &AppPaths, text: &str) -> Result<Viewer> {
    let token = heronite_watch_anilist::auth::token_from(text).ok_or_else(|| anyhow!("That is not an AniList sign-in."))?;
    let viewer = heronite_watch_anilist::auth::viewer(http, &token).context("AniList did not accept the sign-in")?;
    StoreCredentials::new(app).set(PROVIDER, &secret(&token, &viewer)).context("keeping the AniList sign-in")?;
    Ok(viewer)
}

/// The account signed in, when one is.
pub fn session(app: &AppPaths) -> Option<Viewer> {
    let secret = StoreCredentials::new(app).get(PROVIDER).ok().flatten()?;
    let value = secret.value();
    Some(Viewer { id: value["id"].as_u64()?, name: value["name"].as_str()?.to_owned() })
}

/// The token to send, when signed in.
pub(crate) fn token(app: &AppPaths) -> Option<String> {
    let secret = StoreCredentials::new(app).get(PROVIDER).ok().flatten()?;
    secret.value()["token"].as_str().map(str::to_owned)
}

/// Forgets the sign-in.
pub fn sign_out(app: &AppPaths) -> Result<()> {
    StoreCredentials::new(app).clear(PROVIDER).context("forgetting the AniList sign-in")
}

/// Adopts a token left in [`TOKEN_FILE`], once, when it differs from the kept
/// one and AniList accepts it. Whether anything changed.
pub fn adopt_token_file(app: &AppPaths) -> bool {
    let Some(text) = crate::tmdb_sign_in::config_file(app, TOKEN_FILE) else { return false };
    let Some(token) = heronite_watch_anilist::auth::token_from(&text) else { return false };
    if self::token(app).as_deref() == Some(token.as_str()) {
        return false;
    }
    match finish_with_text(app, &token) {
        Ok(_) => true,
        Err(error) => {
            log::warn!("reading the AniList token file: {error:#}");
            false
        }
    }
}

fn secret(token: &str, viewer: &Viewer) -> Secret {
    Secret::new(json!({ "token": token, "id": viewer.id, "name": viewer.name }))
}

/// The client id: the config file's, else the build's.
fn client_id(app: &AppPaths) -> Option<String> {
    crate::tmdb_sign_in::config_file(app, CLIENT_ID_FILE)
        .map(|text| text.trim().to_owned())
        .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
        .or_else(|| option_env!("HEARTHDECK_ANILIST_CLIENT_ID").map(str::to_owned).filter(|id| !id.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;
    use serde_json::Value;
    use url::Url;

    fn app_paths(dir: &std::path::Path) -> AppPaths {
        AppPaths::for_data(&DataPaths::at(dir.to_path_buf()))
    }

    struct Accepts;

    impl Transport for Accepts {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(br#"{"data":{"Viewer":{"id":7,"name":"Someone"}}}"#.to_vec())
        }
        fn post_json_full(&self, _: &Url, _: Option<&str>, _: &Value) -> Result<heronite_watch_core::http::Answer> {
            Ok(heronite_watch_core::http::Answer {
                status: 200,
                headers: Vec::new(),
                body: br#"{"data":{"Viewer":{"id":7,"name":"Someone"}}}"#.to_vec(),
            })
        }
    }

    #[test]
    fn a_pasted_address_signs_in_and_signing_out_forgets_it() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        assert_eq!(session(&app), None);
        let pasted = "http://localhost:47615/anilist?access_token=eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.abc.def&token_type=Bearer";
        let viewer = finish_with(&Accepts, &app, pasted).unwrap();
        assert_eq!(viewer.name, "Someone");
        assert_eq!(session(&app), Some(Viewer { id: 7, name: "Someone".into() }));
        assert_eq!(token(&app).as_deref(), Some("eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.abc.def"));
        sign_out(&app).unwrap();
        assert_eq!(session(&app), None);
    }

    #[test]
    fn a_stray_word_is_no_sign_in_and_keeps_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        assert!(finish_with(&Accepts, &app, "hello").is_err());
        assert_eq!(session(&app), None);
    }

    #[test]
    fn the_client_id_file_is_read_and_must_be_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(app.config.join(CLIENT_ID_FILE), "12345\n").unwrap();
        assert_eq!(client_id(&app).as_deref(), Some("12345"));
        assert_eq!(authorize_url(&app).as_deref(), Some("https://anilist.co/api/v2/oauth/authorize?client_id=12345&response_type=token"));
        std::fs::write(app.config.join(CLIENT_ID_FILE), "not a number").unwrap();
        assert_eq!(client_id(&app), option_env!("HEARTHDECK_ANILIST_CLIENT_ID").map(str::to_owned));
    }
}
