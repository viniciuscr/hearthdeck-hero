//! Google's device flow (<https://developers.google.com/youtube/v3/guides/auth/devices>).
//!
//! The access token lasts an hour and is renewed with the refresh token, which
//! stands until the person takes the access back. No token, secret or device code
//! is ever logged or shown.

use std::sync::Mutex;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use url::Url;

use heronite_watch_core::http::Transport;
use heronite_watch_core::provider::{Credentials, Secret};

use crate::PROVIDER;

/// Reads the account's lists, and can change nothing.
pub const SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";
/// Where a code is typed, when Google does not say.
const VERIFY: &str = "https://www.google.com/device";
const DEVICE: &str = "https://oauth2.googleapis.com/device/code";
const TOKEN: &str = "https://oauth2.googleapis.com/token";
const REVOKE: &str = "https://oauth2.googleapis.com/revoke";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// The seconds a `slow_down` adds to the interval.
pub const SLOW_DOWN: u64 = 5;
/// How long before its end an access token is replaced.
const REFRESH_BEFORE: Duration = Duration::minutes(5);

/// The machine's own Google client, of the type "TVs and Limited Input devices".
#[derive(Clone, PartialEq, Eq)]
pub struct Client {
    pub id: String,
    pub secret: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client(<redacted>)")
    }
}

impl Client {
    /// From the file's text: the two values, or Google's download, which has them
    /// one level down.
    pub fn from_file(text: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Pair {
            client_id: String,
            client_secret: String,
        }
        #[derive(Deserialize)]
        struct Download {
            installed: Pair,
        }
        let pair =
            serde_json::from_str::<Pair>(text).or_else(|_| serde_json::from_str::<Download>(text).map(|file| file.installed)).ok()?;
        let (id, secret) = (pair.client_id.trim().to_owned(), pair.client_secret.trim().to_owned());
        (!id.is_empty() && !secret.is_empty()).then_some(Self { id, secret })
    }
}

/// One attempt: what to poll with, what to show, how often and for how long.
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceCode {
    /// The polling credential.
    pub device_code: String,
    /// What the person types on the phone.
    pub user_code: String,
    /// Where they type it.
    pub verification_url: String,
    pub interval_secs: u64,
    pub expires_in: u64,
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceCode").field("device_code", &"<redacted>").field("expires_in", &self.expires_in).finish_non_exhaustive()
    }
}

/// What one poll came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Pending,
    /// Wait [`SLOW_DOWN`] seconds more between polls.
    SlowDown,
    /// Asking again will not help, and why.
    Ended(String),
    Approved(Tokens),
}

#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: DateTime<Utc>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens").field("expires_at", &self.expires_at).finish_non_exhaustive()
    }
}

/// What Google answers either endpoint with; a refusal has `error` alone.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    error: String,
    device_code: String,
    user_code: String,
    #[serde(alias = "verification_uri")]
    verification_url: String,
    interval: u64,
    expires_in: u64,
    access_token: String,
    refresh_token: String,
}

fn ask(http: &dyn Transport, url: &str, fields: &[(&str, &str)]) -> Result<Answer> {
    let (status, body) = http.post_form(&Url::parse(url)?, fields, None).context("Google sign-in")?;
    let answer: Answer = serde_json::from_slice(&body).map_err(|_| anyhow!("Google sign-in: HTTP {status}"))?;
    match answer.error.as_str() {
        "" if status == 200 => Ok(answer),
        "" => bail!("Google sign-in: HTTP {status}"),
        _ => Ok(answer),
    }
}

/// Google's refusal, in words.
fn refusal(error: &str) -> String {
    match error {
        "access_denied" => "the sign-in was refused on the phone".into(),
        "expired_token" => "the code ran out before it was approved: start again".into(),
        "invalid_grant" => "the YouTube sign-in has ended: sign in again".into(),
        "invalid_client" | "unauthorized_client" => {
            "Google refused this machine's client: check its ID and secret, and that its type is \"TVs and Limited Input devices\"".into()
        }
        other => format!("Google refused the sign-in ({other})"),
    }
}

/// Asks for a code to show.
pub fn start(http: &dyn Transport, client: &Client) -> Result<DeviceCode> {
    let answer = ask(http, DEVICE, &[("client_id", &*client.id), ("scope", SCOPE)])?;
    if !answer.error.is_empty() {
        bail!(refusal(&answer.error));
    }
    if answer.device_code.is_empty() || answer.user_code.is_empty() {
        bail!("Google gave no sign-in code");
    }
    let or = |value: u64, default| if value > 0 { value } else { default };
    Ok(DeviceCode {
        device_code: answer.device_code,
        user_code: answer.user_code,
        verification_url: if answer.verification_url.is_empty() { VERIFY.into() } else { answer.verification_url },
        interval_secs: or(answer.interval, 5),
        expires_in: or(answer.expires_in, 1800),
    })
}

/// Asks once whether the person approved the code.
pub fn poll(http: &dyn Transport, client: &Client, code: &DeviceCode) -> Result<Step> {
    let fields =
        [("client_id", &*client.id), ("client_secret", &*client.secret), ("device_code", &*code.device_code), ("grant_type", DEVICE_GRANT)];
    let answer = ask(http, TOKEN, &fields)?;
    match answer.error.as_str() {
        "" => {
            if answer.refresh_token.is_empty() {
                bail!("Google gave a sign-in that cannot last: try again");
            }
            Ok(Step::Approved(tokens(answer, "")?))
        }
        "authorization_pending" => Ok(Step::Pending),
        "slow_down" => Ok(Step::SlowDown),
        other => Ok(Step::Ended(refusal(other))),
    }
}

/// Google sends no new refresh token with a renewal: `kept` stands.
fn tokens(answer: Answer, kept: &str) -> Result<Tokens> {
    if answer.access_token.is_empty() {
        bail!("Google gave no access");
    }
    Ok(Tokens {
        access_token: answer.access_token,
        refresh_token: if answer.refresh_token.is_empty() { kept.to_owned() } else { answer.refresh_token },
        expires_at: Utc::now() + Duration::seconds(answer.expires_in.clamp(60, 86_400) as i64),
    })
}

/// Takes the app's access back at Google. The machine forgets it either way.
pub fn revoke(http: &dyn Transport, tokens: &Tokens) -> Result<()> {
    let (status, _) = http.post_form(&Url::parse(REVOKE)?, &[("token", &*tokens.refresh_token)], None)?;
    // 400: it was taken back already.
    if status != 200 && status != 400 {
        bail!("Google sign-out: HTTP {status}");
    }
    Ok(())
}

/// One renewal at a time: the next in line finds the new token kept.
static RENEWING: Mutex<()> = Mutex::new(());

/// The access token to ask with, renewed (and kept) near its end. `None` when no
/// one is signed in.
pub fn access(http: &dyn Transport, client: &Client, store: &dyn Credentials) -> Result<Option<String>> {
    let _one = RENEWING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(held) = store.get(PROVIDER)?.as_ref().and_then(tokens_of) else { return Ok(None) };
    if held.expires_at > Utc::now() + REFRESH_BEFORE {
        return Ok(Some(held.access_token));
    }
    let fields = [
        ("client_id", &*client.id),
        ("client_secret", &*client.secret),
        ("refresh_token", &*held.refresh_token),
        ("grant_type", "refresh_token"),
    ];
    let answer = ask(http, TOKEN, &fields)?;
    if !answer.error.is_empty() {
        bail!(refusal(&answer.error));
    }
    let fresh = tokens(answer, &held.refresh_token)?;
    store.set(PROVIDER, &secret_of(&fresh)).context("keeping the YouTube sign-in")?;
    Ok(Some(fresh.access_token))
}

pub fn secret_of(tokens: &Tokens) -> Secret {
    Secret::new(serde_json::json!({
        "accessToken": tokens.access_token,
        "refreshToken": tokens.refresh_token,
        "expiresAt": tokens.expires_at.to_rfc3339(),
    }))
}

pub fn tokens_of(secret: &Secret) -> Option<Tokens> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Kept {
        access_token: String,
        refresh_token: String,
        expires_at: DateTime<Utc>,
    }
    let kept: Kept = secret.decode().ok()?;
    (!kept.refresh_token.is_empty()).then_some(Tokens {
        access_token: kept.access_token,
        refresh_token: kept.refresh_token,
        expires_at: kept.expires_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Answers every form with the same thing, and keeps what was sent.
    struct Google(u16, &'static str, Mutex<Vec<String>>);

    impl Google {
        fn says(status: u16, body: &'static str) -> Self {
            Self(status, body, Mutex::default())
        }
    }

    impl Transport for Google {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            bail!("no GET here")
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            bail!("Google takes forms")
        }
        fn post_form(&self, _: &Url, fields: &[(&str, &str)], _: Option<&str>) -> Result<(u16, Vec<u8>)> {
            self.2.lock().unwrap().extend(fields.iter().map(|(name, value)| format!("{name}={value}")));
            Ok((self.0, self.1.into()))
        }
    }

    #[derive(Default)]
    struct Store(Mutex<Option<Secret>>);

    impl Credentials for Store {
        fn get(&self, _: &str) -> Result<Option<Secret>> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn set(&self, _: &str, secret: &Secret) -> Result<()> {
            *self.0.lock().unwrap() = Some(secret.clone());
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            *self.0.lock().unwrap() = None;
            Ok(())
        }
    }

    fn client() -> Client {
        Client { id: "example-id".into(), secret: "example-secret".into() }
    }

    fn code() -> DeviceCode {
        DeviceCode {
            device_code: "device".into(),
            user_code: "ABCD-EFGH".into(),
            verification_url: VERIFY.into(),
            interval_secs: 5,
            expires_in: 60,
        }
    }

    fn held(minutes: i64) -> Store {
        let tokens =
            Tokens { access_token: "old".into(), refresh_token: "lasting".into(), expires_at: Utc::now() + Duration::minutes(minutes) };
        Store(Mutex::new(Some(secret_of(&tokens))))
    }

    #[test]
    fn the_client_is_read_from_either_file() {
        assert_eq!(Client::from_file(r#"{"client_id":"example-id","client_secret":" example-secret "}"#), Some(client()));
        let download = r#"{"installed":{"client_id":"example-id","project_id":"p","client_secret":"example-secret"}}"#;
        assert_eq!(Client::from_file(download), Some(client()));
        for bad in ["", "{}", r#"{"client_id":"example-id","client_secret":""}"#, r#"{"web":{}}"#] {
            assert_eq!(Client::from_file(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_code_is_asked_for_with_the_read_only_scope() {
        let google = Google::says(
            200,
            r#"{"device_code":"d","user_code":"AB-CD","verification_url":"https://www.google.com/device","expires_in":1800,"interval":5}"#,
        );
        let code = start(&google, &client()).unwrap();
        assert_eq!((code.user_code.as_str(), code.interval_secs, code.expires_in), ("AB-CD", 5, 1800));
        assert!(google.2.lock().unwrap().contains(&format!("scope={SCOPE}")));
        let error = start(&Google::says(401, r#"{"error":"invalid_client"}"#), &client()).unwrap_err();
        assert!(error.to_string().contains("TVs and Limited Input"), "{error:#}");
    }

    #[test]
    fn waiting_is_not_a_failure_and_a_refusal_is() {
        let poll = |status, body| poll(&Google::says(status, body), &client(), &code());
        assert_eq!(poll(428, r#"{"error":"authorization_pending"}"#).unwrap(), Step::Pending);
        assert_eq!(poll(403, r#"{"error":"slow_down"}"#).unwrap(), Step::SlowDown);
        for refused in [r#"{"error":"access_denied"}"#, r#"{"error":"invalid_client"}"#] {
            assert!(matches!(poll(403, refused).unwrap(), Step::Ended(_)), "{refused}");
        }
        assert!(poll(502, "<html>").is_err(), "worth asking again");
        let Step::Approved(tokens) = poll(200, r#"{"access_token":"a","refresh_token":"r","expires_in":3599}"#).unwrap() else {
            panic!("approved")
        };
        assert_eq!(tokens_of(&secret_of(&tokens)).unwrap().refresh_token, "r");
    }

    #[test]
    fn a_renewal_keeps_the_lasting_token_and_one_not_due_asks_nothing() {
        let google = Google::says(200, r#"{"access_token":"new","expires_in":3599}"#);
        assert_eq!(access(&google, &client(), &held(30)).unwrap().as_deref(), Some("old"));
        assert!(google.2.lock().unwrap().is_empty());
        let store = held(1);
        assert_eq!(access(&google, &client(), &store).unwrap().as_deref(), Some("new"));
        let kept = tokens_of(&store.get(PROVIDER).unwrap().unwrap()).unwrap();
        assert_eq!((kept.access_token.as_str(), kept.refresh_token.as_str()), ("new", "lasting"));
        assert_eq!(access(&google, &client(), &Store::default()).unwrap(), None);
    }

    #[test]
    fn an_ended_sign_in_says_so_and_nothing_secret_is_printed() {
        let error = access(&Google::says(400, r#"{"error":"invalid_grant"}"#), &client(), &held(0)).unwrap_err();
        assert!(error.to_string().contains("sign in again"), "{error:#}");
        let tokens = Tokens { access_token: "hush".into(), refresh_token: "hush".into(), expires_at: Utc::now() };
        let mut code = code();
        code.device_code = "hush".into();
        let printed = format!("{:?} {:?} {tokens:?}", Client { id: "hush".into(), secret: "hush".into() }, code);
        assert!(!printed.contains("hush"), "{printed}");
    }
}
