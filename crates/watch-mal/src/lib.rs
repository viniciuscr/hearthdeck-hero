//! MyAnimeList as a Watch **tracker**, and nothing else.
//!
//! MyAnimeList (MAL) keeps an anime list: a status, a count of watched episodes
//! and a score per entry. It plays nothing and, here, supplies no catalogue or
//! metadata; it follows the local record, as every tracker does.
//!
//! - [`auth`]: OAuth 2 authorization code with PKCE. MAL registers this app as
//!   type "Other" (a public client: **no client secret**) and supports only
//!   `code_challenge_method=plain`, so the challenge is the verifier itself and
//!   the verifier is the one secret of the flow. The person opens the
//!   authorize page, approves, and pastes back the code (or the whole address
//!   the page ended on); the access token lasts about a month and is renewed
//!   with the refresh token.
//! - [`tracker`]: [`MalTracker`] maps an event onto `my_list_status`. MAL counts
//!   episodes within one anime entry, which is how a `TrackedView::Episode`'s
//!   number is counted for an anime, so no season arithmetic is needed. The MAL
//!   id is the title's own, or comes from ARM (`heronite-watch-animeids`).
//!
//! - [`pull`]: [`MalPull`] reads the whole list back (watching, completed and
//!   on-hold as watched episodes, plan-to-watch as the watchlist).
//!
//! The client id belongs to the app, not to the person: the build carries it
//! (`HEARTHDECK_MAL_CLIENT_ID`) or the bootstrap writes [`CLIENT_ID_FILE`].
//! Neither it nor a token is ever logged.

pub mod auth;
pub mod pull;
pub mod tracker;

pub use auth::{Pkce, Tokens, PROVIDER};
pub use pull::MalPull;
pub use tracker::MalTracker;

/// The file a machine keeps the app's client id in, under the config folder
/// (`~/.config/hearthdeck/mal-client-id`): what the bootstrap writes, adopted
/// into the credential store once.
pub const CLIENT_ID_FILE: &str = "mal-client-id";

/// The client id this build carries (`HEARTHDECK_MAL_CLIENT_ID` when it was
/// compiled). Every MAL call, the sign-in included, needs one.
pub fn built_in_client_id() -> Option<&'static str> {
    option_env!("HEARTHDECK_MAL_CLIENT_ID").map(str::trim).filter(|id| !id.is_empty())
}

/// The client id a [`CLIENT_ID_FILE`] holds (`text`, its contents), when it
/// holds something. The caller reads the file: a provider crate opens none.
pub fn client_id_from(text: &str) -> Option<String> {
    let line = text.lines().next().unwrap_or_default().trim();
    // What a person pastes carries whatever the source had around it.
    let client_id = line.trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace()).to_owned();
    (!client_id.is_empty()).then_some(client_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_client_id_file_is_read_past_what_a_paste_carries() {
        assert_eq!(client_id_from("\"abc123\"\nignored\n").as_deref(), Some("abc123"));
        assert_eq!(client_id_from("   \n"), None);
        assert_eq!(client_id_from(""), None);
    }
}
