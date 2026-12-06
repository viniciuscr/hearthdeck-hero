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

use anyhow::{anyhow, Context, Result};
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
static ATTEMPT: Mutex<Option<Pkce>> = Mutex::new(None);

/// Whether MyAnimeList can be signed in to in this build: a client id to send.
pub fn configured(app: &AppPaths) -> bool {
    client_id(app).is_some()
}

/// Starts an attempt: the page the person approves on. Replaces an attempt
/// still in flight.
pub fn start(app: &AppPaths) -> Result<String> {
    let client_id = client_id(app).ok_or_else(|| anyhow!("MyAnimeList needs this app's client id."))?;
    let pkce = Pkce::new();
    let url = auth::authorize_url(&client_id, Some(&loopback::redirect_url("mal")), &pkce);
    *ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pkce);
    Ok(url)
}

/// Waits for the browser on this machine to come back with the code, then signs
/// in. Blocking (up to five minutes): call it off the UI thread.
pub fn finish_in_browser(app: &AppPaths) -> Result<()> {
    let query = loopback::catch("mal", WAIT)?;
    finish_with_text(app, &query)
}

/// Signs in with the code in what the person pasted (the address MAL sent the
/// browser to, or the bare code).
pub fn finish_with_text(app: &AppPaths, text: &str) -> Result<()> {
    finish_with(&UreqTransport::new(), app, text)
}

fn finish_with(http: &dyn Transport, app: &AppPaths, text: &str) -> Result<()> {
    let client_id = client_id(app).ok_or_else(|| anyhow!("MyAnimeList needs this app's client id."))?;
    let pkce =
        ATTEMPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().ok_or_else(|| anyhow!("Start the sign-in again."))?;
    let code = auth::code_from(text, &pkce).ok_or_else(|| anyhow!("That is not this sign-in's MyAnimeList code."))?;
    let tokens = auth::exchange(http, &client_id, Some(&loopback::redirect_url("mal")), &code, &pkce)?;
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
    }
}
