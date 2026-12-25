//! Pulling a person's AniList list into our words.
//!
//! AniList has no "what changed" query, so a pull always reads the **whole**
//! list — which is also what makes its answer one a caller may read an absent
//! title from. `MediaListCollection` answers in chunks; one chunk of 500 covers
//! nearly every list, so a pull is one request (two seconds of budget), and a
//! list past the safety ceiling says so instead of pretending to be whole.
//!
//! What an entry becomes:
//! - `CURRENT`, `REPEATING`, `COMPLETED`, `PAUSED` with progress `N`: episodes
//!   `1..=N` are watched. **Every** episode is sent, as Simkl's pull does, because
//!   the facade marks one episode per fact and an anime page reads episodes one by
//!   one: a single fact for episode `N` would leave `1..N-1` looking unwatched.
//!   A finished film is one `Movie` fact.
//! - `PLANNING`: a watchlist membership.
//! - `DROPPED`: nothing — the person gave up on it, which is neither a watch nor
//!   a wish.
//!
//! The token never leaves the credential store except as the bearer of the
//! request; nothing here logs it.

use std::collections::HashSet;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

use heronite_watch_core::provider::Ctx;
use heronite_watch_core::pull::{ListAnswer, Pulled, RemoteMembership, RemoteStanding, RemoteWatch, WatchSync};
use heronite_watch_core::tracker::{AnimeIds, TrackedTitle, TrackedView};
use heronite_watch_core::types::Standing;

use crate::client::graphql;
use crate::media::Media;
use crate::PROVIDER;

/// Entries asked per request: AniList's own maximum.
const PER_CHUNK: u32 = 500;

/// The most chunks one pull reads. A list of 5 000 entries is already far past
/// what the budget (30 a minute) should be spent on; beyond it the answer is not
/// whole and says so.
const MAX_CHUNKS: u32 = 10;

/// The most episodes one entry may expand to: a typo'd progress (`99999`) must not
/// become ninety-nine thousand records.
const MAX_EPISODES: u32 = 3000;

const QUERY: &str = "query($user:Int,$chunk:Int,$per:Int){MediaListCollection(userId:$user,type:ANIME,chunk:$chunk,perChunk:$per){\
hasNextChunk lists{entries{status progress updatedAt completedAt{year month day} media{id idMal format episodes duration seasonYear title{english userPreferred romaji}}}}}}";

/// The pull side of one signed-in AniList account.
pub struct AnilistPull;

impl WatchSync for AnilistPull {
    fn id(&self) -> &'static str {
        PROVIDER
    }

    fn name(&self) -> &'static str {
        "AniList"
    }

    /// No request: AniList has no change query, so the snapshot only names the
    /// account and [`Self::unchanged`] never claims "nothing moved".
    fn snapshot(&self, ctx: &Ctx<'_>) -> Result<Value> {
        let (_, user) = session(ctx)?;
        Ok(json!({ "user": user }))
    }

    fn unchanged(&self, _since: &Value, _now: &Value) -> bool {
        false
    }

    fn pull(&self, ctx: &Ctx<'_>, _since: Option<&Value>, _now: &Value) -> Result<Pulled> {
        let (token, user) = session(ctx)?;
        let mut pulled = Pulled::default();
        let mut seen = HashSet::new();
        let mut whole = false;
        for chunk in 1..=MAX_CHUNKS {
            let data = graphql(ctx.http, Some(&token), QUERY, &json!({ "user": user, "chunk": chunk, "per": PER_CHUNK }))
                .context("AniList list")?;
            let collection: Collection =
                serde_json::from_value(data.get("MediaListCollection").cloned().unwrap_or_default()).context("AniList list")?;
            for list in collection.lists {
                for entry in list.entries {
                    // A custom list repeats entries of the status lists.
                    if seen.insert(entry.media.id) {
                        entry.into_pulled(&mut pulled);
                    }
                }
            }
            if !collection.has_next_chunk {
                whole = true;
                break;
            }
        }
        // A list read past the ceiling is a partial answer: a title only the
        // unread part held would look removed.
        if whole {
            pulled.lists = ListAnswer::Whole;
        } else {
            log::warn!("AniList: the list is longer than {MAX_CHUNKS} chunks; the rest is left for a later pull");
        }
        Ok(pulled)
    }
}

/// The token and the account id of the signed-in session.
fn session(ctx: &Ctx<'_>) -> Result<(String, u64)> {
    let secret = ctx.credentials.get(PROVIDER)?.ok_or_else(|| anyhow!("AniList is not connected: sign in first"))?;
    let value = secret.value();
    let token = value.get("token").and_then(Value::as_str).filter(|token| !token.is_empty());
    let user = value.get("id").and_then(Value::as_u64);
    match (token, user) {
        (Some(token), Some(user)) => Ok((token.to_owned(), user)),
        _ => Err(anyhow!("AniList is not connected: sign in first")),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Collection {
    #[serde(rename = "hasNextChunk")]
    has_next_chunk: bool,
    lists: Vec<List>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct List {
    entries: Vec<Entry>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    status: Option<String>,
    progress: Option<u32>,
    /// Seconds since the epoch.
    #[serde(rename = "updatedAt")]
    updated_at: Option<i64>,
    /// The day it was finished, as the person keeps it.
    #[serde(rename = "completedAt")]
    completed_at: Option<Day>,
    media: Media,
}

/// AniList's own date, any part of which may be missing.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Day {
    year: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
}

impl Day {
    /// Its noon: the same day on every clock but the furthest ones.
    fn noon(&self) -> Option<DateTime<Utc>> {
        Some(NaiveDate::from_ymd_opt(self.year?, self.month?, self.day?)?.and_hms_opt(12, 0, 0)?.and_utc())
    }
}

impl Entry {
    /// Adds what this entry says to `pulled`.
    fn into_pulled(self, pulled: &mut Pulled) {
        let Some(name) = self.media.name() else {
            pulled.skipped += 1;
            return;
        };
        let title = TrackedTitle {
            imdb: None,
            kind: self.media.kind().to_owned(),
            title: name,
            year: self.media.year(),
            anime: Some(AnimeIds { anilist: Some(self.media.id), mal: self.media.id_mal, ..AnimeIds::default() }),
        };
        // The day it was finished, when it is kept: a note or a score written later
        // moves `updatedAt`, and would date an old watch today.
        let finished = self.completed_at.as_ref().and_then(Day::noon).filter(|_| self.status.as_deref() == Some("COMPLETED"));
        let at = finished.or_else(|| self.updated_at.filter(|at| *at > 0).and_then(|at| DateTime::<Utc>::from_timestamp(at, 0)));
        let minutes = self.media.duration.filter(|minutes| *minutes > 0);
        let movie = self.media.kind() == "movie";
        if self.status.as_deref().is_some_and(|status| !status.is_empty() && status != "PLANNING") {
            pulled.elsewhere.push(title.clone());
        }
        let standing = match self.status.as_deref() {
            Some("CURRENT" | "REPEATING") => Some(Some(Standing::Watching)),
            Some("COMPLETED") => Some(Some(Standing::Completed)),
            Some("PAUSED") => Some(Some(Standing::OnHold)),
            Some("DROPPED") => Some(Some(Standing::Dropped)),
            Some("PLANNING") => Some(None),
            _ => None,
        };
        if let Some(standing) = standing.filter(|_| !movie) {
            pulled.standings.push(RemoteStanding { title: title.clone(), standing });
        }
        match self.status.as_deref() {
            Some("PLANNING") => pulled.memberships.push(RemoteMembership { title, list: "watchlist".into(), member: true }),
            Some("COMPLETED") if movie => pulled.watches.push(RemoteWatch { title, view: TrackedView::Movie, at, minutes }),
            // A film is watched whole or not at all: a half-watched one is no fact.
            Some("CURRENT" | "REPEATING" | "PAUSED") if movie => {}
            Some(status @ ("CURRENT" | "REPEATING" | "COMPLETED" | "PAUSED")) => {
                let progress = self.progress.unwrap_or(0);
                // A finished entry the person never counted still means "all of it".
                let watched = match (status, progress, self.media.episodes) {
                    ("COMPLETED", 0, Some(total)) => total,
                    _ => progress,
                };
                for number in 1..=watched.min(MAX_EPISODES) {
                    pulled.watches.push(RemoteWatch {
                        title: title.clone(),
                        view: TrackedView::Episode { season: 1, number },
                        at,
                        minutes,
                    });
                }
            }
            // DROPPED, and a status AniList adds later: nothing to say.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::client::fake::{Fake, Reply};
    use crate::client::{refused, Refused};
    use heronite_watch_core::provider::{Credentials, Secret};

    struct Store(Option<Secret>);

    impl Credentials for Store {
        fn get(&self, provider: &str) -> heronite_watch_core::Result<Option<Secret>> {
            assert_eq!(provider, PROVIDER);
            Ok(self.0.clone())
        }
        fn set(&self, _: &str, _: &Secret) -> heronite_watch_core::Result<()> {
            unreachable!("a pull never writes the session")
        }
        fn clear(&self, _: &str) -> heronite_watch_core::Result<()> {
            unreachable!()
        }
    }

    fn signed_in() -> Store {
        Store(Some(Secret::new(json!({ "token": "secret-token", "id": 7, "name": "Someone" }))))
    }

    /// The shape AniList answers with, trimmed to what a pull reads.
    const LIST: &str = r#"{"data":{"MediaListCollection":{"hasNextChunk":false,"lists":[
      {"name":"Watching","status":"CURRENT","entries":[
        {"status":"CURRENT","progress":3,"updatedAt":1767225600,
         "media":{"id":21,"idMal":21,"format":"TV","episodes":null,"seasonYear":1999,"title":{"english":"One Piece","userPreferred":"ONE PIECE","romaji":"ONE PIECE"}}}]},
      {"name":"Completed","status":"COMPLETED","entries":[
        {"status":"COMPLETED","progress":1,"updatedAt":1767225600,
         "media":{"id":199,"idMal":199,"format":"MOVIE","episodes":1,"seasonYear":2001,"title":{"english":"Spirited Away","userPreferred":"Sen to Chihiro no Kamikakushi","romaji":"Sen to Chihiro no Kamikakushi"}}},
        {"status":"COMPLETED","progress":0,"updatedAt":0,
         "media":{"id":5,"idMal":null,"format":"OVA","episodes":2,"seasonYear":null,"title":{"english":null,"userPreferred":"A Short OVA","romaji":"A Short OVA"}}}]},
      {"name":"Planning","status":"PLANNING","entries":[
        {"status":"PLANNING","progress":0,"updatedAt":1767225600,
         "media":{"id":16498,"idMal":16498,"format":"TV","episodes":25,"seasonYear":2013,"title":{"english":"Attack on Titan","userPreferred":"Shingeki no Kyojin","romaji":"Shingeki no Kyojin"}}}]},
      {"name":"Dropped","status":"DROPPED","entries":[
        {"status":"DROPPED","progress":4,"updatedAt":1767225600,
         "media":{"id":9,"idMal":9,"format":"TV","episodes":12,"seasonYear":2010,"title":{"english":"Dropped Show","userPreferred":"Dropped Show","romaji":"Dropped Show"}}}]},
      {"name":"Favourites","status":null,"entries":[
        {"status":"CURRENT","progress":3,"updatedAt":1767225600,
         "media":{"id":21,"idMal":21,"format":"TV","episodes":null,"seasonYear":1999,"title":{"english":"One Piece","userPreferred":"ONE PIECE","romaji":"ONE PIECE"}}}]}
    ]}}}"#;

    fn pull(fake: &Fake) -> Pulled {
        let credentials = signed_in();
        let ctx = Ctx { http: fake, credentials: &credentials };
        AnilistPull.pull(&ctx, None, &json!({})).unwrap()
    }

    #[test]
    fn a_list_becomes_watched_episodes_films_and_watchlist_rows() {
        let fake = Fake::new(vec![Reply::ok(LIST)]);
        let pulled = pull(&fake);

        assert_eq!(fake.requests(), 1, "one request for the whole list");
        assert_eq!(fake.variables(0), json!({"user": 7, "chunk": 1, "per": 500}));
        assert_eq!(fake.tokens.lock().unwrap()[0].as_deref(), Some("secret-token"));
        assert!(fake.query(0).contains("MediaListCollection"));
        assert_eq!(pulled.lists, ListAnswer::Whole);

        let mut by_title: HashMap<&str, Vec<&TrackedView>> = HashMap::new();
        for watch in &pulled.watches {
            by_title.entry(watch.title.title.as_str()).or_default().push(&watch.view);
        }
        let one_piece: Vec<_> = by_title["One Piece"].iter().map(|view| (*view).clone()).collect();
        assert_eq!(
            one_piece,
            (1..=3).map(|number| TrackedView::Episode { season: 1, number }).collect::<Vec<_>>(),
            "episodes 1..=3, once: the custom list repeating the entry adds nothing"
        );
        assert_eq!(by_title["Spirited Away"], vec![&TrackedView::Movie]);
        assert_eq!(by_title["A Short OVA"].len(), 2, "completed with no count means every episode");
        assert!(!by_title.contains_key("Dropped Show"), "dropped is neither a watch nor a wish");

        let first = pulled.watches.iter().find(|watch| watch.title.title == "One Piece").unwrap();
        assert_eq!(first.title.kind, "series");
        assert_eq!(first.title.imdb, None);
        assert_eq!(first.title.anime, Some(AnimeIds { anilist: Some(21), mal: Some(21), ..AnimeIds::default() }));
        assert_eq!(first.at.map(|at| at.timestamp()), Some(1_767_225_600));
        let film = pulled.watches.iter().find(|watch| watch.title.title == "Spirited Away").unwrap();
        assert_eq!((film.title.kind.as_str(), film.title.year.as_deref()), ("movie", Some("2001")));

        let elsewhere: Vec<_> = pulled.elsewhere.iter().map(|title| title.title.as_str()).collect();
        assert_eq!(elsewhere, ["One Piece", "Spirited Away", "A Short OVA", "Dropped Show"], "all but the planned one");
        assert_eq!(pulled.elsewhere[0].anime, Some(AnimeIds { anilist: Some(21), mal: Some(21), ..AnimeIds::default() }));

        assert_eq!(pulled.memberships.len(), 1);
        let planned = &pulled.memberships[0];
        assert_eq!((planned.list.as_str(), planned.member, planned.title.title.as_str()), ("watchlist", true, "Attack on Titan"));
        assert_eq!(planned.title.anime.as_ref().unwrap().anilist, Some(16498));
    }

    #[test]
    fn a_list_in_chunks_is_read_until_the_last() {
        let first = r#"{"data":{"MediaListCollection":{"hasNextChunk":true,"lists":[{"entries":[
          {"status":"PLANNING","progress":0,"updatedAt":1,"media":{"id":1,"format":"TV","title":{"romaji":"One"}}}]}]}}}"#;
        let second = r#"{"data":{"MediaListCollection":{"hasNextChunk":false,"lists":[{"entries":[
          {"status":"PLANNING","progress":0,"updatedAt":1,"media":{"id":2,"format":"TV","title":{"romaji":"Two"}}}]}]}}}"#;
        let fake = Fake::new(vec![Reply::ok(first), Reply::ok(second)]);
        let pulled = pull(&fake);
        assert_eq!(fake.requests(), 2);
        assert_eq!(fake.variables(1)["chunk"], 2);
        assert_eq!(pulled.memberships.len(), 2);
        assert_eq!(pulled.lists, ListAnswer::Whole);
    }

    #[test]
    fn a_list_that_never_ends_is_not_called_whole() {
        let more = r#"{"data":{"MediaListCollection":{"hasNextChunk":true,"lists":[]}}}"#;
        let fake = Fake::new((0..MAX_CHUNKS).map(|_| Reply::ok(more)).collect());
        let pulled = pull(&fake);
        assert_eq!(fake.requests() as u32, MAX_CHUNKS);
        assert_eq!(pulled.lists, ListAnswer::Delta, "a title in the unread part would look removed");
    }

    #[test]
    fn signed_out_is_an_error_and_a_refused_token_is_unauthorized() {
        let fake = Fake::new(vec![Reply::status(401, "{}")]);
        let out = Store(None);
        let ctx = Ctx { http: &fake, credentials: &out };
        let error = AnilistPull.snapshot(&ctx).unwrap_err();
        assert!(error.to_string().contains("sign in"), "{error}");
        assert_eq!(fake.requests(), 0);

        let credentials = signed_in();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let error = AnilistPull.pull(&ctx, None, &json!({})).unwrap_err();
        assert_eq!(refused(&error), Some(&Refused::Unauthorized));
        assert!(!format!("{error:#}").contains("secret-token"));
    }

    #[test]
    fn the_snapshot_names_the_account_and_never_claims_nothing_moved() {
        let fake = Fake::new(vec![]);
        let credentials = signed_in();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let now = AnilistPull.snapshot(&ctx).unwrap();
        assert_eq!(now, json!({"user": 7}));
        assert!(!AnilistPull.unchanged(&now, &now));
    }
}
