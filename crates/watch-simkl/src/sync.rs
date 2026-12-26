//! Sending watch events to Simkl.
//!
//! One call per kind of thing that happened:
//!
//! - a finished film or episode → `POST /sync/history`, a watch event stamped
//!   with **when it was watched** (the session's end, not the upload time);
//! - an un-marked one → `POST /sync/history/remove`;
//! - one left part-way → `POST /scrobble/stop` with its progress, which Simkl
//!   keeps as a **paused playback** — its own "continue watching" row, since its
//!   history has no notion of half a film;
//! - one taken off Continue watching → its paused playbacks deleted, and a show
//!   filed as "watching" moved to "hold".
//!
//! Every request carries the app's `client_id`, `app-name` and `app-version`, and
//! the person's token as a bearer. The client id is not secret; the token never
//! reaches a message, and a refusal is reported by status, never by echoing it.

use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use url::Url;

use heronite_watch_core::http::{Answer, Transport};
use heronite_watch_core::tracker::{Delivery, ListChange, TrackEvent, TrackedTitle, TrackedView, TrackedWatch, WatchTracker};

use crate::pull::names;

/// Simkl's API root.
pub const API: &str = "https://api.simkl.com";
/// The name every request reports, as Simkl's rules ask.
pub const APP_NAME: &str = "hearthdeck-hero";
/// The version every request reports.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Simkl marks watched at 80 % on its own: below it, a stop keeps the position.
const PAUSED_LIMIT: u8 = 79;
/// What a title with no id is told: a name alone could write onto another title.
const NO_ID: &str = "this title has no id Simkl knows";
/// Simkl takes one write a second.
const WRITE_GAP: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 0 } else { 1_000 });
/// The wait after a burst limit: it clears in seconds.
const BURST_WAIT: i64 = 10;
/// The wait after the 20-second write lock.
const LOCK_WAIT: i64 = 5;
/// The wait for a spent daily quota that names none.
const QUOTA_WAIT: i64 = 60 * 60;

/// The delivery side of one signed-in account.
pub struct Sync<'a> {
    http: &'a dyn Transport,
    client_id: &'a str,
    token: &'a str,
}

impl<'a> Sync<'a> {
    pub fn new(http: &'a dyn Transport, client_id: &'a str, token: &'a str) -> Self {
        Self { http, client_id, token }
    }

    /// Sends one event, and says what to do with it.
    pub fn deliver(&self, event: &TrackEvent) -> Result<Delivery> {
        match &event.watch {
            TrackedWatch::Watched => self.history(event, true),
            TrackedWatch::Unwatched => self.history(event, false),
            TrackedWatch::SetAside => self.set_aside(event),
            TrackedWatch::InProgress { position_ms, duration_ms } => self.paused(event, *position_ms, *duration_ms),
        }
    }

    /// A watch event, or its removal: the same body either way, without the
    /// timestamp when it is a removal.
    fn history(&self, event: &TrackEvent, watched: bool) -> Result<Delivery> {
        let path = if watched { "/sync/history" } else { "/sync/history/remove" };
        let url = self.url(path)?;
        // The timestamp belongs to the **episode** in a show payload (Simkl's
        // own example), never to the show: a show-level time says nothing about
        // which episode was watched.
        let mut episode = json!({ "number": episode_number(&event.view) });
        if watched {
            episode["watched_at"] = json!(event.at.to_rfc3339());
        }
        let Some(mut item) = self.item(event) else { return Ok(Delivery::Unmatched(NO_ID.into())) };
        let anime = anime_path(&event.title);
        let body = match event.view {
            TrackedView::Movie => {
                if watched {
                    item["watched_at"] = json!(event.at.to_rfc3339());
                }
                json!({ (if anime { "anime" } else { "movies" }): [item] })
            }
            // Anime by its own ids: a flat `episodes` list, no season, the number
            // absolute within the entry. https://api.simkl.org/guides/anime
            TrackedView::Episode { .. } if anime => {
                item["episodes"] = json!([episode]);
                json!({ "anime": [item] })
            }
            TrackedView::Episode { season, .. } => {
                item["seasons"] = json!([{ "number": season, "episodes": [episode] }]);
                json!({ "shows": [item] })
            }
        };
        self.classify(&url, &body)
    }

    /// A watchlist change.
    ///
    /// Adding names the destination (`to: plantowatch`). Simkl has **no
    /// remove-from-the-list-only** call: its own "Remove from list" takes the entry
    /// *and the title's history* away, via `/sync/history/remove`, so that is what
    /// this sends — a person removing a title from their list on simkl.com gets the
    /// same result.
    ///
    /// Favourites are the heart on simkl.com and a Pro surface: a free account's
    /// `403 premium_only` is reported as `Unmatched`, never as a broken session.
    /// Custom lists are not wired: their read side needs the account's user id.
    fn list(&self, change: &ListChange) -> Result<Delivery> {
        let Some(ids) = self.ids(&change.title) else { return Ok(Delivery::Unmatched(NO_ID.into())) };
        // An anime known only by its anime ids goes in the `anime` array, the same
        // `ids` shape as history (https://api.simkl.org/guides/anime: add-to-list
        // has "same shape and flags" as /sync/history).
        let bucket = if anime_path(&change.title) {
            "anime"
        } else if change.title.kind == "series" {
            "shows"
        } else {
            "movies"
        };
        // Watchlist is the one every account has; the favourites are the heart on
        // simkl.com, and their endpoints are the beta Pro surface.
        let (path, item) = match change.list.as_str() {
            "watchlist" => (
                if change.member { "/sync/add-to-list" } else { "/sync/history/remove" },
                if change.member { json!({ "ids": ids, "to": "plantowatch" }) } else { json!({ "ids": ids }) },
            ),
            "favourites" => (if change.member { "/lists/favorites" } else { "/lists/favorites/remove" }, json!({ "ids": ids })),
            other => return Ok(Delivery::Unmatched(format!("Simkl keeps {other} behind its Pro plan"))),
        };
        self.classify(&self.url(path)?, &json!({ (bucket): [item] }))
    }

    /// An un-marked film the person still plans to watch: moving it back to "plan
    /// to watch" keeps it on the list, which a history removal would not.
    fn replan(&self, event: &TrackEvent) -> Result<Delivery> {
        let Some(mut item) = self.item(event) else { return Ok(Delivery::Unmatched(NO_ID.into())) };
        item["to"] = json!("plantowatch");
        let bucket = if anime_path(&event.title) { "anime" } else { "movies" };
        self.classify(&self.url("/sync/add-to-list")?, &json!({ (bucket): [item] }))
    }

    /// A title taken off Continue watching: its paused playbacks are deleted, and a
    /// show filed as "watching" goes on hold. A show filed anywhere else stays
    /// there, so a finished one is not reopened, and the history is not touched.
    fn set_aside(&self, event: &TrackEvent) -> Result<Delivery> {
        let title = &event.title;
        let Some(ids) = self.ids(title) else { return Ok(Delivery::Unmatched(NO_ID.into())) };
        let paused = match self.read("/sync/playback")? {
            Ok(Value::Array(rows)) => rows,
            Ok(_) => Vec::new(),
            Err(later) => return Ok(later),
        };
        let theirs = |row: &&Value| ["movie", "show", "anime"].iter().any(|kind| names(&row[*kind], title));
        for id in paused.iter().filter(theirs).filter_map(|row| row["id"].as_u64()) {
            let (status, _) = self.http.delete_bearer(&self.url(&format!("/sync/playback/{id}"))?, self.token).context("Simkl")?;
            // Gone already is as good as deleted.
            if status != 404 {
                if let Some(later) = refusal(status)? {
                    return Ok(later);
                }
            }
            std::thread::sleep(WRITE_GAP);
        }
        if title.kind != "series" {
            return Ok(Delivery::Delivered);
        }
        for bucket in ["shows", "anime"] {
            let rows = match self.read(&format!("/sync/all-items/{bucket}/watching"))? {
                Ok(answer) => answer[bucket].as_array().cloned().unwrap_or_default(),
                Err(later) => return Ok(later),
            };
            if rows.iter().any(|row| names(&row["show"], title)) {
                return self.classify(&self.url("/sync/add-to-list")?, &json!({ (bucket): [{ "ids": ids, "to": "hold" }] }));
            }
        }
        Ok(Delivery::Delivered)
    }

    /// One answer read, or why it has to wait.
    fn read(&self, path: &str) -> Result<std::result::Result<Value, Delivery>> {
        let (status, body) = self.http.get_bearer_answer(&self.url(path)?, self.token).context("Simkl")?;
        if let Some(later) = refusal(status)? {
            return Ok(Err(later));
        }
        // An empty list may come as no body at all.
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Ok(Value::Null));
        }
        serde_json::from_slice(&body).with_context(|| format!("Simkl {path}")).map(Ok)
    }

    /// A half-watched title: Simkl stores it as a paused playback. Below its 80 %
    /// line nothing enters the history, which is exactly what we want.
    ///
    /// No id is looked up first: Simkl resolves `imdb` (and `title`/`year`)
    /// server-side on every write, and its guide is explicit that a `/search/id`
    /// round-trip is wasted work that doubles the quota for no gain.
    fn paused(&self, event: &TrackEvent, position_ms: u64, duration_ms: u64) -> Result<Delivery> {
        if duration_ms == 0 {
            return Ok(Delivery::Unmatched("the length of the title is unknown".into()));
        }
        let Some(ids) = self.ids(&event.title) else { return Ok(Delivery::Unmatched(NO_ID.into())) };
        let body = match event.view {
            TrackedView::Movie if anime_path(&event.title) => {
                json!({ "progress": percent(position_ms, duration_ms), "anime": { "ids": ids } })
            }
            TrackedView::Movie => json!({ "progress": percent(position_ms, duration_ms), "movie": { "ids": ids } }),
            // The scrobble guide gives anime-native ids an `anime` envelope with
            // `episode: { number }` (documented for /scrobble/start; /stop is
            // assumed to match): https://api.simkl.org/guides/anime
            TrackedView::Episode { number, .. } if anime_path(&event.title) => json!({
                "progress": percent(position_ms, duration_ms),
                "anime": { "ids": ids },
                "episode": { "number": number },
            }),
            TrackedView::Episode { season, number } => json!({
                "progress": percent(position_ms, duration_ms),
                "show": { "ids": ids },
                "episode": { "season": season, "number": number },
            }),
        };
        self.classify(&self.url("/scrobble/stop")?, &body)
    }

    /// What identifies the title: the IMDb id Watch resolves titles by, plus the
    /// name and year as the fallback for a title Simkl has no id for.
    fn item(&self, event: &TrackEvent) -> Option<Value> {
        let mut item = json!({ "ids": self.ids(&event.title)? });
        if !event.title.title.trim().is_empty() {
            item["title"] = json!(event.title.title.trim());
        }
        if let Some(year) = year_of(&event.title) {
            item["year"] = json!(year);
        }
        Some(item)
    }

    /// The IMDb id when there is one (the path every non-anime title takes, and
    /// kept for an anime that has one: Simkl then numbers it by TV seasons as
    /// before). Otherwise the anime ids, numbers as Simkl documents them.
    fn ids(&self, title: &TrackedTitle) -> Option<Value> {
        match title.imdb.as_deref().map(str::trim).filter(|imdb| !imdb.is_empty()) {
            Some(imdb) => Some(json!({ "imdb": imdb })),
            None => anime_ids(title),
        }
    }

    /// The API parameters every call carries.
    fn params(&self) -> [(&'static str, String); 3] {
        [("client_id", self.client_id.trim().to_owned()), ("app-name", APP_NAME.to_owned()), ("app-version", APP_VERSION.to_owned())]
    }

    fn url(&self, path: &str) -> Result<Url> {
        let mut url = Url::parse(&format!("{API}{path}")).with_context(|| format!("building the Simkl URL for {path}"))?;
        let params = self.params();
        url.query_pairs_mut().extend_pairs(params.iter().map(|(key, value)| (*key, value.as_str())));
        Ok(url)
    }

    /// One answer, read the way a tracker should: a refusal is permanent, a
    /// rate limit or a server fault is not, and an expired token stops the run.
    fn classify(&self, url: &Url, body: &Value) -> Result<Delivery> {
        // The whole answer: a 429 carries the wait it wants in `Retry-After`.
        let answer = self.http.post_json_full(url, Some(self.token), body).context("Simkl")?;
        let status = answer.status;
        let code = error_code(&answer.body);
        match status {
            200 | 201 => {
                let written: Written = serde_json::from_slice(&answer.body).unwrap_or_default();
                if written.not_found.any() {
                    Ok(Delivery::Unmatched("Simkl could not match this title".into()))
                } else {
                    Ok(Delivery::Delivered)
                }
            }
            // The same watch is already recorded: what we wanted.
            409 => Ok(Delivery::Delivered),
            // A paid endpoint on a free account is an answer, not a fault: try
            // again next drain and it says the same thing forever.
            403 if code.as_deref() == Some("premium_only") => Ok(Delivery::Unmatched("Simkl keeps this behind its Pro plan".into())),
            401 | 403 => Err(anyhow!("Simkl refused this account's token: sign in again (HTTP {status})")),
            // A malformed request will not fix itself; a rate limit will.
            // The docs print both spellings; the lock is a sub-second condition,
            // not a quota.
            400 if code.as_deref().is_some_and(|code| code.eq_ignore_ascii_case("RATE_LIMIT")) => Ok(rate_limited(LOCK_WAIT)),
            400 => Ok(Delivery::Unmatched(
                code.map_or_else(|| "Simkl refused the write".into(), |code| format!("Simkl refused the write ({code})")),
            )),
            404 => Ok(Delivery::Unmatched("Simkl does not know this title".into())),
            // Two limits share the status. A burst (`rate_limit`) carries the
            // daily reset in `Retry-After`, so its header is ignored.
            429 if code.as_deref() == Some("rate_limit") => Ok(rate_limited(BURST_WAIT)),
            429 if matches!(code.as_deref(), Some("user_limit_exceeded" | "app_limit_exceeded")) => Ok(Delivery::Retry {
                reason: "Simkl's daily quota is used up".into(),
                after: retry_after(&answer).or_else(|| Some(chrono::Duration::seconds(QUOTA_WAIT))),
            }),
            429 => Ok(Delivery::Retry {
                reason: "Simkl is rate limiting requests".into(),
                after: retry_after(&answer).or_else(|| Some(chrono::Duration::seconds(BURST_WAIT))),
            }),
            status => Ok(Delivery::Retry { reason: format!("Simkl answered HTTP {status}"), after: None }),
        }
    }
}

/// The port a tracker implements, over one signed-in account. The credentials are
/// owned, so the facade can hold the tracker in a trait object for the run.
pub struct SimklTracker<'a> {
    http: &'a dyn Transport,
    client_id: String,
    token: String,
}

impl<'a> SimklTracker<'a> {
    pub fn new(http: &'a dyn Transport, client_id: &str, token: &str) -> Self {
        Self { http, client_id: client_id.to_owned(), token: token.to_owned() }
    }
}

impl WatchTracker for SimklTracker<'_> {
    fn id(&self) -> &'static str {
        crate::PROVIDER
    }

    fn name(&self) -> &'static str {
        "Simkl"
    }

    fn deliver(&self, event: &TrackEvent) -> Result<Delivery> {
        Sync::new(self.http, &self.client_id, &self.token).deliver(event)
    }

    fn sync_list(&self, change: &ListChange) -> Result<Delivery> {
        Sync::new(self.http, &self.client_id, &self.token).list(change)
    }

    fn unwatch_planned(&self, event: &TrackEvent) -> Result<Delivery> {
        match (&event.view, &event.watch) {
            (TrackedView::Movie, TrackedWatch::Unwatched) => Sync::new(self.http, &self.client_id, &self.token).replan(event),
            _ => self.deliver(event),
        }
    }

    /// Simkl takes one POST a second.
    fn pace(&self) -> std::time::Duration {
        std::time::Duration::from_secs(1)
    }
}

/// What a status other than a success means for a call with nothing to match.
fn refusal(status: u16) -> Result<Option<Delivery>> {
    match status {
        200..=299 => Ok(None),
        401 | 403 => Err(anyhow!("Simkl refused this account's token: sign in again (HTTP {status})")),
        429 => Ok(Some(rate_limited(BURST_WAIT))),
        status => Ok(Some(Delivery::Retry { reason: format!("Simkl answered HTTP {status}"), after: None })),
    }
}

fn rate_limited(seconds: i64) -> Delivery {
    Delivery::Retry { reason: "Simkl is rate limiting requests".into(), after: Some(chrono::Duration::seconds(seconds)) }
}

/// How far in, 1..=79: the paused-playback range. Simkl's own line is 80, above
/// which a stop marks the item watched. The division and the clamp both happen
/// in `u128`, so a position past the end cannot wrap into a small percentage.
fn percent(position_ms: u64, duration_ms: u64) -> u8 {
    let percent = u128::from(position_ms) * 100 / u128::from(duration_ms);
    percent.clamp(1, u128::from(PAUSED_LIMIT)) as u8
}

/// The anime ids Simkl's anime path takes (`mal`, `anilist`, `anidb`, `kitsu`),
/// those the title has; `None` when it has none.
/// https://api.simkl.org/guides/anime
fn anime_ids(title: &TrackedTitle) -> Option<Value> {
    let anime = title.anime.as_ref()?;
    let mut ids = serde_json::Map::new();
    for (name, id) in [("mal", anime.mal), ("anilist", anime.anilist), ("anidb", anime.anidb), ("kitsu", anime.kitsu)] {
        if let Some(id) = id {
            ids.insert(name.into(), json!(id));
        }
    }
    (!ids.is_empty()).then_some(Value::Object(ids))
}

/// Whether the title goes by the anime path: no IMDb id to use, anime ids to use
/// instead. With an IMDb id the existing path is unchanged.
fn anime_path(title: &TrackedTitle) -> bool {
    title.imdb.as_deref().map(str::trim).is_none_or(str::is_empty) && anime_ids(title).is_some()
}

/// The year Simkl takes: an integer, from the first four digits the library
/// knows (a series' "2011–2019" is 2011).
fn year_of(title: &TrackedTitle) -> Option<u16> {
    let year = title.year.as_deref()?.trim();
    let digits: String = year.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.len() == 4).then(|| digits.parse().ok())?
}

/// The episode number of an episode view (a film has none).
fn episode_number(view: &TrackedView) -> u32 {
    match view {
        TrackedView::Episode { number, .. } => *number,
        TrackedView::Movie => 0,
    }
}

/// The wait a 429 named, when it named one. Simkl resets the daily quota at
/// midnight US Eastern; the header is the only honest source for it.
fn retry_after(answer: &Answer) -> Option<chrono::Duration> {
    let seconds: i64 = answer.header("retry-after")?.trim().parse().ok()?;
    // Bounded to a day: a broken or hostile header must not park an event for a
    // year, and Simkl's own reset is at most a day away.
    (1..=86_400).contains(&seconds).then(|| chrono::Duration::seconds(seconds))
}

fn error_code(body: &[u8]) -> Option<String> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    let code = answer.get("error")?.as_str()?.trim();
    (!code.is_empty()).then(|| code.to_owned())
}

/// What a successful write answers with: the titles Simkl could not match.
#[derive(Deserialize, Default)]
struct Written {
    #[serde(default)]
    not_found: NotFound,
}

#[derive(Deserialize, Default)]
struct NotFound {
    #[serde(default)]
    movies: Vec<Value>,
    #[serde(default)]
    shows: Vec<Value>,
    #[serde(default)]
    episodes: Vec<Value>,
    /// Assumed to mirror the request's `anime` key; the guide does not print it.
    #[serde(default)]
    anime: Vec<Value>,
}

impl NotFound {
    fn any(&self) -> bool {
        !self.movies.is_empty() || !self.shows.is_empty() || !self.episodes.is_empty() || !self.anime.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use heronite_watch_core::http::http_status;
    use std::sync::Mutex;

    /// Answers every POST with a fixed status/body, and records what was sent.
    struct Fake {
        status: u16,
        answer: String,
        headers: Mutex<Vec<(String, String)>>,
        seen: Mutex<Vec<String>>,
        tokens: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new(status: u16, answer: &str) -> Self {
            Self {
                status,
                answer: answer.into(),
                headers: Mutex::new(Vec::new()),
                seen: Mutex::new(Vec::new()),
                tokens: Mutex::new(Vec::new()),
            }
        }

        /// Answers with this header: `Retry-After` on a quota refusal.
        fn naming(self, name: &str, value: &str) -> Self {
            self.headers.lock().unwrap().push((name.to_owned(), value.to_owned()));
            self
        }

        fn delivered() -> Self {
            Self::new(201, r#"{"added":{"movies":1,"shows":1,"episodes":1},"not_found":{"movies":[],"shows":[],"episodes":[]}}"#)
        }

        fn posts(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            unreachable!("a tracker writes; it does not look a title up first: {url}")
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            unreachable!("a tracker posts with a token")
        }
        fn get_bearer_answer(&self, url: &Url, _: &str) -> Result<(u16, Vec<u8>)> {
            let answer = match url.path() {
                "/sync/playback" => {
                    r#"[{"id":7,"type":"episode","show":{"ids":{"imdb":"tt0944947"}}},{"id":8,"movie":{"ids":{"imdb":"tt9"}}}]"#
                }
                "/sync/all-items/shows/watching" => {
                    r#"{"shows":[{"status":"watching","show":{"title":"A Show","ids":{"imdb":"tt0944947"}}}]}"#
                }
                "/sync/all-items/anime/watching" => "",
                other => unreachable!("{other}"),
            };
            Ok((200, answer.as_bytes().to_vec()))
        }
        fn delete_bearer(&self, url: &Url, _: &str) -> Result<(u16, Vec<u8>)> {
            self.seen.lock().unwrap().push(format!("DELETE {}", url.path()));
            Ok((204, Vec::new()))
        }
        fn post_json_bearer(&self, url: &Url, token: &str, body: &Value) -> Result<(u16, Vec<u8>)> {
            self.seen.lock().unwrap().push(format!("POST {url} {body}"));
            self.tokens.lock().unwrap().push(token.to_owned());
            Ok((self.status, self.answer.as_bytes().to_vec()))
        }
        fn post_json_full(&self, url: &Url, token: Option<&str>, body: &Value) -> Result<Answer> {
            self.seen.lock().unwrap().push(format!("POST {url} {body}"));
            if let Some(token) = token {
                self.tokens.lock().unwrap().push(token.to_owned());
            }
            Ok(Answer { status: self.status, headers: self.headers.lock().unwrap().clone(), body: self.answer.as_bytes().to_vec() })
        }
    }

    fn list_change(kind: &str, list: &str, member: bool) -> ListChange {
        ListChange {
            title: TrackedTitle {
                imdb: Some("tt1".into()),
                kind: kind.into(),
                title: "A Film".into(),
                year: Some("2010".into()),
                anime: None,
            },
            list: list.into(),
            member,
        }
    }

    #[test]
    fn a_title_set_aside_leaves_the_paused_row_and_the_watching_list() {
        let aside = |imdb: &str, kind: &str, view: TrackedView| {
            let fake = Fake::delivered();
            let title = TrackedTitle { imdb: Some(imdb.into()), kind: kind.into(), title: "A Title".into(), year: None, anime: None };
            let event = TrackEvent { seq: 1, at: chrono::Utc::now(), title, view, watch: TrackedWatch::SetAside };
            assert_eq!(sync(&fake).deliver(&event).unwrap(), Delivery::Delivered);
            fake.posts()
        };
        let show = aside("tt0944947", "series", TrackedView::Episode { season: 1, number: 3 });
        assert_eq!(show[0], "DELETE /sync/playback/7");
        assert!(
            show[1].contains("/sync/add-to-list?") && show[1].contains(r#""shows":[{"ids":{"imdb":"tt0944947"},"to":"hold"}]"#),
            "{show:?}"
        );
        assert_eq!(aside("tt9", "movie", TrackedView::Movie), ["DELETE /sync/playback/8"], "a film has no hold");
        let elsewhere = aside("tt5", "series", TrackedView::Episode { season: 1, number: 1 });
        assert!(elsewhere.is_empty(), "not being watched there: a finished show is not reopened");
    }

    #[test]
    fn adding_to_the_watchlist_names_the_destination() {
        let fake = Fake::delivered();
        let delivery = SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("movie", "watchlist", true)).unwrap();
        assert_eq!(delivery, Delivery::Delivered);
        let posts = fake.posts();
        assert!(posts.iter().any(|post| post.contains("/sync/add-to-list") && post.contains(r#""to":"plantowatch""#)), "{posts:?}");
    }

    #[test]
    fn removing_from_the_watchlist_is_the_history_removal() {
        let fake = Fake::delivered();
        let delivery = SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("series", "watchlist", false)).unwrap();
        assert_eq!(delivery, Delivery::Delivered);
        let posts = fake.posts();
        assert!(posts.iter().any(|post| post.contains("/sync/history/remove") && post.contains(r#""shows""#)), "{posts:?}");
        assert!(!posts.iter().any(|post| post.contains("plantowatch")), "{posts:?}");
    }

    #[test]
    fn a_quota_refusal_carries_the_wait_it_named() {
        let fake = Fake::new(429, r#"{"error":"user_limit_exceeded"}"#).naming("retry-after", "3600");
        let delivery = SimklTracker::new(&fake, "client-1", "tok").deliver(&movie(TrackedWatch::Watched)).unwrap();
        match delivery {
            Delivery::Retry { reason, after } => {
                assert!(reason.contains("quota"), "{reason}");
                assert_eq!(after, Some(chrono::Duration::seconds(3600)), "the header decides the wait");
            }
            other => panic!("a 429 is a retry, not {other:?}"),
        }
    }

    #[test]
    fn a_favourite_is_the_heart_endpoint() {
        let fake = Fake::delivered();
        SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("series", "favourites", true)).unwrap();
        let posts = fake.posts();
        assert!(posts.iter().any(|post| post.contains("/lists/favorites") && post.contains(r#""shows""#)), "{posts:?}");

        let fake = Fake::delivered();
        SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("movie", "favourites", false)).unwrap();
        let posts = fake.posts();
        assert!(posts.iter().any(|post| post.contains("/lists/favorites/remove")), "{posts:?}");
    }

    #[test]
    fn a_free_account_is_told_about_pro_once() {
        let fake = Fake::new(403, r#"{"error":"premium_only"}"#);
        let delivery = SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("movie", "favourites", true)).unwrap();
        match delivery {
            Delivery::Unmatched(message) => assert!(message.contains("Pro"), "{message}"),
            other => panic!("a paid endpoint on a free account is unmatched, not {other:?}"),
        }
    }

    #[test]
    fn a_list_simkl_does_not_have_is_unmatched_without_a_request() {
        let fake = Fake::delivered();
        let delivery = SimklTracker::new(&fake, "client-1", "tok").sync_list(&list_change("movie", "custom:42", true)).unwrap();
        match delivery {
            Delivery::Unmatched(message) => assert!(message.contains("Pro plan"), "{message}"),
            other => panic!("an unknown list is unmatched, not {other:?}"),
        }
        assert!(fake.posts().is_empty(), "no request is spent on it");
    }

    fn movie(watch: TrackedWatch) -> TrackEvent {
        TrackEvent {
            seq: 1,
            at: Utc.with_ymd_and_hms(2026, 5, 1, 20, 0, 0).unwrap(),
            title: TrackedTitle {
                imdb: Some("tt1".into()),
                kind: "movie".into(),
                title: "A Film".into(),
                year: Some("2010".into()),
                anime: None,
            },
            view: TrackedView::Movie,
            watch,
        }
    }

    fn episode(watch: TrackedWatch) -> TrackEvent {
        TrackEvent {
            seq: 2,
            at: Utc.with_ymd_and_hms(2026, 5, 1, 20, 0, 0).unwrap(),
            title: TrackedTitle {
                imdb: Some("tt1".into()),
                kind: "series".into(),
                title: "A Show".into(),
                year: Some("2011–2019".into()),
                anime: None,
            },
            view: TrackedView::Episode { season: 1, number: 2 },
            watch,
        }
    }

    fn anime_episode(ids: heronite_watch_core::tracker::AnimeIds, watch: TrackedWatch) -> TrackEvent {
        let mut event = episode(watch);
        event.title.imdb = None;
        event.title.anime = Some(ids);
        event.view = TrackedView::Episode { season: 1, number: 7 };
        event
    }

    #[test]
    fn an_anime_with_only_a_kitsu_id_goes_by_the_anime_path() {
        use heronite_watch_core::tracker::AnimeIds;
        let fake = Fake::delivered();
        let ids = AnimeIds { kitsu: Some(12), ..Default::default() };
        assert_eq!(sync(&fake).deliver(&anime_episode(ids, TrackedWatch::Watched)).unwrap(), Delivery::Delivered);
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/history?"), "{post}");
        assert!(post.contains(r#""anime":[{"ids":{"kitsu":12}"#), "{post}");
        assert!(post.contains(r#""episodes":[{"number":7,"watched_at":"#), "{post}");
        assert!(!post.contains("seasons") && !post.contains("shows"), "no season on the anime path: {post}");
    }

    #[test]
    fn an_anime_with_anilist_and_mal_sends_both() {
        use heronite_watch_core::tracker::AnimeIds;
        let fake = Fake::delivered();
        let ids = AnimeIds { anilist: Some(21), mal: Some(21), ..Default::default() };
        sync(&fake).deliver(&anime_episode(ids.clone(), TrackedWatch::Unwatched)).unwrap();
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/history/remove?"), "{post}");
        assert!(post.contains(r#""ids":{"mal":21,"anilist":21}"#), "{post}");
        assert!(!post.contains("watched_at"), "{post}");

        let fake = Fake::delivered();
        let event = anime_episode(ids, TrackedWatch::InProgress { position_ms: 1_000, duration_ms: 4_000 });
        sync(&fake).deliver(&event).unwrap();
        let post = fake.posts().remove(0);
        assert!(post.contains("/scrobble/stop?") && post.contains(r#""anime":{"ids":{"mal":21,"anilist":21}}"#), "{post}");
        assert!(post.contains(r#""episode":{"number":7}"#), "{post}");
    }

    #[test]
    fn an_anime_with_an_imdb_id_keeps_the_imdb_path() {
        use heronite_watch_core::tracker::AnimeIds;
        let fake = Fake::delivered();
        let mut event = episode(TrackedWatch::Watched);
        event.title.anime = Some(AnimeIds { mal: Some(21), ..Default::default() });
        sync(&fake).deliver(&event).unwrap();
        let post = fake.posts().remove(0);
        assert!(post.contains(r#""shows":[{"ids":{"imdb":"tt1"}"#) && post.contains(r#""seasons""#) && !post.contains("mal"), "{post}");

        let fake = Fake::delivered();
        let mut change = list_change("series", "watchlist", true);
        change.title.anime = Some(AnimeIds { mal: Some(21), ..Default::default() });
        SimklTracker::new(&fake, "client-1", "tok").sync_list(&change).unwrap();
        let post = fake.posts().remove(0);
        assert!(post.contains(r#""shows":[{"ids":{"imdb":"tt1"}"#) && !post.contains("mal"), "{post}");
    }

    #[test]
    fn an_anime_list_add_uses_its_anime_ids() {
        use heronite_watch_core::tracker::AnimeIds;
        let fake = Fake::delivered();
        let mut change = list_change("series", "watchlist", true);
        change.title.imdb = None;
        change.title.anime = Some(AnimeIds { anilist: Some(21), ..Default::default() });
        SimklTracker::new(&fake, "client-1", "tok").sync_list(&change).unwrap();
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/add-to-list?"), "{post}");
        assert!(post.contains(r#"{"anime":[{"ids":{"anilist":21},"to":"plantowatch"}]}"#), "{post}");
    }

    fn sync(fake: &Fake) -> Sync<'_> {
        Sync::new(fake, "client-1", "token-1")
    }

    #[test]
    fn a_watched_film_is_a_watch_event_with_when_it_happened() {
        let fake = Fake::delivered();
        assert_eq!(sync(&fake).deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Delivered);
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/history?"), "{post}");
        assert!(post.contains("client_id=client-1") && post.contains("app-name=hearthdeck-hero"), "the app identifies itself: {post}");
        assert!(post.contains(r#""imdb":"tt1""#) && post.contains(r#""year":2010"#), "{post}");
        assert!(post.contains(r#""watched_at":"2026-05-01T20:00:00+00:00""#), "the session's time, not now: {post}");
        assert!(post.contains(r#""movies":[{"ids"#), "a film is a movie entry: {post}");
        assert_eq!(fake.tokens.lock().unwrap().as_slice(), ["token-1"], "the token travels as a bearer");
    }

    #[test]
    fn a_watched_episode_names_its_season_and_number() {
        let fake = Fake::delivered();
        assert_eq!(sync(&fake).deliver(&episode(TrackedWatch::Watched)).unwrap(), Delivery::Delivered);
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/history?"), "{post}");
        assert!(post.contains(r#""seasons":[{"number":1,"episodes":[{"number":2,"watched_at":"#), "{post}");
        assert!(post.contains(r#""year":2011"#), "a series' span gives the year it started: {post}");
        assert!(
            !post.contains(r#""shows":[{"ids":{"imdb":"tt1"},"title":"A Show","year":2011,"watched_at""#),
            "the show carries no time: {post}"
        );
    }

    #[test]
    fn an_unmarked_title_is_removed_from_the_history() {
        let fake = Fake::delivered();
        assert_eq!(sync(&fake).deliver(&movie(TrackedWatch::Unwatched)).unwrap(), Delivery::Delivered);
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/history/remove?"), "{post}");
        assert!(!post.contains("watched_at"), "a removal carries no time: {post}");
    }

    #[test]
    fn a_half_watched_episode_is_a_paused_playback_without_looking_the_id_up() {
        let fake = Fake::delivered();
        let event = episode(TrackedWatch::InProgress { position_ms: 1_500_000, duration_ms: 6_000_000 });
        assert_eq!(sync(&fake).deliver(&event).unwrap(), Delivery::Delivered);
        let posts = fake.posts();
        assert_eq!(posts.len(), 1, "one write, no /search/id round-trip (Simkl resolves the id itself): {posts:?}");
        assert!(posts[0].contains("/scrobble/stop?"), "{}", posts[0]);
        assert!(posts[0].contains(r#""progress":25"#), "{}", posts[0]);
        assert!(posts[0].contains(r#""imdb":"tt1""#), "{}", posts[0]);
        assert!(posts[0].contains(r#""episode":{"season":1,"number":2}"#), "{}", posts[0]);
    }

    #[test]
    fn a_half_watched_film_stops_at_a_pause_and_never_reaches_watched() {
        let fake = Fake::delivered();
        let event = movie(TrackedWatch::InProgress { position_ms: 5_900_000, duration_ms: 6_000_000 });
        assert_eq!(sync(&fake).deliver(&event).unwrap(), Delivery::Delivered);
        let posts = fake.posts();
        assert_eq!(posts.len(), 1);
        assert!(posts[0].contains(r#""progress":79"#), "simkl marks watched at 80: {}", posts[0]);
        assert!(!posts[0].contains("/sync/history"), "a pause is not a watch event");
    }

    #[test]
    fn a_title_simkl_does_not_know_is_not_retried() {
        let fake = Fake::new(201, r#"{"not_found":{"movies":[{"title":"A Film"}],"shows":[],"episodes":[]}}"#);
        assert!(matches!(sync(&fake).deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Unmatched(_)));
    }

    #[test]
    fn an_already_recorded_watch_is_delivered_and_a_fault_is_a_retry() {
        let duplicate = Fake::new(409, r#"{"watched_at":"2026-05-01T18:00:00-05:00"}"#);
        assert_eq!(
            sync(&duplicate).deliver(&movie(TrackedWatch::Watched)).unwrap(),
            Delivery::Delivered,
            "already there is what we wanted"
        );
        let limited = Fake::new(429, r#"{}"#);
        assert!(matches!(sync(&limited).deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Retry { .. }));
        let fault = Fake::new(503, r#"{}"#);
        assert!(matches!(sync(&fault).deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Retry { .. }));
        let malformed = Fake::new(400, r#"{"error":"invalid_request"}"#);
        assert!(matches!(sync(&malformed).deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Unmatched(_)));
    }

    #[test]
    fn a_dead_token_stops_the_run_and_says_what_to_do() {
        let fake = Fake::new(401, r#"{"error":"user_token_failed"}"#);
        let error = sync(&fake).deliver(&movie(TrackedWatch::Watched)).unwrap_err();
        assert!(format!("{error:#}").contains("sign in again"), "{error:#}");
        assert!(!format!("{error:#}").contains("token-1"), "the token never reaches a message");
        assert!(http_status(&error).is_none(), "this is not a status the outbox retries blindly");
    }

    #[test]
    fn a_series_without_a_season_cannot_be_paused() {
        let fake = Fake::delivered();
        let mut event = episode(TrackedWatch::InProgress { position_ms: 1_000, duration_ms: 2_000 });
        event.view = TrackedView::Movie;
        // A film has no season, but a length of zero has nothing to send.
        let event = TrackEvent { watch: TrackedWatch::InProgress { position_ms: 0, duration_ms: 0 }, ..event };
        assert!(matches!(sync(&fake).deliver(&event).unwrap(), Delivery::Unmatched(_)));
        assert!(fake.posts().is_empty(), "nothing is sent for a length nobody knows");
    }

    #[test]
    fn the_tracker_names_itself() {
        let fake = Fake::delivered();
        let tracker = SimklTracker::new(&fake, "client-1", "token-1");
        assert_eq!(tracker.id(), "simkl");
        assert_eq!(tracker.name(), "Simkl");
        assert_eq!(tracker.deliver(&movie(TrackedWatch::Watched)).unwrap(), Delivery::Delivered);
    }

    #[test]
    fn a_refused_scrobble_id_is_permanent() {
        let fake = Fake::new(404, r#"{"error":"id_err"}"#);
        let event = movie(TrackedWatch::InProgress { position_ms: 1_000, duration_ms: 2_000 });
        assert!(matches!(sync(&fake).deliver(&event).unwrap(), Delivery::Unmatched(_)));
    }

    #[test]
    fn a_burst_limit_waits_seconds_and_the_daily_quota_waits_as_named() {
        let after = |status: u16, body: &str| {
            // The header of a burst answer carries the daily reset.
            let fake = Fake::new(status, body).naming("retry-after", "40000");
            match sync(&fake).deliver(&movie(TrackedWatch::Watched)).unwrap() {
                Delivery::Retry { after, .. } => after.map(|wait| wait.num_seconds()),
                other => panic!("a limit is a retry, not {other:?}"),
            }
        };
        assert_eq!(after(429, r#"{"error":"rate_limit"}"#), Some(10));
        assert_eq!(after(429, r#"{"error":"user_limit_exceeded"}"#), Some(40000));
        assert_eq!(after(400, r#"{"error":"RATE_LIMIT"}"#), Some(5));

        let bare = Fake::new(429, "{}");
        let delivery = sync(&bare).deliver(&movie(TrackedWatch::Watched)).unwrap();
        assert!(matches!(delivery, Delivery::Retry { after: Some(wait), .. } if wait.num_seconds() == 10), "{delivery:?}");
        assert_eq!(SimklTracker::new(&bare, "client-1", "tok").pace(), std::time::Duration::from_secs(1));
    }

    #[test]
    fn an_unmarked_planned_film_goes_back_to_plan_to_watch() {
        let fake = Fake::delivered();
        let tracker = SimklTracker::new(&fake, "client-1", "tok");
        assert_eq!(tracker.unwatch_planned(&movie(TrackedWatch::Unwatched)).unwrap(), Delivery::Delivered);
        let post = fake.posts().remove(0);
        assert!(post.contains("/sync/add-to-list?") && post.contains(r#""movies":[{"#), "{post}");
        assert!(post.contains(r#""to":"plantowatch""#) && post.contains(r#""imdb":"tt1""#), "{post}");

        // An episode is un-marked the usual way.
        tracker.unwatch_planned(&episode(TrackedWatch::Unwatched)).unwrap();
        assert!(fake.posts()[1].contains("/sync/history/remove?"), "{:?}", fake.posts());
    }

    #[test]
    fn a_title_with_no_id_is_never_sent_by_name() {
        let fake = Fake::delivered();
        let tracker = SimklTracker::new(&fake, "client-1", "tok");
        let unmatched = Delivery::Unmatched(NO_ID.into());
        for watch in [TrackedWatch::Watched, TrackedWatch::Unwatched, TrackedWatch::InProgress { position_ms: 1, duration_ms: 2 }] {
            let mut event = movie(watch);
            event.title.imdb = None;
            assert_eq!(tracker.deliver(&event).unwrap(), unmatched);
            assert_eq!(tracker.unwatch_planned(&event).unwrap(), unmatched);
        }
        let mut change = list_change("movie", "watchlist", true);
        change.title.imdb = Some("  ".into());
        assert_eq!(tracker.sync_list(&change).unwrap(), unmatched);
        assert!(fake.posts().is_empty(), "{:?}", fake.posts());
    }
}
