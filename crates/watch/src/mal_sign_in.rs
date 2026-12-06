//! Signing in to MyAnimeList, as the app asks for it.
//!
//! Authorization code with PKCE (`plain`, the only method MAL takes), as a
//! public client: no secret is shipped. One attempt is [`start`]ed (a fresh
//! verifier and state, kept in memory until it is finished or replaced) and
//! finished by the code the browser brings back, either to the loopback listener
//! ([`finish_in_browser`]) or pasted ([`finish_with_text`]). The client's
//! redirect URL must be [`loopback::redirect_url`]`("mal")`. The client id is the
//! app's (`HEARTHDECK_MAL_CLIENT_ID` when building) or `mal-client-id` in the
//! config folder.

use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use heronite_data::paths::AppPaths;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::provider::Credentials;
use heronite_watch_mal::auth::{self, Pkce, Tokens};
use heronite_watch_state::store::StoreCredentials;

use crate::loopback;

pub use heronite_watch_mal::{CLIENT_ID_FILE, PROVIDER};

/// How long the browser has to come back.
const WAIT: Duration = Duration::from_secs(300);

/// The attempt in flight: its verifier must reach the token exchange, and a code
/// from any other attempt must not.
static ATTEMPT: Mutex<Option<(Pkce, loopback::Attempt)>> = Mutex::new(None);

/// Whether MyAnimeList can be signed in to in this build: a client id to send.
pub fn configured(app: &AppPaths) -> bool {
    client_id(app).is_some()
}

/// Starts an attempt: the page the person approves on. Replaces an attempt
/// still in flight, and cancels its wait so the port is free for this one.
pub fn start(app: &AppPaths) -> Result<String> {
    let client_id = client_id(app).ok_or_else(|| anyhow!("MyAnimeList needs this app's client id."))?;
    let pkce = Pkce::new();
    let url = auth::authorize_url(&client_id, Some(&loopback::redirect_url("mal")), &pkce);
    let attempt = loopback::begin();
    *ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((pkce, attempt));
    Ok(url)
}

/// Cancels the attempt in flight: its wait ends, the port is freed, and a code
/// that still arrives for it is not traded in.
pub fn cancel() {
    loopback::cancel();
    *ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Waits for the browser on this machine to come back with the code, then signs
/// in. Only a redirect that carries this attempt's `state` ends the wait.
/// Blocking (up to five minutes): call it off the UI thread.
pub fn finish_in_browser(app: &AppPaths) -> Result<()> {
    let (pkce, attempt) = current().ok_or_else(|| anyhow!("Start the sign-in again."))?;
    let query = loopback::catch("mal", WAIT, &attempt, &|query| auth::is_this_attempt(query, &pkce))?;
    finish_with(&UreqTransport::new(), app, &query, Some(&attempt))
}

/// Signs in with the code in what the person pasted (the address MAL sent the
/// browser to, or the bare code).
pub fn finish_with_text(app: &AppPaths, text: &str) -> Result<()> {
    finish_with(&UreqTransport::new(), app, text, None)
}

fn current() -> Option<(Pkce, loopback::Attempt)> {
    ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// `from_browser` is the loopback's attempt: the state is then required, and
/// nothing is kept when the attempt was cancelled or replaced meanwhile.
fn finish_with(http: &dyn Transport, app: &AppPaths, text: &str, from_browser: Option<&loopback::Attempt>) -> Result<()> {
    let client_id = client_id(app).ok_or_else(|| anyhow!("MyAnimeList needs this app's client id."))?;
    let (pkce, _) = current().ok_or_else(|| anyhow!("Start the sign-in again."))?;
    let still_wanted = || from_browser.is_none_or(loopback::Attempt::is_current);
    let code = match from_browser {
        Some(_) => auth::code_from_redirect(text, &pkce),
        None => auth::code_from(text, &pkce),
    }
    .ok_or_else(|| anyhow!("That is not this sign-in's MyAnimeList code."))?;
    if !still_wanted() {
        bail!("the sign-in was cancelled");
    }
    let tokens = auth::exchange(http, &client_id, Some(&loopback::redirect_url("mal")), &code, &pkce)?;
    if !still_wanted() {
        bail!("the sign-in was cancelled");
    }
    StoreCredentials::new(app).set(PROVIDER, &auth::secret_with_tokens(&client_id, &tokens)).context("keeping the MyAnimeList sign-in")?;
    *ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    Ok(())
}

/// Whether someone is signed in on this machine.
pub fn signed_in(app: &AppPaths) -> bool {
    StoreCredentials::new(app).get(PROVIDER).ok().flatten().and_then(|secret| auth::tokens_of(&secret)).is_some()
}

/// The session, refreshed (and kept again) when it is near expiry.
pub(crate) fn tokens_fresh_with(http: &dyn Transport, app: &AppPaths) -> Result<Option<Tokens>> {
    Ok(auth::session_tokens(http, &StoreCredentials::new(app))?.map(|(_, tokens)| tokens))
}

/// Forgets the sign-in.
pub fn sign_out(app: &AppPaths) -> Result<()> {
    StoreCredentials::new(app).clear(PROVIDER).context("forgetting the MyAnimeList sign-in")
}

/// The client id: the config file's, else the build's.
fn client_id(app: &AppPaths) -> Option<String> {
    crate::tmdb_sign_in::config_file(app, heronite_watch_mal::CLIENT_ID_FILE)
        .as_deref()
        .and_then(heronite_watch_mal::client_id_from)
        .or_else(|| heronite_watch_mal::built_in_client_id().map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;

    fn app_paths(dir: &std::path::Path) -> AppPaths {
        AppPaths::for_data(&DataPaths::at(dir.to_path_buf()))
    }

    #[test]
    fn an_attempt_sends_the_loopback_redirect_and_a_stale_code_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = app_paths(dir.path());
        std::fs::create_dir_all(&app.config).unwrap();
        std::fs::write(app.config.join(heronite_watch_mal::CLIENT_ID_FILE), "0123456789abcdef0123456789abcdef").unwrap();
        let url = start(&app).unwrap();
        assert!(url.contains("redirect_uri=http%3A%2F%2Flocalhost%3A47615%2Fmal"), "{url}");
        assert!(url.contains("code_challenge_method=plain"), "{url}");
        let error = finish_with_text(&app, "http://localhost:47615/mal?code=x&state=not-this-one").unwrap_err();
        assert!(format!("{error:#}").contains("not this sign-in"), "{error:#}");
        assert!(!signed_in(&app));
        // From the browser, the state is required and a cancelled attempt keeps nothing.
        let state = current().unwrap().0.state;
        let attempt = current().unwrap().1;
        let error = finish_with(&Never, &app, "code=abc", Some(&attempt)).unwrap_err();
        assert!(format!("{error:#}").contains("not this sign-in"), "{error:#}");
        cancel();
        assert!(!attempt.is_current());
        assert!(current().is_none());
        let error = finish_with(&Never, &app, &format!("code=abc&state={state}"), Some(&attempt)).unwrap_err();
        assert!(format!("{error:#}").contains("Start the sign-in again"), "{error:#}");
        assert!(!signed_in(&app));
    }

    struct Never;

    impl Transport for Never {
        fn get(&self, _: &url::Url) -> Result<Vec<u8>> {
            bail!("no network in this test")
        }
        fn post_json(&self, _: &url::Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            bail!("no network in this test")
        }
    }
}
