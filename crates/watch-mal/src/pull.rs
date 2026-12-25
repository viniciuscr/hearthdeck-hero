//! Pulling a person's MyAnimeList list into our words.
//!
//! MAL has no "what changed" query either, so a pull reads the **whole** list
//! (`/users/@me/animelist`, 1000 rows a page, following `paging.next`), which is
//! what lets the caller read an absent title as removed. A list past the page
//! ceiling is not called whole.
//!
//! What an entry becomes is what AniList's pull does, in MAL's words:
//! - `watching`, `completed`, `on_hold` with `num_episodes_watched` = `N`:
//!   episodes `1..=N` are watched, **each as its own fact** (the facade marks one
//!   episode per fact, and an anime page reads them one by one, as it does for
//!   Simkl's pull). A finished film is one `Movie` fact.
//! - `plan_to_watch`: a watchlist membership.
//! - `dropped`: nothing.
//!
//! `paging.next` is a URL the server wrote, and the bearer goes with it: it is
//! only followed while it stays on MAL's API host over https, so a hostile answer
//! cannot send the token elsewhere. The token is never logged.

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use heronite_watch_core::http::HttpStatus;
use heronite_watch_core::provider::Ctx;
use heronite_watch_core::pull::{ListAnswer, Pulled, RemoteMembership, RemoteStanding, RemoteWatch, WatchSync};
use heronite_watch_core::tracker::{AnimeIds, TrackedTitle, TrackedView};
use heronite_watch_core::types::Standing;

use crate::auth::{session_tokens, PROVIDER};
use crate::tracker::API;

/// The most pages one pull reads (20 000 entries at 1000 a page).
const MAX_PAGES: usize = 20;

/// The most episodes one entry may expand to: a typo'd count must not become a
/// flood of records.
const MAX_EPISODES: u32 = 3000;

/// The list's first page. `nsfw=true` because without it MAL leaves adult
/// titles out of the answer, and this pull claims to be the **whole** list: a
/// title missing from it would read as removed (and filter nothing locally).
const FIRST: &str =
    "/users/@me/animelist?fields=list_status,num_episodes,media_type,start_season,average_episode_duration&limit=1000&nsfw=true";

/// The pull side of one signed-in MyAnimeList account.
pub struct MalPull;

impl WatchSync for MalPull {
    fn id(&self) -> &'static str {
        PROVIDER
    }

    fn name(&self) -> &'static str {
        "MyAnimeList"
    }

    /// No request beyond renewing the session: MAL has no change query, so the
    /// snapshot only says whose list it was and [`Self::unchanged`] never claims
    /// "nothing moved".
    fn snapshot(&self, ctx: &Ctx<'_>) -> Result<Value> {
        token(ctx)?;
        Ok(json!({ "list": "animelist" }))
    }

    fn unchanged(&self, _since: &Value, _now: &Value) -> bool {
        false
    }

    fn pull(&self, ctx: &Ctx<'_>, _since: Option<&Value>, _now: &Value) -> Result<Pulled> {
        let token = token(ctx)?;
        let mut pulled = Pulled::default();
        let mut next = Some(Url::parse(&format!("{API}{FIRST}")).context("MyAnimeList's address")?);
        let mut whole = false;
        for page in 0..MAX_PAGES {
            let Some(url) = next.take() else {
                whole = true;
                break;
            };
            if page > 0 {
                // MAL does not publish a limit; one request a second is what
                // the tracker keeps to.
                #[cfg(not(test))]
                std::thread::sleep(crate::tracker::GAP);
            }
            let (status, body) = ctx.http.get_bearer_answer(&url, &token).context("MyAnimeList list")?;
            if !(200..300).contains(&status) {
                return Err(HttpStatus::new(&url, status).into());
            }
            let answer: Page = serde_json::from_slice(&body).context("MyAnimeList list")?;
            for row in answer.data {
                row.into_pulled(&mut pulled);
            }
            next = answer.paging.next.as_deref().map(str::trim).filter(|next| !next.is_empty()).map(follow).transpose()?;
        }
        // Out of pages with one still promised is a partial answer.
        whole |= next.is_none();
        if whole {
            pulled.lists = ListAnswer::Whole;
        } else {
            log::warn!("MyAnimeList: the list is longer than {MAX_PAGES} pages; the rest is left for a later pull");
        }
        Ok(pulled)
    }
}

/// The access token, renewed when it is near its end.
fn token(ctx: &Ctx<'_>) -> Result<String> {
    session_tokens(ctx.http, ctx.credentials)?
        .map(|(_, tokens)| tokens.access_token)
        .ok_or_else(|| anyhow!("MyAnimeList is not connected: sign in first"))
}

/// A `paging.next` the bearer may follow: MAL's own API host, over https.
fn follow(next: &str) -> Result<Url> {
    let url = Url::parse(next).map_err(|_| anyhow!("MyAnimeList sent a page address that is not one"))?;
    let api = Url::parse(API).expect("a constant address");
    if url.scheme() != "https" || url.host_str() != api.host_str() || url.port().is_some() {
        return Err(anyhow!("MyAnimeList sent a next page on another host; not following it with the sign-in"));
    }
    Ok(url)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Page {
    data: Vec<Row>,
    paging: Paging,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Paging {
    next: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    node: Node,
    list_status: ListStatus,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Node {
    id: u64,
    title: String,
    media_type: Option<String>,
    num_episodes: Option<u32>,
    start_season: Option<Season>,
    /// Seconds; a film's is its length.
    average_episode_duration: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Season {
    year: Option<i32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ListStatus {
    status: String,
    num_episodes_watched: u32,
    /// RFC 3339 with an offset.
    updated_at: Option<String>,
    /// The day it was finished, as the person keeps it: `2019-09-24`, or less of it.
    finish_date: Option<String>,
}

impl Row {
    /// Adds what this row says to `pulled`.
    fn into_pulled(self, pulled: &mut Pulled) {
        let Row { node, list_status } = self;
        let name = node.title.trim();
        if node.id == 0 || name.is_empty() {
            pulled.skipped += 1;
            return;
        }
        let movie = node.media_type.as_deref() == Some("movie");
        let title = TrackedTitle {
            imdb: None,
            kind: if movie { "movie" } else { "series" }.into(),
            title: name.to_owned(),
            year: node.start_season.and_then(|season| season.year).map(|year| year.to_string()),
            anime: Some(AnimeIds { mal: Some(node.id), ..AnimeIds::default() }),
        };
        let minutes = node.average_episode_duration.map(|seconds| seconds.div_ceil(60)).filter(|minutes| *minutes > 0);
        // The day it was finished, when it is kept: a score given later moves
        // `updated_at`, and would date an old watch today.
        let finished = list_status
            .finish_date
            .as_deref()
            .filter(|_| list_status.status == "completed")
            .and_then(|day| Some(day.trim().parse::<NaiveDate>().ok()?.and_hms_opt(12, 0, 0)?.and_utc()));
        let updated =
            list_status.updated_at.as_deref().and_then(|at| DateTime::parse_from_rfc3339(at.trim()).ok()).map(|at| at.with_timezone(&Utc));
        let at = finished.or(updated);
        if !matches!(list_status.status.as_str(), "" | "plan_to_watch") {
            pulled.elsewhere.push(title.clone());
        }
        let standing = match list_status.status.as_str() {
            "watching" => Some(Some(Standing::Watching)),
            "completed" => Some(Some(Standing::Completed)),
            "on_hold" => Some(Some(Standing::OnHold)),
            "dropped" => Some(Some(Standing::Dropped)),
            "plan_to_watch" => Some(None),
            _ => None,
        };
        if let Some(standing) = standing.filter(|_| !movie) {
            pulled.standings.push(RemoteStanding { title: title.clone(), standing });
        }
        match list_status.status.as_str() {
            "plan_to_watch" => pulled.memberships.push(RemoteMembership { title, list: "watchlist".into(), member: true }),
            "completed" if movie => pulled.watches.push(RemoteWatch { title, view: TrackedView::Movie, at, minutes }),
            // A film is watched whole or not at all: a half-watched one is no fact.
            "watching" | "on_hold" if movie => {}
            status @ ("watching" | "completed" | "on_hold") => {
                // A finished entry the person never counted still means "all of it".
                let watched = match (status, list_status.num_episodes_watched, node.num_episodes) {
                    ("completed", 0, Some(total)) => total,
                    (_, watched, _) => watched,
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
            // dropped, and a status MAL adds later: nothing to say.
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::auth::{secret_with_tokens, Tokens};
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};

    struct Store(Option<Secret>);

    impl Credentials for Store {
        fn get(&self, provider: &str) -> heronite_watch_core::Result<Option<Secret>> {
            assert_eq!(provider, PROVIDER);
            Ok(self.0.clone())
        }
        fn set(&self, _: &str, _: &Secret) -> heronite_watch_core::Result<()> {
            unreachable!("a fresh session is not rewritten")
        }
        fn clear(&self, _: &str) -> heronite_watch_core::Result<()> {
            unreachable!()
        }
    }

    fn signed_in() -> Store {
        let tokens =
            Tokens { access_token: "mal-secret".into(), refresh_token: "r".into(), expires_at: Utc::now() + chrono::Duration::days(20) };
        Store(Some(secret_with_tokens("client", &tokens)))
    }

    /// Answers each GET in order and remembers what was asked.
    struct Fake {
        pages: Mutex<std::collections::VecDeque<(u16, &'static str)>>,
        seen: Mutex<Vec<(String, String)>>,
    }

    impl Fake {
        fn new(pages: Vec<(u16, &'static str)>) -> Self {
            Self { pages: Mutex::new(pages.into()), seen: Mutex::new(Vec::new()) }
        }
        fn urls(&self) -> Vec<String> {
            self.seen.lock().unwrap().iter().map(|(url, _)| url.clone()).collect()
        }
    }

    impl Transport for Fake {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!("a pull reads with the bearer")
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!("a pull reads")
        }
        fn get_bearer_answer(&self, url: &Url, token: &str) -> Result<(u16, Vec<u8>)> {
            self.seen.lock().unwrap().push((url.to_string(), token.to_owned()));
            let (status, body) = self.pages.lock().unwrap().pop_front().expect("an unexpected extra request");
            Ok((status, body.as_bytes().to_vec()))
        }
    }

    /// The shape MAL documents for `GET /users/@me/animelist`, trimmed.
    const PAGE: &str = r#"{"data":[
      {"node":{"id":21,"title":"One Piece","media_type":"tv","num_episodes":0,"start_season":{"year":1999,"season":"fall"}},
       "list_status":{"status":"watching","score":0,"num_episodes_watched":3,"is_rewatching":false,"updated_at":"2026-01-01T10:00:00+00:00"}},
      {"node":{"id":199,"title":"Sen to Chihiro no Kamikakushi","media_type":"movie","num_episodes":1,"start_season":{"year":2001,"season":"summer"}},
       "list_status":{"status":"completed","num_episodes_watched":1,"updated_at":"2026-01-02T10:00:00+00:00"}},
      {"node":{"id":5,"title":"A Short OVA","media_type":"ova","num_episodes":2},
       "list_status":{"status":"completed","num_episodes_watched":0,"updated_at":"2026-01-02T10:00:00+00:00"}},
      {"node":{"id":16498,"title":"Shingeki no Kyojin","media_type":"tv","num_episodes":25,"start_season":{"year":2013,"season":"spring"}},
       "list_status":{"status":"plan_to_watch","num_episodes_watched":0,"updated_at":"2026-01-03T10:00:00+00:00"}},
      {"node":{"id":9,"title":"Dropped Show","media_type":"tv","num_episodes":12},
       "list_status":{"status":"dropped","num_episodes_watched":4,"updated_at":"2026-01-03T10:00:00+00:00"}},
      {"node":{"id":11,"title":"Paused Show","media_type":"tv","num_episodes":12},
       "list_status":{"status":"on_hold","num_episodes_watched":2,"updated_at":"2026-01-03T10:00:00+00:00"}}
    ],"paging":{}}"#;

    fn pull(fake: &Fake) -> Result<Pulled> {
        let credentials = signed_in();
        MalPull.pull(&Ctx { http: fake, credentials: &credentials }, None, &json!({}))
    }

    #[test]
    fn a_list_becomes_watched_episodes_films_and_watchlist_rows() {
        let fake = Fake::new(vec![(200, PAGE)]);
        let pulled = pull(&fake).unwrap();

        let urls = fake.urls();
        assert_eq!(urls.len(), 1);
        assert!(urls[0].starts_with("https://api.myanimelist.net/v2/users/@me/animelist?"), "{}", urls[0]);
        for field in ["fields=list_status%2Cnum_episodes%2Cmedia_type%2Cstart_season", "limit=1000", "nsfw=true"] {
            assert!(urls[0].contains(field) || urls[0].contains(&field.replace("%2C", ",")), "{field} in {}", urls[0]);
        }
        assert_eq!(fake.seen.lock().unwrap()[0].1, "mal-secret");
        assert_eq!(pulled.lists, ListAnswer::Whole);

        let count = |name: &str| pulled.watches.iter().filter(|watch| watch.title.title == name).count();
        assert_eq!(count("One Piece"), 3, "episodes 1..=3");
        assert_eq!(count("Sen to Chihiro no Kamikakushi"), 1);
        assert_eq!(count("A Short OVA"), 2, "completed with no count means every episode");
        assert_eq!(count("Paused Show"), 2);
        assert_eq!(count("Dropped Show"), 0);

        let episode = pulled.watches.iter().find(|watch| watch.title.title == "One Piece").unwrap();
        assert_eq!(episode.view, TrackedView::Episode { season: 1, number: 1 });
        assert_eq!((episode.title.kind.as_str(), episode.title.imdb.clone()), ("series", None));
        assert_eq!(episode.title.anime, Some(AnimeIds { mal: Some(21), ..AnimeIds::default() }));
        assert_eq!(episode.title.year.as_deref(), Some("1999"));
        assert_eq!(episode.at.map(|at| at.to_rfc3339()), Some("2026-01-01T10:00:00+00:00".to_owned()));
        let film = pulled.watches.iter().find(|watch| watch.title.title.starts_with("Sen")).unwrap();
        assert_eq!((film.view.clone(), film.title.kind.as_str()), (TrackedView::Movie, "movie"));

        let elsewhere: Vec<_> = pulled.elsewhere.iter().map(|title| title.anime.as_ref().and_then(|ids| ids.mal).unwrap()).collect();
        assert_eq!(elsewhere, [21, 199, 5, 9, 11], "all but the planned one");

        assert_eq!(pulled.memberships.len(), 1);
        assert_eq!(pulled.memberships[0].title.title, "Shingeki no Kyojin");
        assert_eq!((pulled.memberships[0].list.as_str(), pulled.memberships[0].member), ("watchlist", true));
    }

    #[test]
    fn pages_are_followed_on_mal_and_nowhere_else() {
        let first = r#"{"data":[{"node":{"id":1,"title":"One"},"list_status":{"status":"plan_to_watch"}}],
            "paging":{"next":"https://api.myanimelist.net/v2/users/@me/animelist?offset=1000&limit=1000"}}"#;
        let second = r#"{"data":[{"node":{"id":2,"title":"Two"},"list_status":{"status":"plan_to_watch"}}],"paging":{}}"#;
        let fake = Fake::new(vec![(200, first), (200, second)]);
        let pulled = pull(&fake).unwrap();
        assert_eq!(pulled.memberships.len(), 2);
        assert_eq!(pulled.lists, ListAnswer::Whole);
        assert!(fake.urls()[1].contains("offset=1000"));

        let hostile = r#"{"data":[],"paging":{"next":"https://evil.example/v2/users/@me/animelist?offset=1000"}}"#;
        let fake = Fake::new(vec![(200, hostile)]);
        let error = pull(&fake).unwrap_err();
        assert!(error.to_string().contains("another host"), "{error}");
        assert_eq!(fake.urls().len(), 1, "the token never went to the other host");
    }

    #[test]
    fn a_list_that_never_ends_is_not_called_whole() {
        let more = r#"{"data":[],"paging":{"next":"https://api.myanimelist.net/v2/users/@me/animelist?offset=1"}}"#;
        let fake = Fake::new((0..MAX_PAGES).map(|_| (200, more)).collect());
        let pulled = pull(&fake).unwrap();
        assert_eq!(fake.urls().len(), MAX_PAGES);
        assert_eq!(pulled.lists, ListAnswer::Delta);
    }

    #[test]
    fn a_refusal_keeps_its_status_and_signed_out_is_an_error() {
        let fake = Fake::new(vec![(401, "{}")]);
        let error = pull(&fake).unwrap_err();
        assert_eq!(heronite_watch_core::http::http_status(&error), Some(401));
        assert!(!format!("{error:#}").contains("mal-secret"));

        let out = Store(None);
        let error = MalPull.snapshot(&Ctx { http: &fake, credentials: &out }).unwrap_err();
        assert!(error.to_string().contains("sign in"), "{error}");
        let now = json!({"list": "animelist"});
        assert!(!MalPull.unchanged(&now, &now));
    }
}
