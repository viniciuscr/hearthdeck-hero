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
//!
//! AniList's implicit grant has no `state` (its docs list `client_id` and
//! `response_type` only), so the loopback address cannot tell AniList's redirect
//! from a web page that loads it with a token of its own. What it catches is
//! therefore only accepted while an attempt this app started is in flight, and is
//! held **pending** until the person confirms the account's name
//! ([`pending`], [`confirm`], [`discard`]). A paste is the person's own act and
//! is kept at once.

use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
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

/// The attempt in flight (its loopback wait), and the token it caught that waits
/// for the person to confirm whose it is.
static ATTEMPT: Mutex<Option<loopback::Attempt>> = Mutex::new(None);
static PENDING: Mutex<Option<(String, Viewer)>> = Mutex::new(None);

fn lock<T>(slot: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Starts an attempt: the page the person approves on, `None` without a client
/// id. Replaces an attempt still in flight (its wait ends and frees the port).
pub fn start(app: &AppPaths) -> Option<String> {
    let url = authorize_url(app)?;
    *lock(&PENDING) = None;
    *lock(&ATTEMPT) = Some(loopback::begin());
    Some(url)
}

/// Cancels the attempt in flight: its wait ends, the port is freed, and a token
/// that still arrives is not kept. Forgets a token waiting for confirmation.
pub fn cancel() {
    loopback::cancel();
    *lock(&ATTEMPT) = None;
    *lock(&PENDING) = None;
}

/// Waits for the browser on this machine to come back with a token and holds it
/// **pending** (AniList sends no `state`, so the person confirms whose it is:
/// [`pending`], [`confirm`]). Only a redirect that carries a token ends the
/// wait. Blocking (up to five minutes): call it off the UI thread.
pub fn finish_in_browser(app: &AppPaths) -> Result<Viewer> {
    let _ = app;
    let attempt = lock(&ATTEMPT).clone().ok_or_else(|| anyhow!("Start the sign-in again."))?;
    let query = loopback::catch("anilist", WAIT, &attempt, &|query| heronite_watch_anilist::auth::token_from(query).is_some())?;
    hold(&UreqTransport::new(), &attempt, &query)
}

/// Checks the caught token with AniList and keeps it pending, if the attempt is
/// still the one wanted.
fn hold(http: &dyn Transport, attempt: &loopback::Attempt, query: &str) -> Result<Viewer> {
    let token = heronite_watch_anilist::auth::token_from(query).ok_or_else(|| anyhow!("That is not an AniList sign-in."))?;
    let viewer = heronite_watch_anilist::auth::viewer(http, &token).context("AniList did not accept the sign-in")?;
    if !attempt.is_current() {
        bail!("the sign-in was cancelled");
    }
    *lock(&PENDING) = Some((token, viewer.clone()));
    Ok(viewer)
}

/// Whose token the browser brought, waiting for the person to say it is theirs.
pub fn pending() -> Option<Viewer> {
    lock(&PENDING).as_ref().map(|(_, viewer)| viewer.clone())
}

/// The person says the pending token is theirs: it is kept.
pub fn confirm(app: &AppPaths) -> Result<Viewer> {
    let (token, viewer) = lock(&PENDING).take().ok_or_else(|| anyhow!("There is no sign-in to confirm."))?;
    StoreCredentials::new(app).set(PROVIDER, &secret(&token, &viewer)).context("keeping the AniList sign-in")?;
    Ok(viewer)
}

/// The person says the pending token is not theirs: it is forgotten.
pub fn discard() {
    *lock(&PENDING) = None;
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

/// Forgets the sign-in. A token left in [`TOKEN_FILE`] that this was signed in
/// with is not adopted again.
pub fn sign_out(app: &AppPaths) -> Result<()> {
    let stored = token(app);
    StoreCredentials::new(app).clear(PROVIDER).context("forgetting the AniList sign-in")?;
    if let (Some(stored), Some(file)) = (stored, file_token(app)) {
        if stored == file {
            mark_handled(app, &file);
        }
    }
    Ok(())
}

/// The marker of the file content already dealt with: a fingerprint, never the
/// token.
const HANDLED_FILE: &str = "anilist-token.handled";

fn file_token(app: &AppPaths) -> Option<String> {
    heronite_watch_anilist::auth::token_from(&crate::tmdb_sign_in::config_file(app, TOKEN_FILE)?)
}

/// FNV-1a: stable across builds, which a marker kept on disk needs.
fn fingerprint(token: &str) -> String {
    let hash = token.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3));
    format!("{hash:016x}")
}

fn was_handled(app: &AppPaths, token: &str) -> bool {
    std::fs::read_to_string(app.config.join(HANDLED_FILE)).is_ok_and(|marker| marker.trim() == fingerprint(token))
}

fn mark_handled(app: &AppPaths, token: &str) {
    if let Err(error) =
        std::fs::create_dir_all(&app.config).and_then(|()| std::fs::write(app.config.join(HANDLED_FILE), fingerprint(token)))
    {
        log::warn!("remembering the AniList token file was read: {error}");
    }
}

/// Adopts a token left in [`TOKEN_FILE`], at most once per distinct file content
/// (and never after the person signed out of that same token), when AniList
/// accepts it. The file is left alone. It asks AniList, so call it off the UI
/// thread. Whether a sign-in was kept.
pub fn adopt_token_file(app: &AppPaths) -> bool {
    adopt_with(&UreqTransport::new(), app)
}

fn adopt_with(http: &dyn Transport, app: &AppPaths) -> bool {
    let Some(token) = file_token(app) else { return false };
    if was_handled(app, &token) {
        return false;
    }
    if self::token(app).as_deref() == Some(token.as_str()) {
        mark_handled(app, &token);
        return false;
    }
    match finish_with(http, app, &token) {
        Ok(_) => {
            mark_handled(app, &token);
            true
        }
        Err(error) => {
            log::warn!("reading the AniList token file: {error:#}");
            // A token AniList refuses will not get better; an unreachable AniList
            // may, so that is tried again next time.
            if matches!(heronite_watch_anilist::client::refused(&error), Some(heronite_watch_anilist::client::Refused::Unauthorized)) {
                mark_handled(app, &token);
            }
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

    const FILE_TOKEN: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.file.token";

    struct Refuses;

    impl Transport for Refuses {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Ok(br#"{"errors":[{"message":"Invalid token","status":400}]}"#.to_vec())
        }
        fn post_json_full(&self, _: &Url, _: Option<&str>, _: &Value) -> Result<heronite_watch_core::http::Answer> {
            Ok(heronite_watch_core::http::Answer {
                status: 401,
                headers: Vec::new(),
                body: br#"{"errors":[{"message":"Invalid token","status":400}]}"#.to_vec(),
            })
        }
    }

    #[test]
    fn a_token_file_is_adopted_once_and_not_after_signing_out() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(app.config.join(TOKEN_FILE), FILE_TOKEN).unwrap();
        assert!(adopt_with(&Accepts, &app), "the first time it signs in");
        assert_eq!(token(&app).as_deref(), Some(FILE_TOKEN));
        sign_out(&app).unwrap();
        assert!(!adopt_with(&Accepts, &app), "not again after the person signed out");
        assert_eq!(session(&app), None);
        assert!(app.config.join(TOKEN_FILE).exists(), "the person's file is left alone");
        // A different token in the file is a new decision of whoever set it up.
        std::fs::write(app.config.join(TOKEN_FILE), format!("{FILE_TOKEN}.second")).unwrap();
        assert!(adopt_with(&Accepts, &app));
    }

    #[test]
    fn a_refused_token_file_is_not_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(app.config.join(TOKEN_FILE), FILE_TOKEN).unwrap();
        assert!(!adopt_with(&Refuses, &app));
        assert!(!adopt_with(&Accepts, &app), "AniList already said no to this content");
        assert_eq!(session(&app), None);
    }

    #[test]
    fn a_token_from_the_browser_waits_for_the_person() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        let attempt = loopback::Attempt::detached();
        let query = format!("access_token={FILE_TOKEN}&token_type=Bearer");
        let viewer = hold(&Accepts, &attempt, &query).unwrap();
        assert_eq!(viewer.name, "Someone");
        assert_eq!(session(&app), None, "nothing is kept before the confirmation");
        assert_eq!(pending(), Some(viewer));
        discard();
        assert!(confirm(&app).is_err(), "a discarded token cannot be confirmed");
        hold(&Accepts, &attempt, &query).unwrap();
        assert_eq!(confirm(&app).unwrap().id, 7);
        assert_eq!(token(&app).as_deref(), Some(FILE_TOKEN));
    }

    #[test]
    fn a_cancelled_attempt_holds_nothing() {
        let attempt = loopback::Attempt::detached();
        loopback_cancel(&attempt);
        let query = format!("access_token={FILE_TOKEN}");
        assert!(hold(&Accepts, &attempt, &query).is_err());
    }

    fn loopback_cancel(attempt: &loopback::Attempt) {
        attempt.cancel_for_test();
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
