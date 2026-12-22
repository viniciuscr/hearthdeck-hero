//! MyAnimeList's sign-in: authorization code + PKCE, then refresh.
//!
//! 1. [`Pkce::new`] makes the verifier and the `state`; [`authorize_url`] is the
//!    page the person approves on.
//! 2. MAL redirects to the registered address with `?code=…&state=…`. The
//!    person pastes the code, or the whole address, into the app ([`code_from`]).
//! 3. [`exchange`] trades the code and the verifier for [`Tokens`]; [`refresh`]
//!    renews them. A refresh token is single use: the new pair replaces the old
//!    one in the credential store before anything else happens.
//!
//! MAL accepts only `code_challenge_method=plain`, so the challenge equals the
//! verifier. That makes the verifier worth protecting like a secret: it is never
//! shown in `Debug` and never logged.
//! <https://myanimelist.net/apiconfig/references/authorization>

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use url::Url;

use heronite_watch_core::http::Transport;
use heronite_watch_core::provider::{Credentials, Secret};

/// The name the credentials of this provider are kept under.
pub const PROVIDER: &str = "mal";
/// The page a person approves this app on.
pub const AUTHORIZE: &str = "https://myanimelist.net/v1/oauth2/authorize";
/// The token endpoint, for the exchange and the refresh.
pub const TOKEN: &str = "https://myanimelist.net/v1/oauth2/token";
/// MAL's access token lasts about 31 days; used when an answer names no lifetime.
const ACCESS_TOKEN_SECONDS: i64 = 31 * 24 * 60 * 60;
/// How early a stored session is renewed: a week, long before it can fail mid-sync.
pub const REFRESH_BEFORE: Duration = Duration::days(7);

/// The characters RFC 7636 allows in a verifier ("unreserved"), which is also
/// what MAL's 43 to 128 character rule is about.
const UNRESERVED: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
const VERIFIER_LEN: usize = 64;
const STATE_LEN: usize = 32;

/// One sign-in attempt's secrets: the PKCE verifier and the `state` that ties the
/// redirect back to this attempt.
#[derive(Clone, PartialEq, Eq)]
pub struct Pkce {
    pub verifier: String,
    pub state: String,
}

impl std::fmt::Debug for Pkce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pkce").field("verifier", &"<redacted>").field("state", &"<redacted>").finish()
    }
}

impl Pkce {
    /// A fresh pair, from the operating system's random source. Should that fail
    /// (it practically cannot), the bytes come from the standard library's
    /// randomly keyed hasher mixed with the clock: weaker, but a verifier is one
    /// use and short lived, and refusing to sign in would be worse.
    pub fn new() -> Self {
        Self { verifier: random_text(VERIFIER_LEN), state: random_text(STATE_LEN) }
    }

    /// The code challenge: the verifier itself, since only `plain` is supported.
    pub fn challenge(&self) -> &str {
        &self.verifier
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

fn random_text(len: usize) -> String {
    let mut text = String::with_capacity(len);
    while text.len() < len {
        let mut bytes = [0u8; 64];
        if getrandom::fill(&mut bytes).is_err() {
            fallback_bytes(&mut bytes);
        }
        // Rejection sampling: 198 is the largest multiple of 66 below 256, so
        // every character is equally likely.
        for byte in bytes.into_iter().filter(|byte| *byte < 198) {
            if text.len() < len {
                text.push(UNRESERVED[usize::from(byte) % UNRESERVED.len()] as char);
            }
        }
    }
    text
}

fn fallback_bytes(bytes: &mut [u8]) {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    for (index, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u128(nanos);
        hasher.write_usize(index);
        chunk.copy_from_slice(&hasher.finish().to_le_bytes()[..chunk.len()]);
    }
}

/// The page the person approves on. `redirect` is sent only when the app
/// registered more than one address, or one the person must land on; MAL
/// otherwise uses the single registered one.
pub fn authorize_url(client_id: &str, redirect: Option<&str>, pkce: &Pkce) -> String {
    let mut url = Url::parse(AUTHORIZE).expect("a constant address");
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", client_id.trim())
            .append_pair("code_challenge", pkce.challenge())
            .append_pair("code_challenge_method", "plain")
            .append_pair("state", &pkce.state);
        if let Some(redirect) = redirect.map(str::trim).filter(|r| !r.is_empty()) {
            query.append_pair("redirect_uri", redirect);
        }
    }
    url.into()
}

/// The authorization code in what the person pasted: the bare code, or the
/// address MAL redirected to (`…?code=…&state=…`). `None` when it holds no code,
/// when MAL reported an error instead, or when a `state` is present and is not
/// this attempt's: a code from another attempt must not be traded in.
pub fn code_from(text: &str, pkce: &Pkce) -> Option<String> {
    code_in(text, pkce, false)
}

/// [`code_from`] for what the loopback listener caught: only a query that
/// carries **this** attempt's `state` counts, so a page that loads the redirect
/// address with a code of its own cannot sign the person in.
pub fn code_from_redirect(query: &str, pkce: &Pkce) -> Option<String> {
    code_in(query, pkce, true)
}

/// Whether a query carries this attempt's `state` (a code, or MAL's error).
pub fn is_this_attempt(query: &str, pkce: &Pkce) -> bool {
    let query = query.split('#').next().unwrap_or_default();
    url::form_urlencoded::parse(query.as_bytes()).any(|(key, value)| key == "state" && value == pkce.state.as_str())
}

fn code_in(text: &str, pkce: &Pkce, require_state: bool) -> Option<String> {
    let text = text.trim().trim_matches(|c| c == '"' || c == '\'');
    if text.is_empty() {
        return None;
    }
    if !text.contains("code=") && !text.contains("error=") {
        let bare = !text.contains("://") && !text.contains(char::is_whitespace) && !text.contains(['?', '&', '=']);
        return (bare && !require_state).then(|| text.to_owned());
    }
    let query = text.split_once('?').map_or(text, |(_, query)| query);
    let query = query.split('#').next().unwrap_or_default();
    let (mut code, mut state, mut failed) = (None, None, false);
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        match key.as_ref() {
            "code" => code = Some(value.trim().to_owned()),
            "state" => state = Some(value.into_owned()),
            "error" => failed = true,
            _ => {}
        }
    }
    if failed || state.as_deref().is_some_and(|state| state != pkce.state) || (require_state && state.is_none()) {
        return None;
    }
    code.filter(|code| !code.is_empty())
}

/// What MAL issues: the access token, the refresh token and when the access
/// token stops working.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

impl Tokens {
    /// Whether the access token is within [`REFRESH_BEFORE`] of its end (or past it).
    pub fn needs_refresh(&self, now: DateTime<Utc>) -> bool {
        self.expires_at <= now + REFRESH_BEFORE
    }
}

/// Trades the code and the verifier for tokens. Public client: no secret is sent.
pub fn exchange(http: &dyn Transport, client_id: &str, redirect: Option<&str>, code: &str, pkce: &Pkce) -> Result<Tokens> {
    let url = Url::parse(TOKEN)?;
    let mut fields = vec![
        ("client_id", client_id.trim()),
        ("grant_type", "authorization_code"),
        ("code", code.trim()),
        ("code_verifier", pkce.verifier.as_str()),
    ];
    if let Some(redirect) = redirect.map(str::trim).filter(|r| !r.is_empty()) {
        fields.push(("redirect_uri", redirect));
    }
    let (status, answer) = http.post_form(&url, &fields, None).context("MyAnimeList sign-in")?;
    match status {
        200 => tokens_from(&answer),
        400 | 401 => Err(anyhow!("MyAnimeList refused the code{}: start the sign-in again", reason(&answer))),
        status => Err(anyhow!("MyAnimeList answered HTTP {status} to the sign-in")),
    }
}

/// Renews the tokens. A 400/401 means the refresh token is no good any more
/// (revoked, or already used): the person has to sign in again.
pub fn refresh(http: &dyn Transport, client_id: &str, tokens: &Tokens) -> Result<Tokens> {
    let url = Url::parse(TOKEN)?;
    let fields = [("client_id", client_id.trim()), ("grant_type", "refresh_token"), ("refresh_token", tokens.refresh_token.as_str())];
    let (status, answer) = http.post_form(&url, &fields, None).context("MyAnimeList refresh")?;
    match status {
        200 => tokens_from(&answer),
        400 | 401 | 403 => Err(anyhow!("MyAnimeList refused the refresh{}: sign in again", reason(&answer))),
        status => Err(anyhow!("MyAnimeList answered HTTP {status} to the refresh")),
    }
}

/// ` (invalid_grant)`, or nothing, from an OAuth error body.
fn reason(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("error")?.as_str().map(str::to_owned))
        .filter(|code| !code.is_empty())
        .map_or_else(String::new, |code| format!(" ({code})"))
}

fn tokens_from(answer: &[u8]) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(default)]
        access_token: String,
        #[serde(default)]
        refresh_token: String,
        #[serde(default)]
        expires_in: Option<i64>,
    }
    let answer: Answer = serde_json::from_slice(answer).context("MyAnimeList tokens")?;
    let access_token = answer.access_token.trim().to_owned();
    if access_token.is_empty() {
        bail!("MyAnimeList answered no access token");
    }
    let seconds = answer.expires_in.filter(|seconds| *seconds > 0).unwrap_or(ACCESS_TOKEN_SECONDS);
    Ok(Tokens { access_token, refresh_token: answer.refresh_token.trim().to_owned(), expires_at: Utc::now() + Duration::seconds(seconds) })
}

/// The credential store entry for a signed-in account.
pub fn secret_with_tokens(client_id: &str, tokens: &Tokens) -> Secret {
    Secret::new(serde_json::json!({
        "clientId": client_id.trim(),
        "accessToken": tokens.access_token,
        "refreshToken": tokens.refresh_token,
        "expiresAt": tokens.expires_at.to_rfc3339(),
    }))
}

/// The entry before anyone has signed in: only the client id.
pub fn secret_with_client_id(client_id: &str) -> Secret {
    Secret::new(serde_json::json!({ "clientId": client_id.trim() }))
}

/// The client id in a stored entry.
pub fn client_id_of(secret: &Secret) -> Option<String> {
    text(secret.value(), "clientId")
}

/// The tokens in a stored entry; `None` when nobody has signed in.
pub fn tokens_of(secret: &Secret) -> Option<Tokens> {
    let value = secret.value();
    Some(Tokens {
        access_token: text(value, "accessToken")?,
        refresh_token: text(value, "refreshToken").unwrap_or_default(),
        expires_at: text(value, "expiresAt")
            .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
            .map_or_else(Utc::now, |at| at.with_timezone(&Utc)),
    })
}

fn text(value: &serde_json::Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Held while a refresh token is being spent.
static REFRESHING: Mutex<()> = Mutex::new(());

/// The stored session, renewed (and stored again) when [`Tokens::needs_refresh`].
/// `Ok(None)` when nobody is signed in. The client id is the entry's own, else
/// the build's.
pub fn session_tokens(http: &dyn Transport, credentials: &dyn Credentials) -> Result<Option<(String, Tokens)>> {
    let Some(secret) = credentials.get(PROVIDER)? else { return Ok(None) };
    let Some(tokens) = tokens_of(&secret) else { return Ok(None) };
    let client_id = client_id_of(&secret)
        .or_else(|| crate::built_in_client_id().map(str::to_owned))
        .ok_or_else(|| anyhow!("MyAnimeList needs this app's client id"))?;
    if !tokens.needs_refresh(Utc::now()) {
        return Ok(Some((client_id, tokens)));
    }
    // One refresh at a time, and the stored pair read again inside: another
    // thread may have spent the single-use refresh token meanwhile.
    let _one = REFRESHING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(tokens) = credentials.get(PROVIDER)?.as_ref().and_then(tokens_of) else { return Ok(None) };
    if !tokens.needs_refresh(Utc::now()) {
        return Ok(Some((client_id, tokens)));
    }
    let fresh = refresh(http, &client_id, &tokens)?;
    credentials.set(PROVIDER, &secret_with_tokens(&client_id, &fresh)).context("keeping the refreshed MyAnimeList session")?;
    Ok(Some((client_id, fresh)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        status: u16,
        answer: &'static str,
        seen: Mutex<Vec<(String, Vec<(String, String)>)>>,
    }

    impl Transport for Fake {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_form(&self, url: &Url, fields: &[(&str, &str)], token: Option<&str>) -> Result<(u16, Vec<u8>)> {
            assert!(token.is_none(), "the token endpoint takes no bearer");
            let fields = fields.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
            self.seen.lock().unwrap().push((url.to_string(), fields));
            Ok((self.status, self.answer.as_bytes().to_vec()))
        }
    }

    fn pkce() -> Pkce {
        Pkce { verifier: "v".repeat(64), state: "st4te".into() }
    }

    #[test]
    fn the_verifier_is_long_unreserved_and_its_own_challenge() {
        let one = Pkce::new();
        assert!((43..=128).contains(&one.verifier.len()), "{}", one.verifier.len());
        assert!(one.verifier.bytes().all(|b| UNRESERVED.contains(&b)));
        assert_eq!(one.challenge(), one.verifier);
        assert_ne!(one.verifier, Pkce::new().verifier, "every attempt has its own");
        assert!(!format!("{one:?}").contains(&one.verifier));
    }

    #[test]
    fn the_authorize_url_carries_the_plain_challenge_and_the_state() {
        let url = Url::parse(&authorize_url(" cid ", Some("http://localhost:8123/cb"), &pkce())).unwrap();
        assert_eq!(url.host_str(), Some("myanimelist.net"));
        assert_eq!(url.path(), "/v1/oauth2/authorize");
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["response_type"], "code");
        assert_eq!(query["client_id"], "cid");
        assert_eq!(query["code_challenge"], "v".repeat(64));
        assert_eq!(query["code_challenge_method"], "plain");
        assert_eq!(query["state"], "st4te");
        assert_eq!(query["redirect_uri"], "http://localhost:8123/cb");
        assert!(!authorize_url("cid", None, &pkce()).contains("redirect_uri"));
    }

    #[test]
    fn a_code_is_read_bare_or_from_the_pasted_address() {
        let p = pkce();
        assert_eq!(code_from("  abc123XYZ \n", &p).as_deref(), Some("abc123XYZ"));
        assert_eq!(code_from("http://localhost/cb?code=abc%2B1&state=st4te", &p).as_deref(), Some("abc+1"));
        assert_eq!(code_from("http://localhost/cb?code=abc", &p).as_deref(), Some("abc"), "no state to check");
        assert_eq!(code_from("code=abc&state=st4te", &p).as_deref(), Some("abc"));
        assert_eq!(code_from("http://localhost/cb?code=abc&state=st4te#frag", &p).as_deref(), Some("abc"));
    }

    #[test]
    fn the_loopback_needs_this_attempts_state() {
        let p = pkce();
        assert_eq!(code_from_redirect("code=abc&state=st4te", &p).as_deref(), Some("abc"));
        assert_eq!(code_from_redirect("code=abc", &p), None, "no state");
        assert_eq!(code_from_redirect("code=abc&state=other", &p), None, "someone else's");
        assert_eq!(code_from_redirect("abc", &p), None, "a bare code is for pasting only");
        assert!(is_this_attempt("code=abc&state=st4te", &p));
        assert!(is_this_attempt("error=access_denied&state=st4te", &p));
        assert!(!is_this_attempt("code=abc", &p));
        assert!(!is_this_attempt("code=abc&state=other", &p));
    }

    #[test]
    fn a_foreign_state_an_error_or_nothing_is_no_code() {
        let p = pkce();
        assert_eq!(code_from("http://localhost/cb?code=abc&state=other", &p), None);
        assert_eq!(code_from("http://localhost/cb?error=access_denied&state=st4te", &p), None);
        assert_eq!(code_from("http://localhost/cb", &p), None);
        assert_eq!(code_from("   ", &p), None);
        assert_eq!(code_from("two words", &p), None);
    }

    #[test]
    fn the_exchange_sends_the_verifier_and_no_secret() {
        let fake = Fake {
            status: 200,
            answer: r#"{"token_type":"Bearer","expires_in":2678400,"access_token":"A","refresh_token":"R"}"#,
            ..Default::default()
        };
        let tokens = exchange(&fake, "cid", Some("http://localhost/cb"), "the-code", &pkce()).unwrap();
        assert_eq!((tokens.access_token.as_str(), tokens.refresh_token.as_str()), ("A", "R"));
        let left = tokens.expires_at - Utc::now();
        assert!(left > Duration::days(30) && left <= Duration::seconds(2_678_400));
        let (url, fields) = fake.seen.lock().unwrap()[0].clone();
        assert_eq!(url, TOKEN);
        let get = |name: &str| fields.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
        assert_eq!(get("grant_type").as_deref(), Some("authorization_code"));
        assert_eq!(get("code").as_deref(), Some("the-code"));
        assert_eq!(get("code_verifier"), Some("v".repeat(64)));
        assert_eq!(get("redirect_uri").as_deref(), Some("http://localhost/cb"));
        assert_eq!(get("client_secret"), None);
    }

    #[test]
    fn a_refresh_reads_the_new_pair_and_a_refusal_says_to_sign_in() {
        let old = Tokens { access_token: "a".into(), refresh_token: "r".into(), expires_at: Utc::now() };
        let fake = Fake { status: 200, answer: r#"{"access_token":"A2","refresh_token":"R2","expires_in":100}"#, ..Default::default() };
        let fresh = refresh(&fake, "cid", &old).unwrap();
        assert_eq!(fresh.refresh_token, "R2");
        let fields = fake.seen.lock().unwrap()[0].1.clone();
        assert!(fields.contains(&("grant_type".into(), "refresh_token".into())));
        assert!(fields.contains(&("refresh_token".into(), "r".into())));

        let refused = Fake { status: 400, answer: r#"{"error":"invalid_grant"}"#, ..Default::default() };
        let error = refresh(&refused, "cid", &old).unwrap_err().to_string();
        assert!(error.contains("invalid_grant") && error.contains("sign in again"), "{error}");
        let bad = Fake { status: 200, answer: r#"{"access_token":""}"#, ..Default::default() };
        assert!(exchange(&bad, "cid", None, "c", &pkce()).is_err());
    }

    #[test]
    fn tokens_know_when_to_refresh_and_survive_the_store() {
        let now = Utc::now();
        let tokens = Tokens { access_token: "a".into(), refresh_token: "r".into(), expires_at: now + Duration::days(20) };
        assert!(!tokens.needs_refresh(now));
        assert!(Tokens { expires_at: now + Duration::days(2), ..tokens.clone() }.needs_refresh(now));
        let secret = secret_with_tokens("cid", &tokens);
        assert_eq!(client_id_of(&secret).as_deref(), Some("cid"));
        let back = tokens_of(&secret).unwrap();
        assert_eq!((back.access_token.as_str(), back.refresh_token.as_str()), ("a", "r"));
        assert!((back.expires_at - tokens.expires_at).num_seconds().abs() <= 1);
        assert!(tokens_of(&secret_with_client_id("cid")).is_none());
        assert!(!format!("{tokens:?}").contains("\"a\""));
    }

    /// Two calls that both read the expiring pair must spend one refresh token once.
    #[test]
    fn a_session_another_thread_just_refreshed_costs_no_request() {
        struct Raced {
            old: Secret,
            new: Secret,
            reads: Mutex<u32>,
        }
        impl Credentials for Raced {
            fn get(&self, _: &str) -> heronite_watch_core::Result<Option<Secret>> {
                let mut reads = self.reads.lock().unwrap();
                *reads += 1;
                Ok(Some(if *reads == 1 { self.old.clone() } else { self.new.clone() }))
            }
            fn set(&self, _: &str, _: &Secret) -> heronite_watch_core::Result<()> {
                unreachable!("nothing was refreshed here")
            }
            fn clear(&self, _: &str) -> heronite_watch_core::Result<()> {
                unreachable!()
            }
        }
        let pair = |access: &str, days| {
            let tokens = Tokens { access_token: access.into(), refresh_token: "r".into(), expires_at: Utc::now() + Duration::days(days) };
            secret_with_tokens("cid", &tokens)
        };
        let raced = Raced { old: pair("old", 1), new: pair("new", 30), reads: Mutex::new(0) };
        let fake = Fake { status: 500, ..Default::default() };
        let (_, tokens) = session_tokens(&fake, &raced).unwrap().expect("signed in");
        assert_eq!(tokens.access_token, "new");
        assert!(fake.seen.lock().unwrap().is_empty());
    }
}
