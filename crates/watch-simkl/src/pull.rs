//! Pulling Simkl's history and paused playback into our words.
//!
//! The change query is `/sync/activities`; the deltas are `/sync/all-items`
//! (with `date_from` on every pull after the first) and `/sync/playback`. What
//! comes back is normalised here and nowhere else: `heronite-watch-core` only
//! ever sees [`Pulled`].

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use heronite_watch_core::http::HttpStatus;
use heronite_watch_core::provider::Ctx;
use heronite_watch_core::pull::{ListAnswer, Pulled, RemoteMembership, RemotePosition, RemoteStanding, RemoteWatch, WatchSync};
use heronite_watch_core::tracker::{AnimeIds, TrackedTitle, TrackedView};
use heronite_watch_core::types::Standing;

use crate::auth;

use super::sync::{API, APP_NAME, APP_VERSION};

/// The pull side of one signed-in account.
pub struct SimklPull;

impl WatchSync for SimklPull {
    fn id(&self) -> &'static str {
        crate::PROVIDER
    }

    fn name(&self) -> &'static str {
        "Simkl"
    }

    fn snapshot(&self, ctx: &Ctx<'_>) -> Result<Value> {
        let (client_id, token) = credentials(ctx)?;
        let url = api_url(&client_id, "/sync/activities")?;
        let body = ctx.http.get_bearer(&url, &token).context("Simkl activities")?;
        serde_json::from_slice(&body).context("Simkl activities")
    }

    fn unchanged(&self, since: &Value, now: &Value) -> bool {
        match (since.get("all").and_then(Value::as_str), now.get("all").and_then(Value::as_str)) {
            (Some(since), Some(now)) => since == now,
            // A snapshot without `all` cannot say "nothing moved".
            _ => false,
        }
    }

    fn pull(&self, ctx: &Ctx<'_>, since: Option<&Value>, now: &Value) -> Result<Pulled> {
        let (client_id, token) = credentials(ctx)?;
        let mut pulled = Pulled::default();

        // A list is only knowable whole. `date_from` narrows the listing to the
        // rows whose activity moved, so a title the person keeps with no activity
        // is simply not in the answer — absent from the answer, not from the
        // list. When a list's own stamp moved (or there is no baseline to
        // compare with) the listing is asked for whole, which is also the only
        // answer where a missing title means "removed there".
        let whole = since.is_none_or(|since| list_stamps(since) != list_stamps(now));
        let window = if whole { None } else { since.and_then(|since| since.get("all")).and_then(Value::as_str) };
        let (answers, unreachable) = self.all_items(ctx, &client_id, &token, window)?;
        pulled.skipped += unreachable;
        // A listing Simkl refused to send whole is not a whole answer: a bucket
        // that stayed too big is missing from it, and a title it alone held
        // would look removed. Only silence that covers every bucket may claim it.
        if whole && unreachable == 0 {
            pulled.lists = ListAnswer::Whole;
        }
        let mut unreadable = 0;
        for answer in answers {
            for movie in rows::<MovieRow>(answer.movies, "film", &mut unreadable) {
                if held_elsewhere(&movie.status) {
                    pulled.elsewhere.extend(movie.movie.clone().into_title_and_view().map(|(title, _)| title));
                }
                match movie.status.as_str() {
                    // A plan-to-watch row is list membership, not a watch.
                    "plantowatch" => match movie.membership() {
                        Some(membership) => pulled.memberships.push(membership),
                        None => pulled.skipped += 1,
                    },
                    _ => match movie.watched() {
                        Some(watch) => pulled.watches.push(watch),
                        None => pulled.skipped += 1,
                    },
                }
            }
            let shows = answer.shows.into_iter().chain(answer.anime).collect();
            for show in rows::<ShowRow>(shows, "show", &mut unreadable) {
                pulled.standings.extend(show.standing());
                let (membership, elsewhere, episodes, missing) = show.into_parts();
                pulled.elsewhere.extend(elsewhere);
                pulled.memberships.extend(membership);
                pulled.watches.extend(episodes);
                pulled.skipped += missing;
            }
        }

        // A row nobody could read may be on a list: its absence proves nothing.
        if unreadable > 0 {
            pulled.lists = ListAnswer::Delta;
        }

        let url = api_url(&client_id, "/sync/playback")?;
        let body = ctx.http.get_bearer(&url, &token).context("Simkl playback")?;
        let sessions: Vec<Value> = serde_json::from_slice(&body).context("Simkl playback")?;
        for session in rows::<Playback>(sessions, "playback", &mut unreadable) {
            match session.position() {
                Some(position) => pulled.positions.push(position),
                None => pulled.skipped += 1,
            }
        }
        pulled.skipped += unreadable;
        Ok(pulled)
    }

    /// A call was refused (a token that died before its stamp said so): replace
    /// the stored pair, so the caller can ask once more.
    fn reauthenticate(&self, ctx: &Ctx<'_>) -> Result<bool> {
        Ok(auth::refreshed_session(ctx.http, ctx.credentials)?.is_some())
    }
}

/// What one listing answered: the rows, or Simkl saying the request is too big.
enum Size {
    Fits(AllItems),
    TooBig,
}

impl SimklPull {
    /// Every row of the library, splitting the request when Simkl says it is too
    /// big — by media type first, then by status. That is the guide's own ladder,
    /// and the reason a pull can finish on a library of any size.
    fn all_items(&self, ctx: &Ctx<'_>, client_id: &str, token: &str, since: Option<&str>) -> Result<(Vec<AllItems>, usize)> {
        match self.items_at(ctx, client_id, token, "/sync/all-items", since)? {
            Size::Fits(answer) => return Ok((vec![answer], 0)),
            Size::TooBig => {}
        }
        let mut answers = Vec::new();
        let mut missed = 0;
        for kind in ["movies", "shows", "anime"] {
            match self.items_at(ctx, client_id, token, &format!("/sync/all-items/{kind}"), since)? {
                Size::Fits(answer) => answers.push(answer),
                Size::TooBig => {
                    for status in ["watching", "plantowatch", "hold", "completed", "dropped"] {
                        // The last rung: what is still too big is *reported*, never
                        // silently treated as empty — a partial library that says
                        // nothing is worse than a number a screen can show.
                        match self.items_at(ctx, client_id, token, &format!("/sync/all-items/{kind}/{status}"), since)? {
                            Size::Fits(answer) => answers.push(answer),
                            Size::TooBig => {
                                log::warn!(
                                    "Simkl still refuses /sync/all-items/{kind}/{status} as too big: that bucket is missing from this pull"
                                );
                                missed += 1;
                            }
                        }
                    }
                }
            }
        }
        Ok((answers, missed))
    }

    fn items_at(&self, ctx: &Ctx<'_>, client_id: &str, token: &str, path: &str, since: Option<&str>) -> Result<Size> {
        let url = items_url(client_id, path, since)?;
        let (status, body) = ctx.http.get_bearer_answer(&url, token).context("Simkl all-items")?;
        if status == 400 && error_code(&body).as_deref() == Some("max_items") {
            return Ok(Size::TooBig);
        }
        if !(200..300).contains(&status) {
            return Err(HttpStatus::new(&url, status).into());
        }
        Ok(Size::Fits(serde_json::from_slice(&body).context("Simkl all-items")?))
    }
}

/// The stamps that say a list moved: every status bucket that is a list
/// (`plantowatch`), what was taken off one, and the custom lists themselves.
///
/// Simkl answers the activities query with one object per media type, each with
/// a stamp per status; a build that only compares `all` cannot tell "a film was
/// watched" from "a title left the watchlist", and would fetch a delta for both.
fn list_stamps(snapshot: &Value) -> Vec<(String, String)> {
    fn walk(value: &Value, at: &str, out: &mut Vec<(String, String)>) {
        match value {
            Value::Object(fields) => {
                for (key, child) in fields {
                    let path = if at.is_empty() { key.clone() } else { format!("{at}.{key}") };
                    if LIST_STAMPS.contains(&key.as_str()) || key == "custom_lists" {
                        out.push((path.clone(), child.to_string()));
                        continue;
                    }
                    walk(child, &path, out);
                }
            }
            Value::Array(items) => {
                for (index, child) in items.iter().enumerate() {
                    walk(child, &format!("{at}[{index}]"), out);
                }
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }
    let mut out = Vec::new();
    walk(snapshot, "", &mut out);
    out.sort();
    out
}

/// The keys of Simkl's activities answer that are a list's own stamps.
const LIST_STAMPS: [&str; 3] = ["plantowatch", "removed_from_list", "favorites"];

/// One listing's URL: full rows with the episode stamps, and the window.
fn items_url(client_id: &str, path: &str, since: Option<&str>) -> Result<Url> {
    let mut url = api_url(client_id, path)?;
    url.query_pairs_mut().append_pair("extended", "full");
    url.query_pairs_mut().append_pair("episode_watched_at", "yes");
    // The show's own length is its broadcast slot; an episode has its real one.
    url.query_pairs_mut().append_pair("episode_runtime", "yes");
    // Without it a completed or dropped show lists no episodes, so a season
    // finished elsewhere would be missed, on an update as on the first pull.
    url.query_pairs_mut().append_pair("include_all_episodes", "yes");
    // The exact stamp the snapshot gave, never one of ours.
    if let Some(all) = since {
        url.query_pairs_mut().append_pair("date_from", all);
    }
    Ok(url)
}

/// The `error` code an answer carries, when it carries one.
fn error_code(body: &[u8]) -> Option<String> {
    let answer: Value = serde_json::from_slice(body).ok()?;
    let code = answer.get("error")?.as_str()?.trim();
    (!code.is_empty()).then(|| code.to_owned())
}

/// The client id and token a pull runs with.
fn credentials(ctx: &Ctx<'_>) -> Result<(String, String)> {
    // The import used to take the stored token as it was, while the tracker
    // refreshed it; after seven days the pull met a 401 nobody could explain.
    // One rule now: the same refresh both call paths ask for.
    let Some((client_id, tokens)) = auth::session_tokens(ctx.http, ctx.credentials, auth::REFRESH_BEFORE)? else {
        return Err(anyhow!("Simkl is not connected: sign in first"));
    };
    Ok((client_id, tokens.access_token))
}

/// The API URL with the parameters every call carries.
fn api_url(client_id: &str, path: &str) -> Result<Url> {
    let mut url = Url::parse(&format!("{API}{path}")).with_context(|| format!("building the Simkl URL for {path}"))?;
    url.query_pairs_mut().extend_pairs([("client_id", client_id.trim()), ("app-name", APP_NAME), ("app-version", APP_VERSION)]);
    Ok(url)
}

/// A date Simkl prints, if it prints one.
fn at(raw: Option<&str>) -> Option<DateTime<Utc>> {
    let raw = raw?.trim();
    (!raw.is_empty()).then(|| DateTime::parse_from_rfc3339(raw).ok().map(|at| at.with_timezone(&Utc)))?
}

/// The rows stay raw here: one bad row must not fail the whole pull.
#[derive(Deserialize, Default)]
struct AllItems {
    #[serde(default)]
    movies: Vec<Value>,
    #[serde(default)]
    shows: Vec<Value>,
    #[serde(default)]
    anime: Vec<Value>,
}

/// The rows this build can read; the rest are counted. The parse error is not
/// logged: it can quote the row.
fn rows<T: serde::de::DeserializeOwned>(raw: Vec<Value>, kind: &str, unreadable: &mut usize) -> Vec<T> {
    let mut read = Vec::with_capacity(raw.len());
    for row in raw {
        match serde_json::from_value(row) {
            Ok(row) => read.push(row),
            Err(_) => {
                log::warn!("Simkl: skipping a {kind} row that cannot be read");
                *unreadable += 1;
            }
        }
    }
    read
}

/// Whether a row's status is a list other than "plan to watch".
fn held_elsewhere(status: &str) -> bool {
    !status.is_empty() && status != "plantowatch"
}

/// One show in the pull, with the episodes Simkl lists under it.
#[derive(Deserialize)]
struct ShowRow {
    #[serde(default)]
    status: String,
    /// Anime only: `tv`, `movie`, `ova`… — what tells a film from a series.
    #[serde(default)]
    anime_type: Option<String>,
    #[serde(default)]
    last_watched_at: Option<String>,
    show: Media,
    #[serde(default)]
    seasons: Vec<SeasonRow>,
}

#[derive(Deserialize, Default)]
struct SeasonRow {
    /// Absent when Simkl did not say: an episode with no season cannot be placed.
    #[serde(default)]
    number: Option<u32>,
    #[serde(default)]
    episodes: Vec<EpisodeRow>,
}

#[derive(Deserialize, Default)]
struct EpisodeRow {
    #[serde(default)]
    number: Option<u32>,
    /// Present when `episode_watched_at` was asked for, and only on an episode the
    /// person watched.
    #[serde(default)]
    watched_at: Option<String>,
    /// How long this episode is, in minutes; `null` when Simkl does not know.
    #[serde(default)]
    runtime: Option<u32>,
}

impl ShowRow {
    /// Where Simkl files the series. An anime film is watched or not, no more.
    fn standing(&self) -> Option<RemoteStanding> {
        if self.anime_type.as_deref() == Some("movie") {
            return None;
        }
        let standing = match self.status.as_str() {
            "watching" => Some(Standing::Watching),
            "completed" => Some(Standing::Completed),
            "hold" => Some(Standing::OnHold),
            "dropped" => Some(Standing::Dropped),
            "plantowatch" => None,
            _ => return None,
        };
        Some(RemoteStanding { title: series_title(self.show.clone())?, standing })
    }

    /// What one show contributes: its watchlist membership when it is on the list,
    /// one fact per watched episode, and the rows that could not be placed.
    ///
    /// With `episode_watched_at=yes` Simkl shares the show's last-watched stamp
    /// across its episodes: honest enough for the one-time baseline, and the reason
    /// a delta asks for it too — an episode that moved carries its own date.
    ///
    /// An episode nobody watched is **not** a skipped row: it is simply not a fact.
    fn into_parts(self) -> (Option<RemoteMembership>, Option<TrackedTitle>, Vec<RemoteWatch>, usize) {
        let ShowRow { status, anime_type, last_watched_at, show, seasons } = self;
        let film = anime_type.as_deref() == Some("movie");
        let minutes = show.minutes();
        let Some(mut title) = series_title(show) else {
            // Without a title anybody can be shown, its episodes are not facts we
            // can place: counted, not guessed.
            return (None, None, Vec::new(), seasons.iter().map(|season| season.episodes.len()).sum());
        };
        // An anime film Simkl keeps under `anime` is one fact, not an episode.
        if film {
            title.kind = "movie".into();
        }
        let membership =
            (status == "plantowatch").then(|| RemoteMembership { title: title.clone(), list: "watchlist".into(), member: true });
        let elsewhere = held_elsewhere(&status).then(|| title.clone());
        let mut watches = Vec::new();
        let mut missing = 0;
        if film {
            if status == "completed" {
                watches.push(RemoteWatch { title, view: TrackedView::Movie, at: at(last_watched_at.as_deref()), minutes });
            }
            return (membership, elsewhere, watches, missing);
        }
        for season in seasons {
            let Some(season_number) = season.number else {
                missing += season.episodes.len();
                continue;
            };
            for episode in season.episodes {
                match (episode.number, at(episode.watched_at.as_deref())) {
                    (Some(number), Some(stamp)) => watches.push(RemoteWatch {
                        title: title.clone(),
                        view: TrackedView::Episode { season: season_number, number },
                        at: Some(stamp),
                        minutes: episode.runtime.filter(|minutes| *minutes > 0).or(minutes),
                    }),
                    // A stamp without a number cannot be placed.
                    (None, Some(_)) => missing += 1,
                    // No stamp: never watched, or the provider did not say, so there
                    // is nothing for a history to carry.
                    (_, None) => {}
                }
            }
        }
        (membership, elsewhere, watches, missing)
    }
}

/// A show's title, with the kind a tracker needs.
///
/// The IMDb id is the identity when Simkl has one. An anime usually has none, and
/// used to be counted as skipped; its `mal`/`anilist`/`kitsu`/`anidb` ids are an
/// identity too (the one the Anime tab keys by), so a row that has any of them is
/// a title with no IMDb id rather than a row we cannot place.
fn series_title(media: Media) -> Option<TrackedTitle> {
    let imdb = media.ids.imdb.as_deref().map(str::trim).unwrap_or_default().to_owned();
    let anime = media.ids.anime();
    let year = media.year.map(|year| year.to_string());
    if !imdb.is_empty() {
        // Both sets: the Anime tab and the anime trackers key by the anime ids.
        let anime = (!anime.is_empty()).then_some(anime);
        return Some(TrackedTitle { imdb: Some(imdb), kind: "series".into(), title: media.title, year, anime });
    }
    let name = media.title.trim();
    (!anime.is_empty() && !name.is_empty()).then(|| TrackedTitle {
        imdb: None,
        kind: "series".into(),
        title: name.to_owned(),
        year,
        anime: Some(anime),
    })
}

#[derive(Deserialize)]
struct MovieRow {
    #[serde(default)]
    status: String,
    #[serde(default)]
    last_watched_at: Option<String>,
    movie: Media,
}

impl MovieRow {
    /// A finished film is a watched fact; anything else is list membership,
    /// which a later slice handles.
    fn watched(self) -> Option<RemoteWatch> {
        if self.status != "completed" {
            return None;
        }
        let minutes = self.movie.minutes();
        let (title, view) = self.movie.into_title_and_view()?;
        Some(RemoteWatch { title, view, at: at(self.last_watched_at.as_deref()), minutes })
    }

    /// A plan-to-watch film as a watchlist membership.
    fn membership(self) -> Option<RemoteMembership> {
        let (title, _) = self.movie.into_title_and_view()?;
        Some(RemoteMembership { title, list: "watchlist".into(), member: true })
    }
}

#[derive(Clone, Deserialize)]
struct Media {
    #[serde(default)]
    title: String,
    #[serde(default, deserialize_with = "number")]
    year: Option<u64>,
    /// Minutes: a film's length, or an episode's.
    #[serde(default, deserialize_with = "number")]
    runtime: Option<u64>,
    #[serde(default)]
    ids: Ids,
}

#[derive(Clone, Deserialize, Default)]
struct Ids {
    #[serde(default)]
    imdb: Option<String>,
    #[serde(default, deserialize_with = "number")]
    mal: Option<u64>,
    #[serde(default, deserialize_with = "number")]
    anilist: Option<u64>,
    #[serde(default, deserialize_with = "number")]
    kitsu: Option<u64>,
    #[serde(default, deserialize_with = "number")]
    anidb: Option<u64>,
}

impl Ids {
    /// The anime databases' ids Simkl names.
    fn anime(&self) -> AnimeIds {
        AnimeIds { kitsu: self.kitsu, anilist: self.anilist, mal: self.mal, anidb: self.anidb }
    }
}

/// Whether `media` (a `show`, `movie` or `anime` object of an answer) is `title`:
/// by the IMDb id, or by an anime database both name.
pub(crate) fn names(media: &Value, title: &TrackedTitle) -> bool {
    let Ok(ids) = serde_json::from_value::<Ids>(media["ids"].clone()) else { return false };
    let imdb = title.imdb.as_deref().map(str::trim).filter(|imdb| !imdb.is_empty());
    imdb.is_some_and(|imdb| ids.imdb.as_deref().map(str::trim) == Some(imdb))
        || title.anime.as_ref().is_some_and(|anime| ids.anime().shares(anime))
}

/// An id Simkl prints as a number or as a string of digits, depending on the
/// endpoint; anything else (an empty string, `null`) is no id.
fn number<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<Option<u64>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|id| *id > 0))
}

impl Media {
    fn minutes(&self) -> Option<u32> {
        self.runtime.and_then(|minutes| u32::try_from(minutes).ok())
    }

    fn into_title_and_view(self) -> Option<(TrackedTitle, TrackedView)> {
        let anime = Some(self.ids.anime()).filter(|anime| !anime.is_empty());
        let imdb = self.ids.imdb?.trim().to_owned();
        if imdb.is_empty() {
            return None;
        }
        Some((
            TrackedTitle { imdb: Some(imdb), kind: "movie".into(), title: self.title, year: self.year.map(|year| year.to_string()), anime },
            TrackedView::Movie,
        ))
    }
}

#[derive(Deserialize)]
struct Playback {
    #[serde(default)]
    progress: f64,
    #[serde(default)]
    paused_at: Option<String>,
    #[serde(default)]
    movie: Option<Media>,
    #[serde(default)]
    show: Option<Media>,
    #[serde(default)]
    episode: Option<Episode>,
}

#[derive(Deserialize)]
struct Episode {
    #[serde(default)]
    season: Option<u32>,
    #[serde(default)]
    number: Option<u32>,
}

impl Playback {
    fn position(self) -> Option<RemotePosition> {
        let percent = self.progress.clamp(0., 100.);
        let paused_at = at(self.paused_at.as_deref());
        match (self.episode.and_then(|episode| Some((episode.season?, episode.number?))), self.show) {
            (Some((season, number)), Some(show)) => {
                let (mut title, _) = show.into_title_and_view()?;
                title.kind = "series".into();
                Some(RemotePosition { title, view: TrackedView::Episode { season, number }, percent, at: paused_at })
            }
            _ => {
                let (title, view) = self.movie?.into_title_and_view()?;
                Some(RemotePosition { title, view, percent, at: paused_at })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::Transport;
    use heronite_watch_core::provider::{Credentials, Secret};
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct Fake {
        answers: HashMap<&'static str, &'static str>,
        seen: Mutex<Vec<String>>,
    }

    impl Fake {
        fn new() -> Self {
            let mut answers = HashMap::new();
            answers.insert(
                "/sync/activities",
                r#"{"all":"2026-01-05T00:00:00Z","movies":{"all":"2026-01-05T00:00:00Z","playback":"2026-01-04T00:00:00Z"}}"#,
            );
            answers.insert(
                "/sync/all-items",
                r#"{
                    "movies":[
                      {"status":"completed","last_watched_at":"2026-01-02T20:00:00Z","movie":{"title":"Inception","year":2010,"ids":{"imdb":"tt1375666"}}},
                      {"status":"plantowatch","movie":{"title":"Dune","ids":{"imdb":"tt1160419"}}},
                      {"status":"completed","movie":{"title":"No ids"}}
                    ],
                    "shows":[{"status":"watching","last_watched_at":"2026-01-03T20:00:00Z","show":{"title":"A Show","ids":{"imdb":"tt0944947"}},
                      "seasons":[{"number":1,"episodes":[{"number":1,"watched_at":"2026-01-03T20:00:00Z"},{"number":2},{"number":3,"watched_at":"2026-01-03T20:00:00Z"}]}]},
                     {"status":"plantowatch","show":{"title":"Another Show","ids":{"imdb":"tt2468"}},"seasons":[]}],
                    "anime":[]
                }"#,
            );
            answers.insert(
                "/sync/playback",
                r#"[
                    {"progress":40.0,"paused_at":"2026-01-04T20:00:00Z","type":"movie","movie":{"title":"Inception","ids":{"imdb":"tt1375666"}}},
                    {"progress":12.5,"paused_at":"2026-01-04T21:00:00Z","type":"episode","show":{"title":"A Show","ids":{"imdb":"tt0944947"}},"episode":{"season":2,"number":3}}
                ]"#,
            );
            Self { answers, seen: Mutex::new(Vec::new()) }
        }

        fn asked(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl Transport for Fake {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!("a pull reads with the bearer")
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!("a pull reads")
        }
        fn get_bearer_answer(&self, url: &Url, token: &str) -> Result<(u16, Vec<u8>)> {
            Ok((200, self.get_bearer(url, token)?))
        }
        fn get_bearer(&self, url: &Url, token: &str) -> Result<Vec<u8>> {
            assert_eq!(token, "simkl_at_x");
            self.seen.lock().unwrap().push(url.to_string());
            self.answers
                .get(url.path())
                .map(|body| body.as_bytes().to_vec())
                .ok_or_else(|| anyhow!("the fake has no answer for {}", url.path()))
        }
    }

    /// A fake that answers each path with a status: the ladder needs refusals.
    struct Sized {
        answers: HashMap<&'static str, (u16, &'static str)>,
        seen: Mutex<Vec<String>>,
    }

    impl Transport for Sized {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!("a pull reads with the bearer")
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!("a pull reads")
        }
        fn get_bearer(&self, url: &Url, token: &str) -> Result<Vec<u8>> {
            Ok(self.get_bearer_answer(url, token)?.1)
        }
        fn get_bearer_answer(&self, url: &Url, _: &str) -> Result<(u16, Vec<u8>)> {
            self.seen.lock().unwrap().push(url.to_string());
            let (status, body) = self.answers.get(url.path()).copied().ok_or_else(|| anyhow!("no answer for {}", url.path()))?;
            Ok((status, body.as_bytes().to_vec()))
        }
    }

    #[test]
    fn a_library_that_is_too_big_is_split_by_type() {
        let mut answers = HashMap::new();
        answers.insert("/sync/activities", (200, r#"{"all":"2026-01-05T00:00:00Z"}"#));
        answers.insert("/sync/all-items", (400, r#"{"error":"max_items"}"#));
        answers.insert(
            "/sync/all-items/movies",
            (200, r#"{"movies":[{"status":"completed","last_watched_at":"2026-01-02T20:00:00Z","movie":{"title":"Inception","ids":{"imdb":"tt1375666"}}}]}"#),
        );
        answers.insert("/sync/all-items/shows", (200, r#"{"shows":[]}"#));
        answers.insert("/sync/all-items/anime", (200, r#"{"anime":[]}"#));
        answers.insert("/sync/playback", (200, "[]"));
        let fake = Sized { answers, seen: Mutex::new(Vec::new()) };
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };

        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        assert_eq!(pulled.watches.len(), 1, "the film came from its own request");
        assert_eq!(pulled.lists, ListAnswer::Whole, "every bucket answered, so the lists are whole");
        let seen = fake.seen.lock().unwrap().clone();
        assert!(seen.iter().any(|url| url.contains("/sync/all-items/movies")), "{seen:?}");
        assert!(seen.iter().any(|url| url.contains("/sync/all-items/shows")), "{seen:?}");
    }

    #[test]
    fn a_listing_with_a_bucket_left_out_is_not_a_whole_list() {
        // The last rung still refuses: the shows are missing from this answer, so
        // a show on the watchlist would look removed. It counts as a delta, and a
        // delta never removes anything (`docs/WATCH-SYNC-RULES.md`).
        let mut answers = HashMap::new();
        answers.insert("/sync/all-items", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/movies", (200, r#"{"movies":[]}"#));
        answers.insert("/sync/all-items/shows", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/shows/watching", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/shows/plantowatch", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/shows/hold", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/shows/completed", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/shows/dropped", (400, r#"{"error":"max_items"}"#));
        answers.insert("/sync/all-items/anime", (200, r#"{"anime":[]}"#));
        answers.insert("/sync/playback", (200, "[]"));
        let fake = Sized { answers, seen: Mutex::new(Vec::new()) };
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };

        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        assert!(pulled.skipped > 0, "the missing bucket is counted: {pulled:?}");
        assert_eq!(pulled.lists, ListAnswer::Delta, "a bucket nobody answered cannot be called absent");
    }

    #[test]
    fn a_refusal_that_is_not_a_size_is_still_an_error() {
        let mut answers = HashMap::new();
        answers.insert("/sync/activities", (200, r#"{"all":"2026-01-05T00:00:00Z"}"#));
        answers.insert("/sync/all-items", (400, r#"{"error":"invalid_date_from"}"#));
        let fake = Sized { answers, seen: Mutex::new(Vec::new()) };
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };

        let error = SimklPull.pull(&ctx, None, &Value::Null).unwrap_err();
        assert!(format!("{error:#}").contains("HTTP 400"), "{error:#}");
        assert_eq!(fake.seen.lock().unwrap().len(), 1, "no ladder on a different refusal");
    }

    struct WithCredentials(Secret);

    impl Credentials for WithCredentials {
        fn get(&self, _: &str) -> Result<Option<Secret>> {
            Ok(Some(self.0.clone()))
        }
        fn set(&self, _: &str, _: &Secret) -> Result<()> {
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    fn credentials() -> WithCredentials {
        WithCredentials(Secret::new(serde_json::json!({
            "clientId": "client-1",
            "accessToken": "simkl_at_x",
            "refreshToken": "simkl_rt_y",
            "scope": "media:read",
            "expiresAt": "2099-01-01T00:00:00Z",
        })))
    }

    /// A session whose stamp has run out: the pull must trade the refresh token
    /// for a new pair before it reads anything.
    struct Expired {
        secret: Mutex<Secret>,
        seen: Mutex<Vec<String>>,
    }

    impl Expired {
        fn new() -> Self {
            Self {
                secret: Mutex::new(Secret::new(serde_json::json!({
                    "clientId": "client-1",
                    "accessToken": "stale_at",
                    "refreshToken": "simkl_rt_y",
                    "scope": "media:read",
                    "expiresAt": "2020-01-01T00:00:00Z",
                }))),
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl Transport for Expired {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            unreachable!("a pull reads with the bearer")
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!("the refresh answers with a status")
        }
        fn post_json_answer(&self, url: &Url, body: &serde_json::Value) -> Result<(u16, Vec<u8>)> {
            assert_eq!(url.path(), "/oauth2/token");
            assert_eq!(body["grant_type"], "refresh_token");
            Ok((200, br#"{"access_token":"fresh_at","refresh_token":"rt2","expires_in":604800,"scope":"media:read"}"#.to_vec()))
        }
        fn get_bearer(&self, url: &Url, token: &str) -> Result<Vec<u8>> {
            self.seen.lock().unwrap().push(format!("{} {token}", url.path()));
            Ok(br#"{"all":"2026-01-05T00:00:00Z"}"#.to_vec())
        }
    }

    impl Credentials for Expired {
        fn get(&self, _: &str) -> Result<Option<Secret>> {
            Ok(Some(self.secret.lock().unwrap().clone()))
        }
        fn set(&self, _: &str, secret: &Secret) -> Result<()> {
            *self.secret.lock().unwrap() = secret.clone();
            Ok(())
        }
        fn clear(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn an_expired_session_is_refreshed_before_the_pull_reads() {
        let fake = Expired::new();
        let ctx = Ctx { http: &fake, credentials: &fake };
        let snapshot = SimklPull.snapshot(&ctx).unwrap();
        assert_eq!(snapshot["all"], "2026-01-05T00:00:00Z");
        assert_eq!(fake.seen.lock().unwrap().as_slice(), ["/sync/activities fresh_at"], "the call carried the refreshed token");
        let kept = crate::auth::tokens_of(&fake.secret.lock().unwrap().clone()).expect("the new pair");
        assert_eq!(kept.access_token, "fresh_at", "the store keeps the refreshed pair");
    }

    #[test]
    fn a_snapshot_is_the_change_query_and_its_all_decides() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let snapshot = SimklPull.snapshot(&ctx).unwrap();
        assert_eq!(snapshot["all"], "2026-01-05T00:00:00Z");
        assert!(SimklPull.unchanged(&snapshot, &snapshot));
        assert!(!SimklPull.unchanged(&snapshot, &serde_json::json!({"all": "2026-01-06T00:00:00Z"})));
        assert!(!SimklPull.unchanged(&serde_json::json!({}), &snapshot), "no all is not 'unchanged'");
    }

    #[test]
    fn every_pull_asks_for_every_episode() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let _ = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        let seen = fake.asked();
        assert!(seen.iter().any(|url| url.contains("include_all_episodes=yes")), "{seen:?}");
        assert!(
            seen.iter()
                .filter(|url| url.contains("/sync/all-items"))
                .all(|url| url.contains("episode_watched_at=yes") && url.contains("extended=full")),
            "the episodes and their stamps, on every pull: {seen:?}"
        );

        let since = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
        let _ = SimklPull.pull(&ctx, Some(&since), &Value::Null).unwrap();
        let seen = fake.asked();
        let delta: Vec<&String> = seen.iter().filter(|url| url.contains("date_from=")).collect();
        assert!(!delta.is_empty(), "{seen:?}");
        assert!(delta.iter().all(|url| url.contains("include_all_episodes=yes")), "completed shows too: {seen:?}");
    }

    #[test]
    fn the_first_pull_has_no_date_and_later_ones_do() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let _ = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        let seen = fake.asked();
        assert!(seen.iter().any(|url| url.contains("/sync/all-items?") && !url.contains("date_from")), "{seen:?}");
        assert!(seen.iter().all(|url| url.contains("client_id=client-1") && url.contains("app-name=hearthdeck-hero")), "{seen:?}");

        let fake = Fake::new();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let since = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
        let _ = SimklPull.pull(&ctx, Some(&since), &Value::Null).unwrap();
        let seen = fake.asked();
        assert!(
            seen.iter().any(|url| url.contains("date_from=2026-01-01T00%3A00%3A00Z") || url.contains("date_from=2026-01-01T00:00:00Z")),
            "the exact stamp comes back: {seen:?}"
        );
    }

    #[test]
    fn a_list_that_moved_asks_for_the_whole_listing() {
        // A title left the watchlist on the phone: `movies.plantowatch` moved. A
        // delta would not name the title that stayed, so the listing is asked for
        // whole and its silence can mean "removed there".
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let since = serde_json::json!({
            "all": "2026-01-01T00:00:00Z",
            "movies": {"all": "2026-01-01T00:00:00Z", "plantowatch": "2025-12-30T00:00:00Z"},
        });
        let now = serde_json::json!({
            "all": "2026-01-05T00:00:00Z",
            "movies": {"all": "2026-01-05T00:00:00Z", "plantowatch": "2026-01-04T00:00:00Z"},
        });

        let pulled = SimklPull.pull(&ctx, Some(&since), &now).unwrap();
        assert_eq!(pulled.lists, ListAnswer::Whole, "a list that moved is only knowable whole");
        let seen = fake.asked();
        assert!(
            seen.iter().filter(|url| url.contains("/sync/all-items")).all(|url| !url.contains("date_from")),
            "the whole listing, not a delta: {seen:?}"
        );
    }

    #[test]
    fn a_pull_where_no_list_moved_keeps_its_window() {
        // Watching a film moves `all` and `movies.all`, never a list's stamp: the
        // delta is enough, and what it says about the lists is partial.
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let since = serde_json::json!({
            "all": "2026-01-01T00:00:00Z",
            "movies": {"all": "2026-01-01T00:00:00Z", "plantowatch": "2025-12-30T00:00:00Z"},
        });
        let now = serde_json::json!({
            "all": "2026-01-05T00:00:00Z",
            "movies": {"all": "2026-01-05T00:00:00Z", "plantowatch": "2025-12-30T00:00:00Z"},
        });

        let pulled = SimklPull.pull(&ctx, Some(&since), &now).unwrap();
        assert_eq!(pulled.lists, ListAnswer::Delta, "a delta says nothing about the titles it leaves out");
        let seen = fake.asked();
        assert!(seen.iter().any(|url| url.contains("/sync/all-items") && url.contains("date_from=")), "the window is kept: {seen:?}");
    }

    #[test]
    fn a_completed_film_is_a_watch_and_the_rest_is_counted() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        assert_eq!(pulled.watches.len(), 3, "{:?}", pulled.watches);
        let watch = &pulled.watches[0];
        assert_eq!(watch.title.imdb.as_deref(), Some("tt1375666"));
        assert_eq!(watch.view, TrackedView::Movie);
        assert!(watch.at.is_some(), "the provider's own stamp");

        // The show arrives as its episodes, each its own fact.
        assert_eq!(pulled.watches[1].view, TrackedView::Episode { season: 1, number: 1 });
        assert_eq!(pulled.watches[2].view, TrackedView::Episode { season: 1, number: 3 });
        assert_eq!(pulled.watches[1].title.kind, "series");
        assert_eq!(pulled.watches[1].title.imdb.as_deref(), Some("tt0944947"));
        // the id-less film; the unwatched episode is not a skipped row
        assert_eq!(pulled.skipped, 1, "{pulled:?}");
        assert_eq!(pulled.memberships.len(), 2, "the film and the series on the list");
        assert_eq!(pulled.memberships[0].list, "watchlist");
        assert_eq!(pulled.memberships[0].title.imdb.as_deref(), Some("tt1160419"));
        assert_eq!(pulled.memberships[1].title.kind, "series", "a show can be on the list too");
        assert_eq!(pulled.memberships[1].title.imdb.as_deref(), Some("tt2468"));
    }

    #[test]
    fn an_anime_without_an_imdb_id_keeps_its_anime_ids_instead_of_being_skipped() {
        let mut fake = Fake::new();
        fake.answers.insert(
            "/sync/all-items",
            r#"{"movies":[],"shows":[],"anime":[
              {"status":"watching","anime_type":"tv","show":{"title":"One Piece","ids":{"simkl":1,"mal":"21","anilist":21,"kitsu":"12","anidb":"69","imdb":null}},
               "seasons":[{"number":1,"episodes":[{"number":1,"watched_at":"2026-01-03T20:00:00Z"},{"number":2,"watched_at":"2026-01-03T20:00:00Z"}]}]},
              {"status":"plantowatch","anime_type":"tv","show":{"title":"Planned","ids":{"mal":"5"}},"seasons":[]},
              {"status":"completed","anime_type":"movie","last_watched_at":"2026-01-02T20:00:00Z","show":{"title":"A Film","ids":{"anilist":199}},"seasons":[]},
              {"status":"watching","anime_type":"tv","show":{"title":"With Imdb","ids":{"imdb":"tt7","mal":"9"}},
               "seasons":[{"number":1,"episodes":[{"number":1,"watched_at":"2026-01-03T20:00:00Z"}]}]},
              {"status":"watching","anime_type":"tv","show":{"title":"No ids at all","ids":{}},
               "seasons":[{"number":1,"episodes":[{"number":1,"watched_at":"2026-01-03T20:00:00Z"}]}]}
            ]}"#,
        );
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();

        let episodes: Vec<_> = pulled.watches.iter().filter(|watch| watch.title.title == "One Piece").collect();
        assert_eq!(episodes.len(), 2, "{:?}", pulled.watches);
        assert_eq!(episodes[1].view, TrackedView::Episode { season: 1, number: 2 });
        assert_eq!(episodes[0].title.imdb, None);
        assert_eq!(episodes[0].title.anime, Some(AnimeIds { kitsu: Some(12), anilist: Some(21), mal: Some(21), anidb: Some(69) }));

        let film = pulled.watches.iter().find(|watch| watch.title.title == "A Film").expect("the film");
        assert_eq!((film.view.clone(), film.title.kind.as_str()), (TrackedView::Movie, "movie"));
        assert_eq!(film.title.anime.as_ref().and_then(|ids| ids.anilist), Some(199));

        let planned = pulled.memberships.iter().find(|membership| membership.title.title == "Planned").expect("the plan");
        assert_eq!(planned.title.anime.as_ref().and_then(|ids| ids.mal), Some(5));

        // An IMDb id keeps being the identity, and the anime ids stay beside it.
        let imdb = pulled.watches.iter().find(|watch| watch.title.title == "With Imdb").unwrap();
        assert_eq!(imdb.title.imdb.as_deref(), Some("tt7"));
        assert_eq!(imdb.title.anime, Some(AnimeIds { mal: Some(9), ..AnimeIds::default() }));
        // Only the row with no identity at all is still a skip.
        assert_eq!(pulled.skipped, 1, "{pulled:?}");
    }

    #[test]
    fn playback_becomes_positions_with_a_view() {
        let fake = Fake::new();
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        assert_eq!(pulled.positions.len(), 2);
        assert_eq!(pulled.positions[0].percent, 40.0);
        assert_eq!(pulled.positions[0].view, TrackedView::Movie);
        assert_eq!(pulled.positions[1].percent, 12.5);
        assert_eq!(pulled.positions[1].view, TrackedView::Episode { season: 2, number: 3 });
        assert_eq!(pulled.positions[1].title.kind, "series");
    }

    #[test]
    fn without_a_session_a_pull_says_so() {
        let fake = Fake::new();
        struct None_;

        impl Credentials for None_ {
            fn get(&self, _: &str) -> Result<Option<Secret>> {
                Ok(None)
            }
            fn set(&self, _: &str, _: &Secret) -> Result<()> {
                Ok(())
            }
            fn clear(&self, _: &str) -> Result<()> {
                Ok(())
            }
        }
        let credentials = None_;
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let error = SimklPull.snapshot(&ctx).unwrap_err();
        assert!(format!("{error:#}").contains("sign in"), "{error:#}");
    }

    #[test]
    fn a_bad_row_is_skipped_and_the_rest_arrives() {
        let mut fake = Fake::new();
        fake.answers.insert(
            "/sync/all-items",
            r#"{"movies":[
              {"status":null,"movie":{"title":"Null status","ids":{"imdb":"tt1"}}},
              {"status":"plantowatch","movie":{"title":"Dune","ids":{"imdb":"tt2"}}}],
             "shows":[{"status":"watching","show":{"title":7,"ids":{"imdb":"tt3"}}}],"anime":[]}"#,
        );
        fake.answers.insert(
            "/sync/playback",
            r#"[{"progress":"x","movie":{"title":"Bad","ids":{"imdb":"tt4"}}},{"progress":5,"movie":{"title":"Good","ids":{"imdb":"tt5"}}}]"#,
        );
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let pulled = SimklPull.pull(&ctx, None, &Value::Null).unwrap();
        assert_eq!(pulled.memberships.len(), 1);
        assert_eq!(pulled.positions.len(), 1);
        assert_eq!(pulled.skipped, 3, "{pulled:?}");
        assert_eq!(pulled.lists, ListAnswer::Delta, "an unread row could be on a list");

        fake.answers.insert("/sync/all-items", r#"{"movies":"none"}"#);
        let ctx = Ctx { http: &fake, credentials: &credentials };
        assert!(SimklPull.pull(&ctx, None, &Value::Null).is_err(), "not the expected shape at all");
    }

    #[test]
    fn titles_held_under_another_status_are_reported() {
        let mut fake = Fake::new();
        fake.answers.insert(
            "/sync/all-items",
            r#"{"movies":[
              {"status":"completed","movie":{"title":"Seen","ids":{"imdb":"tt1"}}},
              {"status":"plantowatch","movie":{"title":"Planned","ids":{"imdb":"tt2"}}},
              {"status":"dropped","movie":{"title":"Dropped","ids":{"imdb":"tt3"}}}],
             "shows":[{"status":"hold","show":{"title":"Held","ids":{"imdb":"tt4"}},"seasons":[]}],
             "anime":[{"status":"watching","anime_type":"tv","show":{"title":"Anime","ids":{"imdb":"tt5","mal":"9"}},"seasons":[]}]}"#,
        );
        let credentials = credentials();
        let ctx = Ctx { http: &fake, credentials: &credentials };
        let delta = serde_json::json!({"all": "2026-01-01T00:00:00Z"});
        for since in [None, Some(&delta)] {
            let pulled = SimklPull.pull(&ctx, since, &Value::Null).unwrap();
            let names: Vec<_> = pulled.elsewhere.iter().map(|title| title.title.as_str()).collect();
            assert_eq!(names, ["Seen", "Dropped", "Held", "Anime"]);
            assert_eq!(pulled.elsewhere[3].anime.as_ref().and_then(|ids| ids.mal), Some(9));
            assert_eq!(pulled.elsewhere[3].imdb.as_deref(), Some("tt5"));
        }
    }
}
