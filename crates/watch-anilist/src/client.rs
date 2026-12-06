//! The one GraphQL call, and what its refusals mean.
//!
//! Every request of the crate goes through [`graphql`], so the pacing, the
//! rate-limit reading and the rule that a token is never written to a log live
//! in one place.

use std::sync::Mutex;
use std::time::Duration;
#[cfg(not(test))]
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use url::Url;

use heronite_watch_core::http::Transport;

/// Where AniList's GraphQL lives.
pub const ENDPOINT: &str = "https://graphql.anilist.co";

/// The least gap between two requests. AniList is at 30 a minute while it is
/// degraded (90 normally); one every two seconds is exactly that, so a burst of
/// card opens cannot trip the limiter.
pub const MIN_GAP: Duration = Duration::from_secs(2);

/// Why AniList did not give an answer, when it was reached.
///
/// A type rather than text so the tracker can tell "ask again later" from "this
/// will never work" without matching on a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// A 429. `after` is the wait `Retry-After` named, when it named one.
    RateLimited { after: Option<chrono::Duration> },
    /// A 401, or an `errors` entry saying so: the token is wrong or expired.
    Unauthorized,
    /// A 5xx: AniList is down or overloaded.
    Server(u16),
    /// A GraphQL error or a 4xx: the request itself was refused (`404` is "no
    /// such media").
    Query { status: u16, message: String },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RateLimited { .. } => f.write_str("AniList is rate limiting requests"),
            Self::Unauthorized => f.write_str("AniList refused this token: sign in to AniList again"),
            Self::Server(status) => write!(f, "AniList answered HTTP {status}"),
            Self::Query { status, message } => write!(f, "AniList refused the request (HTTP {status}): {message}"),
        }
    }
}

impl std::error::Error for Refused {}

/// The last request's time, process-wide: AniList's limit is per address, not per
/// caller, so the catalogue, the metadata and the tracker share it.
static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);

/// Waits until [`MIN_GAP`] has passed since the last request. Holding the lock
/// while sleeping is the point: concurrent callers queue behind each other.
/// A test never waits; it has no network to protect.
fn pace() {
    #[cfg(not(test))]
    {
        let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(at) = *last {
            if let Some(wait) = MIN_GAP.checked_sub(at.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        *last = Some(Instant::now());
    }
    #[cfg(test)]
    {
        let _ = (&LAST, MIN_GAP);
    }
}

/// Runs one query or mutation and returns its `data`.
///
/// `token` is sent as a bearer when given (every write needs it; reads do not).
/// A transport failure keeps its own error (host only); an HTTP or GraphQL
/// refusal is a [`Refused`] inside the `anyhow::Error`.
pub fn graphql(http: &dyn Transport, token: Option<&str>, query: &str, variables: &Value) -> Result<Value> {
    let url = Url::parse(ENDPOINT).context("AniList's address")?;
    pace();
    let answer = http.post_json_full(&url, token, &json!({ "query": query, "variables": variables })).context("AniList")?;
    let body: Option<Value> = serde_json::from_slice(&answer.body).ok();
    let status = answer.status;
    match status {
        429 => {
            let after = answer.header("retry-after").and_then(|wait| wait.trim().parse::<i64>().ok());
            // Bounded to a day: a broken header must not park an event for a year.
            let after = after.filter(|seconds| (1..=86_400).contains(seconds)).map(chrono::Duration::seconds);
            return Err(Refused::RateLimited { after }.into());
        }
        401 => return Err(Refused::Unauthorized.into()),
        500..=599 => return Err(Refused::Server(status).into()),
        _ => {}
    }
    let Some(body) = body else {
        return Err(anyhow!("AniList answered something that is not JSON (HTTP {status})"));
    };
    if let Some(errors) = body.get("errors").and_then(Value::as_array).filter(|errors| !errors.is_empty()) {
        let status = errors.iter().find_map(|error| error.get("status").and_then(Value::as_u64)).map_or(status, |status| status as u16);
        if status == 401 {
            return Err(Refused::Unauthorized.into());
        }
        let message = errors.iter().filter_map(|error| error.get("message").and_then(Value::as_str)).collect::<Vec<_>>().join("; ");
        return Err(Refused::Query { status, message }.into());
    }
    if !(200..300).contains(&status) {
        return Err(Refused::Query { status, message: String::new() }.into());
    }
    Ok(body.get("data").cloned().unwrap_or(Value::Null))
}

/// The [`Refused`] an error carries, when it is one (possibly under context).
pub fn refused(error: &anyhow::Error) -> Option<&Refused> {
    error.chain().find_map(|cause| cause.downcast_ref::<Refused>())
}

#[cfg(test)]
pub(crate) mod fake {
    //! A transport that answers from a script and remembers what it was asked,
    //! shared by every module's tests.

    use std::sync::Mutex;

    use heronite_watch_core::http::{Answer, Transport};
    use serde_json::Value;
    use url::Url;

    /// One scripted answer.
    pub struct Reply {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Reply {
        pub fn ok(body: &str) -> Self {
            Self { status: 200, headers: Vec::new(), body: body.to_owned() }
        }
        pub fn status(status: u16, body: &str) -> Self {
            Self { status, headers: Vec::new(), body: body.to_owned() }
        }
        pub fn header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    /// Answers POSTs in order, GETs from `arm`. Panics when the script runs out:
    /// an unexpected request is a test failure.
    pub struct Fake {
        replies: Mutex<std::collections::VecDeque<Reply>>,
        pub arm: Option<String>,
        pub posts: Mutex<Vec<Value>>,
        pub tokens: Mutex<Vec<Option<String>>>,
        pub gets: Mutex<Vec<String>>,
    }

    impl Fake {
        pub fn new(replies: Vec<Reply>) -> Self {
            Self {
                replies: Mutex::new(replies.into()),
                arm: None,
                posts: Mutex::new(Vec::new()),
                tokens: Mutex::new(Vec::new()),
                gets: Mutex::new(Vec::new()),
            }
        }

        pub fn arm(mut self, body: &str) -> Self {
            self.arm = Some(body.to_owned());
            self
        }

        /// The `variables` of the n-th request.
        pub fn variables(&self, n: usize) -> Value {
            self.posts.lock().unwrap()[n]["variables"].clone()
        }

        /// The query text of the n-th request.
        pub fn query(&self, n: usize) -> String {
            self.posts.lock().unwrap()[n]["query"].as_str().unwrap().to_owned()
        }

        pub fn requests(&self) -> usize {
            self.posts.lock().unwrap().len()
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> anyhow::Result<Vec<u8>> {
            self.gets.lock().unwrap().push(url.to_string());
            match &self.arm {
                Some(body) => Ok(body.clone().into_bytes()),
                None => panic!("unexpected GET {url}"),
            }
        }
        fn post_json(&self, url: &Url, _: &Value) -> anyhow::Result<Vec<u8>> {
            panic!("AniList goes through post_json_full: {url}")
        }
        fn post_json_full(&self, _: &Url, token: Option<&str>, body: &Value) -> anyhow::Result<Answer> {
            self.posts.lock().unwrap().push(body.clone());
            self.tokens.lock().unwrap().push(token.map(str::to_owned));
            let reply = self.replies.lock().unwrap().pop_front().expect("an unexpected extra request");
            Ok(Answer { status: reply.status, headers: reply.headers, body: reply.body.into_bytes() })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Fake, Reply};
    use super::*;

    #[test]
    fn a_rate_limit_carries_the_wait_it_named() {
        let fake = Fake::new(vec![Reply::status(429, "{}").header("Retry-After", "60")]);
        let error = graphql(&fake, None, "{x}", &json!({})).unwrap_err();
        assert_eq!(refused(&error), Some(&Refused::RateLimited { after: Some(chrono::Duration::seconds(60)) }));
    }

    #[test]
    fn a_hostile_retry_after_is_not_believed() {
        let fake = Fake::new(vec![Reply::status(429, "{}").header("Retry-After", "99999999")]);
        let error = graphql(&fake, None, "{x}", &json!({})).unwrap_err();
        assert_eq!(refused(&error), Some(&Refused::RateLimited { after: None }));
    }

    #[test]
    fn graphql_errors_are_errors_and_a_401_in_the_body_is_an_unauthorized() {
        let fake = Fake::new(vec![
            Reply::status(404, r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#),
            Reply::status(200, r#"{"errors":[{"message":"Unauthorized.","status":401}],"data":null}"#),
            Reply::status(502, "<html>"),
        ]);
        let missing = graphql(&fake, None, "{x}", &json!({})).unwrap_err();
        assert_eq!(refused(&missing), Some(&Refused::Query { status: 404, message: "Not Found.".into() }));
        let dead = graphql(&fake, Some("tok"), "{x}", &json!({})).unwrap_err();
        assert_eq!(refused(&dead), Some(&Refused::Unauthorized));
        let down = graphql(&fake, None, "{x}", &json!({})).unwrap_err();
        assert_eq!(refused(&down), Some(&Refused::Server(502)));
    }

    #[test]
    fn the_data_is_returned_and_the_token_is_a_bearer_never_in_the_body() {
        let fake = Fake::new(vec![Reply::ok(r#"{"data":{"Viewer":{"id":1}}}"#)]);
        let data = graphql(&fake, Some("secret-token"), "{Viewer{id}}", &json!({"a":1})).unwrap();
        assert_eq!(data["Viewer"]["id"], 1);
        assert_eq!(fake.tokens.lock().unwrap()[0].as_deref(), Some("secret-token"));
        assert!(!fake.posts.lock().unwrap()[0].to_string().contains("secret-token"));
    }

    #[test]
    fn a_refusal_names_no_token() {
        let text = Refused::Unauthorized.to_string();
        assert!(text.contains("sign in to AniList again"), "{text}");
    }
}
