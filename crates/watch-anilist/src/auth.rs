//! AniList's sign-in: the implicit grant, finished by a paste.
//!
//! AniList has no client secret and no refresh: the person opens
//! [`authorize_url`], approves, and AniList lands on the client's redirect URL
//! with `#access_token=…` (or shows the token on its PIN page). The token lasts a
//! year. The app has no redirect it can listen on, so what comes back is pasted,
//! and [`token_from`] takes whichever shape it was pasted in. The token is a
//! credential: it is never logged and never put in an error.

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;

use heronite_watch_core::http::Transport;

use crate::client::graphql;

/// Where the person approves the app.
const AUTHORIZE: &str = "https://anilist.co/api/v2/oauth/authorize";

/// A token is a long JWT; anything shorter is a stray word, not a paste.
const MIN_TOKEN: usize = 16;

/// The page that asks the person to approve client `client_id`.
pub fn authorize_url(client_id: &str) -> String {
    format!("{AUTHORIZE}?client_id={}&response_type=token", client_id.trim())
}

/// The token in what a person pasted: the bare token, the whole address AniList
/// redirected to, or just its fragment (`access_token=…&token_type=Bearer&…`).
pub fn token_from(text: &str) -> Option<String> {
    let text = text.trim().trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
    let token = match text.find("access_token=") {
        Some(at) => {
            let rest = &text[at + "access_token=".len()..];
            rest.split(|c: char| matches!(c, '&' | '#' | '"' | '\'') || c.is_whitespace()).next().unwrap_or_default()
        }
        None => text,
    };
    let jwt = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    (token.len() >= MIN_TOKEN && token.chars().all(jwt)).then(|| token.to_owned())
}

/// Who a token belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Viewer {
    pub id: u64,
    pub name: String,
}

/// The account `token` signs in as; an error (a [`crate::Refused::Unauthorized`])
/// when AniList does not accept it.
pub fn viewer(http: &dyn Transport, token: &str) -> Result<Viewer> {
    let data = graphql(http, Some(token), "{Viewer{id name}}", &json!({}))?;
    serde_json::from_value(data.get("Viewer").cloned().unwrap_or_default()).context("AniList's account")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::fake::{Fake, Reply};
    use crate::client::{refused, Refused};

    const TOKEN: &str = "eyJ0eXAiOiJKV1QiLCJhbGciOiJSUzI1NiJ9.eyJhdWQiOiIxIn0.c2lnbmF0dXJl";

    #[test]
    fn the_authorize_url_asks_for_a_token() {
        assert_eq!(authorize_url(" 1234 "), "https://anilist.co/api/v2/oauth/authorize?client_id=1234&response_type=token");
    }

    #[test]
    fn a_token_is_found_however_it_was_pasted() {
        assert_eq!(token_from(TOKEN).as_deref(), Some(TOKEN), "bare");
        assert_eq!(token_from(&format!("  {TOKEN}\n")).as_deref(), Some(TOKEN), "trimmed");
        assert_eq!(token_from(&format!("\"{TOKEN}\"")).as_deref(), Some(TOKEN), "quoted");
        let fragment = format!("access_token={TOKEN}&token_type=Bearer&expires_in=31536000");
        assert_eq!(token_from(&fragment).as_deref(), Some(TOKEN), "fragment");
        let url = format!("https://example.invalid/cb#access_token={TOKEN}&token_type=Bearer&expires_in=31536000");
        assert_eq!(token_from(&url).as_deref(), Some(TOKEN), "whole address");
        let last = format!("https://example.invalid/cb#token_type=Bearer&access_token={TOKEN}");
        assert_eq!(token_from(&last).as_deref(), Some(TOKEN), "token last");
    }

    #[test]
    fn what_is_not_a_token_is_not_taken() {
        for text in ["", "   ", "hello", "two words that are long enough", "https://anilist.co/api/v2/oauth/pin", "access_token=&x=1"] {
            assert_eq!(token_from(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_viewer_is_read_with_the_token_and_a_dead_one_is_unauthorized() {
        let fake = Fake::new(vec![
            Reply::ok(r#"{"data":{"Viewer":{"id":42,"name":"someone"}}}"#),
            Reply::status(401, r#"{"errors":[{"message":"Invalid token","status":400}]}"#),
        ]);
        assert_eq!(viewer(&fake, TOKEN).unwrap(), Viewer { id: 42, name: "someone".into() });
        assert_eq!(fake.tokens.lock().unwrap()[0].as_deref(), Some(TOKEN));
        let error = viewer(&fake, "bad").unwrap_err();
        assert_eq!(refused(&error), Some(&Refused::Unauthorized));
    }
}
