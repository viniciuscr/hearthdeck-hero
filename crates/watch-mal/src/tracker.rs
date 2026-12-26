//! Delivering events to a MyAnimeList list.
//!
//! One anime entry holds a status and a count of watched episodes
//! (`my_list_status`), so an event becomes a read of the entry and, when it
//! changes anything, one `PUT` (or `DELETE`). Reading first is what keeps the
//! tracker from ever lowering a count the person raised elsewhere.
//!
//! MAL does not publish a rate limit, and a 403 can mean "DoS detected" rather
//! than "forbidden", so requests are spaced at least [`GAP`] apart across the
//! whole process, and a 403 is retried later instead of dropped.
//! <https://myanimelist.net/apiconfig/references/api/v2>

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use serde::Deserialize;
use url::Url;

use heronite_watch_animeids::resolve;
use heronite_watch_core::http::Transport;
use heronite_watch_core::tracker::{Delivery, ListChange, TrackEvent, TrackedTitle, TrackedView, TrackedWatch, WatchTracker, NOT_THEIRS};

/// MAL's API root.
pub const API: &str = "https://api.myanimelist.net/v2";
/// The least time between two requests of this process.
pub const GAP: Duration = Duration::from_secs(1);

/// When the last request left, shared by every tracker of the process: two
/// accounts or two threads still talk to one server from one address.
static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::new(None);

/// The delivery side of one signed-in account.
pub struct MalTracker<'a> {
    http: &'a dyn Transport,
    token: String,
    gap: Duration,
}

impl<'a> MalTracker<'a> {
    pub fn new(http: &'a dyn Transport, token: &str) -> Self {
        Self { http, token: token.to_owned(), gap: GAP }
    }

    /// The same, with another spacing between requests. A test passes zero; the
    /// app has no reason to.
    pub fn with_gap(mut self, gap: Duration) -> Self {
        self.gap = gap;
        self
    }

    fn pause(&self) {
        if self.gap.is_zero() {
            return;
        }
        let mut last = LAST_REQUEST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(sent) = *last {
            if let Some(wait) = self.gap.checked_sub(sent.elapsed()) {
                std::thread::sleep(wait);
            }
        }
        *last = Some(Instant::now());
    }

    fn entry_url(&self, anime: u64) -> Url {
        Url::parse(&format!("{API}/anime/{anime}/my_list_status")).expect("a numeric path")
    }

    /// The anime and the person's entry for it.
    fn read(&self, anime: u64) -> std::result::Result<Anime, Stop> {
        let url = Url::parse(&format!("{API}/anime/{anime}?fields=num_episodes,my_list_status")).expect("a numeric path");
        self.pause();
        let (status, body) = self.http.get_bearer_answer(&url, &self.token).map_err(retry)?;
        refused(status)?;
        serde_json::from_slice(&body)
            .map_err(|e| Delivery::Retry { reason: format!("MyAnimeList's answer is unreadable: {e}"), after: None }.into())
    }

    /// Writes the entry; only the fields given change.
    fn write(&self, anime: u64, fields: &[(&str, &str)]) -> std::result::Result<(), Stop> {
        self.pause();
        let (status, _) = self.http.put_form_bearer(&self.entry_url(anime), fields, &self.token).map_err(retry)?;
        refused(status)
    }

    /// Removes the entry; one that is not there is as good as removed.
    fn remove(&self, anime: u64) -> std::result::Result<(), Stop> {
        self.pause();
        let (status, _) = self.http.delete_bearer(&self.entry_url(anime), &self.token).map_err(retry)?;
        if status == 404 {
            return Ok(());
        }
        refused(status)
    }

    /// The MAL id: the title's own, else ARM's answer for the ids it has.
    fn anime_id(&self, title: &TrackedTitle) -> std::result::Result<u64, Delivery> {
        let Some(ids) = title.anime.as_ref().filter(|ids| !ids.is_empty()) else {
            return Err(Delivery::Unmatched(NOT_THEIRS.into()));
        };
        if let Some(mal) = ids.mal {
            return Ok(mal);
        }
        match resolve(self.http, ids) {
            Ok(Some(mapping)) => mapping.anime.mal.ok_or_else(|| Delivery::Unmatched("MyAnimeList does not list this anime".into())),
            Ok(None) => Err(Delivery::Unmatched("no MyAnimeList id is known for this anime".into())),
            Err(error) => Err(Delivery::Retry { reason: format!("looking up the MyAnimeList id: {error:#}"), after: None }),
        }
    }

    fn event(&self, event: &TrackEvent) -> std::result::Result<Delivery, Stop> {
        let anime = self.anime_id(&event.title)?;
        match (&event.watch, &event.view) {
            (TrackedWatch::SetAside, _) => self.set_aside(anime),
            (TrackedWatch::InProgress { .. }, _) => Err(Delivery::Unmatched("MyAnimeList keeps no positions".into()).into()),
            (TrackedWatch::Watched, TrackedView::Movie) => {
                // Finished there already: its date is the person's.
                if self.read(anime)?.my_list_status.is_some_and(|entry| entry.status == "completed") {
                    return Ok(Delivery::Delivered);
                }
                self.finish(anime, 1, event.day())?;
                Ok(Delivery::Delivered)
            }
            (TrackedWatch::Unwatched, TrackedView::Movie) => self.unwatched_movie(anime),
            (TrackedWatch::Watched, TrackedView::Episode { number, .. }) => self.watched_episode(anime, *number, event.day()),
            (TrackedWatch::Unwatched, TrackedView::Episode { number, .. }) => self.unwatched_episode(anime, *number),
        }
    }

    /// Episode `number` was watched: the count becomes `number` unless it is
    /// already that or more, and the entry is completed when that was the last.
    fn watched_episode(&self, anime: u64, number: u32, day: Option<NaiveDate>) -> std::result::Result<Delivery, Stop> {
        let found = self.read(anime)?;
        // Counted differently there (a show listed as one long season): a guess
        // would mark another season's episodes.
        if found.num_episodes > 0 && number > found.num_episodes {
            return Ok(Delivery::Unmatched(format!("MyAnimeList's entry has no episode {number}")));
        }
        let current = found.watched();
        let entry = found.my_list_status.as_ref();
        let rewatching = entry.is_some_and(|entry| entry.is_rewatching);
        // A completed entry is all watched even when it counts 0.
        if current >= number || (!rewatching && entry.is_some_and(|entry| entry.status == "completed")) {
            return Ok(Delivery::Delivered);
        }
        // A rewatch stays a rewatch: only its count moves.
        if rewatching {
            self.write(anime, &[("num_watched_episodes", &number.to_string())])?;
            return Ok(Delivery::Delivered);
        }
        if found.num_episodes > 0 && number >= found.num_episodes {
            self.finish(anime, number, day)?;
        } else {
            self.write(anime, &[("status", "watching"), ("num_watched_episodes", &number.to_string())])?;
        }
        Ok(Delivery::Delivered)
    }

    /// Completes the entry, with the day it was finished when that is known. The
    /// reference lists `finish_date` only in the answer; the endpoint takes it.
    fn finish(&self, anime: u64, count: u32, day: Option<NaiveDate>) -> std::result::Result<(), Stop> {
        let (count, day) = (count.to_string(), day.map(|day| day.to_string()));
        let mut fields = vec![("status", "completed"), ("num_watched_episodes", count.as_str())];
        fields.extend(day.as_deref().map(|day| ("finish_date", day)));
        self.write(anime, &fields)
    }

    /// Episode `number` was un-marked. The count is a number, not a set: only
    /// the **latest** counted episode can be taken back (the count drops to the
    /// one before it, and a count of zero is a planned entry again). An earlier
    /// one would have to lower the count past episodes still watched, so it is
    /// said and left alone; asking again could not change that.
    fn unwatched_episode(&self, anime: u64, number: u32) -> std::result::Result<Delivery, Stop> {
        let found = self.read(anime)?;
        let watched = found.watched();
        if found.my_list_status.is_none() || watched < number {
            return Ok(Delivery::Delivered);
        }
        if watched > number {
            return Ok(Delivery::Unmatched(format!(
                "MyAnimeList counts progress, not episodes: episode {number} stays counted while you have watched up to {watched}"
            )));
        }
        let count = number - 1;
        if found.my_list_status.as_ref().is_some_and(|entry| entry.is_rewatching) {
            self.write(anime, &[("num_watched_episodes", &count.to_string())])?;
            return Ok(Delivery::Delivered);
        }
        let status = match found.my_list_status.as_ref().map(|entry| entry.status.as_str()) {
            _ if count == 0 => "plan_to_watch",
            Some(kept @ ("on_hold" | "dropped")) => kept,
            _ => "watching",
        };
        self.write(anime, &[("status", status), ("num_watched_episodes", &count.to_string())])?;
        Ok(Delivery::Delivered)
    }

    /// Off the "watching" list, the count kept. A rewatch given up is a finished
    /// show again.
    fn set_aside(&self, anime: u64) -> std::result::Result<Delivery, Stop> {
        let found = self.read(anime)?;
        match &found.my_list_status {
            Some(entry) if entry.is_rewatching => {
                let count = found.num_episodes.max(entry.num_episodes_watched).to_string();
                self.write(anime, &[("status", "completed"), ("is_rewatching", "false"), ("num_watched_episodes", &count)])?;
            }
            Some(entry) if entry.status == "watching" => self.write(anime, &[("status", "on_hold")])?,
            _ => {}
        }
        Ok(Delivery::Delivered)
    }

    /// A film was un-marked: a completed entry goes back to plan-to-watch rather
    /// than being deleted (the entry is also the person's score and dates). Any
    /// other status was not set by watching it, so it stays.
    fn unwatched_movie(&self, anime: u64) -> std::result::Result<Delivery, Stop> {
        let found = self.read(anime)?;
        if found.my_list_status.as_ref().is_some_and(|entry| entry.status == "completed") {
            self.write(anime, &[("status", "plan_to_watch"), ("num_watched_episodes", "0")])?;
        }
        Ok(Delivery::Delivered)
    }

    fn list(&self, change: &ListChange) -> std::result::Result<Delivery, Stop> {
        // The id first: a title that is no anime is not told about lists either.
        let anime = self.anime_id(&change.title);
        if change.list != "watchlist" && !matches!(&anime, Err(Delivery::Unmatched(why)) if why == NOT_THEIRS) {
            return Err(Delivery::Unmatched("MyAnimeList keeps a plan-to-watch list, no other".into()).into());
        }
        let anime = anime?;
        let found = self.read(anime)?;
        if change.member {
            // An entry that exists is the person's own doing; a plan must not
            // demote it.
            if found.my_list_status.is_none() {
                self.write(anime, &[("status", "plan_to_watch")])?;
            }
        } else if found.my_list_status.as_ref().is_some_and(|entry| entry.status == "plan_to_watch") {
            self.remove(anime)?;
        }
        Ok(Delivery::Delivered)
    }
}

impl WatchTracker for MalTracker<'_> {
    fn id(&self) -> &'static str {
        crate::PROVIDER
    }

    fn name(&self) -> &'static str {
        "MyAnimeList"
    }

    fn deliver(&self, event: &TrackEvent) -> Result<Delivery> {
        answered(self.event(event))
    }

    fn sync_list(&self, change: &ListChange) -> Result<Delivery> {
        answered(self.list(change))
    }
}

/// Why a write stopped short: an answer about this title, or an account MyAnimeList
/// no longer accepts — which says nothing about the title, so the outbox must keep
/// the event instead of settling it.
#[derive(Debug)]
enum Stop {
    Answer(Delivery),
    SignedOut,
}

impl From<Delivery> for Stop {
    fn from(delivery: Delivery) -> Self {
        Self::Answer(delivery)
    }
}

fn answered(outcome: std::result::Result<Delivery, Stop>) -> Result<Delivery> {
    match outcome {
        Ok(delivery) | Err(Stop::Answer(delivery)) => Ok(delivery),
        Err(Stop::SignedOut) => Err(anyhow!("MyAnimeList no longer accepts this sign-in: sign in to MyAnimeList again")),
    }
}

/// A transport failure is the network: ask again later.
fn retry(error: anyhow::Error) -> Delivery {
    Delivery::Retry { reason: format!("MyAnimeList could not be reached: {error:#}"), after: None }
}

/// `Ok` for a success; otherwise what the outbox should do with the status.
/// 401 is the token (signing in again is the only cure); 403 may be MAL's
/// throttling and a 429 or 5xx is plainly temporary, so those are retried.
fn refused(status: u16) -> std::result::Result<(), Stop> {
    match status {
        200..=299 => Ok(()),
        401 => Err(Stop::SignedOut),
        404 => Err(Delivery::Unmatched("MyAnimeList does not know this anime".into()).into()),
        403 | 429 | 500..=599 => Err(Delivery::Retry { reason: format!("MyAnimeList answered HTTP {status}"), after: None }.into()),
        status => Err(Delivery::Unmatched(format!("MyAnimeList refused this (HTTP {status})")).into()),
    }
}

#[derive(Deserialize, Default)]
struct Anime {
    #[serde(default)]
    num_episodes: u32,
    #[serde(default)]
    my_list_status: Option<ListStatus>,
}

#[derive(Deserialize)]
struct ListStatus {
    #[serde(default)]
    status: String,
    #[serde(default)]
    num_episodes_watched: u32,
    #[serde(default)]
    is_rewatching: bool,
}

impl Anime {
    fn watched(&self) -> u32 {
        self.my_list_status.as_ref().map_or(0, |entry| entry.num_episodes_watched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use heronite_watch_core::tracker::AnimeIds;

    #[derive(Default)]
    struct Fake {
        entry: &'static str,
        read_status: Option<u16>,
        write_status: u16,
        arm: Option<&'static str>,
        seen: Mutex<Vec<String>>,
        tokens: Mutex<Vec<String>>,
    }

    impl Fake {
        fn with(entry: &'static str) -> Self {
            Self { entry, write_status: 200, ..Default::default() }
        }
        fn seen(&self) -> Vec<String> {
            self.seen.lock().unwrap().clone()
        }
        fn log(&self, line: String) {
            self.seen.lock().unwrap().push(line);
        }
    }

    fn form(fields: &[(&str, &str)]) -> String {
        fields.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            self.log(format!("ARM {url}"));
            self.arm.map(|body| body.as_bytes().to_vec()).ok_or_else(|| anyhow::anyhow!("no ARM"))
        }
        fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn get_bearer_answer(&self, url: &Url, token: &str) -> Result<(u16, Vec<u8>)> {
            self.log(format!("GET {url}"));
            self.tokens.lock().unwrap().push(token.to_owned());
            Ok((self.read_status.unwrap_or(200), self.entry.as_bytes().to_vec()))
        }
        fn put_form_bearer(&self, url: &Url, fields: &[(&str, &str)], token: &str) -> Result<(u16, Vec<u8>)> {
            self.log(format!("PUT {} {}", url.path(), form(fields)));
            self.tokens.lock().unwrap().push(token.to_owned());
            Ok((self.write_status, b"{}".to_vec()))
        }
        fn delete_bearer(&self, url: &Url, _: &str) -> Result<(u16, Vec<u8>)> {
            self.log(format!("DELETE {}", url.path()));
            Ok((self.write_status, Vec::new()))
        }
    }

    const WATCHING_3_OF_12: &str =
        r#"{"id":1,"num_episodes":12,"my_list_status":{"status":"watching","num_episodes_watched":3,"score":0,"is_rewatching":false}}"#;
    const NO_ENTRY: &str = r#"{"id":1,"num_episodes":12}"#;
    const PLANNED: &str = r#"{"id":1,"num_episodes":12,"my_list_status":{"status":"plan_to_watch","num_episodes_watched":0}}"#;

    fn title(mal: Option<u64>, kitsu: Option<u64>) -> TrackedTitle {
        TrackedTitle {
            imdb: None,
            kind: "series".into(),
            title: "Frieren".into(),
            year: None,
            anime: Some(AnimeIds { mal, kitsu, ..Default::default() }),
        }
    }

    fn event(view: TrackedView, watch: TrackedWatch) -> TrackEvent {
        TrackEvent { seq: 1, at: Utc::now(), title: title(Some(52991), None), view, watch }
    }

    fn episode(number: u32) -> TrackedView {
        TrackedView::Episode { season: 1, number }
    }

    fn tracker(fake: &Fake) -> MalTracker<'_> {
        MalTracker::new(fake, "tok").with_gap(Duration::ZERO)
    }

    #[test]
    fn a_title_set_aside_goes_on_hold_where_it_is() {
        let puts = |entry: &'static str| {
            let fake = Fake::with(entry);
            assert_eq!(tracker(&fake).deliver(&event(episode(3), TrackedWatch::SetAside)).unwrap(), Delivery::Delivered);
            fake.seen()
                .into_iter()
                .filter_map(|line| line.strip_prefix("PUT ")?.split_once(' ').map(|(_, form)| form.to_owned()))
                .collect::<Vec<_>>()
        };
        let watching = r#"{"num_episodes":12,"my_list_status":{"status":"watching","num_episodes_watched":2,"is_rewatching":false}}"#;
        let again = r#"{"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":2,"is_rewatching":true}}"#;
        let done = r#"{"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":12,"is_rewatching":false}}"#;
        assert_eq!(puts(watching), ["status=on_hold"]);
        assert_eq!(puts(again), ["status=completed&is_rewatching=false&num_watched_episodes=12"]);
        assert!(puts(done).is_empty() && puts(r#"{"num_episodes":12}"#).is_empty());
    }

    #[test]
    fn a_watched_episode_raises_the_count_and_keeps_watching() {
        let fake = Fake::with(WATCHING_3_OF_12);
        let delivery = tracker(&fake).deliver(&event(episode(4), TrackedWatch::Watched)).unwrap();
        assert_eq!(delivery, Delivery::Delivered);
        let seen = fake.seen();
        assert!(seen[0].starts_with("GET https://api.myanimelist.net/v2/anime/52991?fields=num_episodes"), "{seen:?}");
        assert_eq!(seen[1], "PUT /v2/anime/52991/my_list_status status=watching&num_watched_episodes=4");
        assert!(fake.tokens.lock().unwrap().iter().all(|t| t == "tok"));
    }

    #[test]
    fn the_last_episode_completes_the_entry() {
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).deliver(&event(episode(12), TrackedWatch::Watched)).unwrap();
        let today = Utc::now().with_timezone(&chrono::Local).date_naive();
        let put = "PUT /v2/anime/52991/my_list_status status=completed&num_watched_episodes=12";
        assert_eq!(fake.seen()[1], format!("{put}&finish_date={today}"));

        let undated = TrackEvent { at: TrackEvent::no_date(), ..event(episode(12), TrackedWatch::Watched) };
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).deliver(&undated).unwrap();
        assert_eq!(fake.seen()[1], put, "a day nobody knows is not sent as today");
    }

    #[test]
    fn a_count_is_never_lowered_by_a_watch() {
        let fake = Fake::with(WATCHING_3_OF_12);
        let delivery = tracker(&fake).deliver(&event(episode(2), TrackedWatch::Watched)).unwrap();
        assert_eq!(delivery, Delivery::Delivered);
        assert_eq!(fake.seen().len(), 1, "only the read: {:?}", fake.seen());
    }

    #[test]
    fn a_first_episode_creates_the_entry() {
        let fake = Fake::with(NO_ENTRY);
        tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=watching&num_watched_episodes=1");
    }

    #[test]
    fn a_movie_is_completed_with_one_episode_and_goes_back_to_planned_when_unwatched() {
        let fake = Fake::with(NO_ENTRY);
        tracker(&fake).deliver(&event(TrackedView::Movie, TrackedWatch::Watched)).unwrap();
        assert!(fake.seen()[1].starts_with("PUT /v2/anime/52991/my_list_status status=completed&num_watched_episodes=1&finish_date="));
        const DONE: &str = r#"{"id":1,"num_episodes":1,"my_list_status":{"status":"completed","num_episodes_watched":1}}"#;
        let fake = Fake::with(DONE);
        tracker(&fake).deliver(&event(TrackedView::Movie, TrackedWatch::Watched)).unwrap();
        assert_eq!(fake.seen().len(), 1, "finished there already: its date stays");
        let fake = Fake::with(DONE);
        tracker(&fake).deliver(&event(TrackedView::Movie, TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=plan_to_watch&num_watched_episodes=0", "not deleted");
        assert_eq!(fake.seen().len(), 2);
        // Nothing listed, or a status watching did not set: nothing to take back.
        for entry in [NO_ENTRY, WATCHING_3_OF_12] {
            let fake = Fake::with(entry);
            let delivery = tracker(&fake).deliver(&event(TrackedView::Movie, TrackedWatch::Unwatched)).unwrap();
            assert_eq!(delivery, Delivery::Delivered);
            assert_eq!(fake.seen().len(), 1, "only the read: {:?}", fake.seen());
        }
    }

    #[test]
    fn a_position_is_not_something_mal_keeps() {
        let fake = Fake::with(NO_ENTRY);
        let delivery = tracker(&fake).deliver(&event(episode(1), TrackedWatch::InProgress { position_ms: 1, duration_ms: 2 })).unwrap();
        assert_eq!(delivery, Delivery::Unmatched("MyAnimeList keeps no positions".into()));
        assert!(fake.seen().is_empty());
    }

    #[test]
    fn an_unwatched_episode_steps_the_count_back_only_when_it_had_reached_it() {
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).deliver(&event(episode(3), TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=watching&num_watched_episodes=2");
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).deliver(&event(episode(5), TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen().len(), 1, "a later episode's un-mark changes nothing");
        let fake = Fake::with(r#"{"id":1,"num_episodes":1,"my_list_status":{"status":"plan_to_watch","num_episodes_watched":1}}"#);
        tracker(&fake).deliver(&event(episode(1), TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=plan_to_watch&num_watched_episodes=0");
    }

    #[test]
    fn unmarking_an_early_episode_leaves_the_count_and_says_so() {
        let fake = Fake::with(WATCHING_3_OF_12);
        let delivery = tracker(&fake).deliver(&event(episode(1), TrackedWatch::Unwatched)).unwrap();
        assert!(matches!(&delivery, Delivery::Unmatched(text) if text.contains("up to 3")), "{delivery:?}");
        assert_eq!(fake.seen().len(), 1, "no write: the count is not reset to 0");
        let fake = Fake::with(r#"{"id":1,"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":12}}"#);
        tracker(&fake).deliver(&event(episode(12), TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=watching&num_watched_episodes=11");
    }

    #[test]
    fn a_missing_mal_id_comes_from_arm() {
        let fake = Fake { arm: Some(r#"{"anilist":1,"myanimelist":777,"kitsu":42}"#), ..Fake::with(NO_ENTRY) };
        let mut event = event(episode(1), TrackedWatch::Watched);
        event.title = title(None, Some(42));
        tracker(&fake).deliver(&event).unwrap();
        let seen = fake.seen();
        assert!(seen[0].starts_with("ARM ") && seen[0].contains("kitsu"), "{seen:?}");
        assert!(seen[1].contains("/anime/777?"), "{seen:?}");
        assert!(seen[2].starts_with("PUT /v2/anime/777/"), "{seen:?}");
    }

    #[test]
    fn an_unknown_anime_is_unmatched_and_an_arm_outage_is_retried() {
        let fake = Fake { arm: Some("null"), ..Fake::with(NO_ENTRY) };
        let mut unknown = event(episode(1), TrackedWatch::Watched);
        unknown.title = title(None, Some(42));
        assert!(matches!(tracker(&fake).deliver(&unknown).unwrap(), Delivery::Unmatched(_)));
        let down = Fake::with(NO_ENTRY);
        assert!(matches!(tracker(&down).deliver(&unknown).unwrap(), Delivery::Retry { .. }));
        let mut none = unknown.clone();
        none.title.anime = None;
        let not_theirs = Delivery::Unmatched(NOT_THEIRS.into());
        assert_eq!(tracker(&down).deliver(&none).unwrap(), not_theirs);
        for list in ["watchlist", "favourites"] {
            let change = ListChange { title: none.title.clone(), list: list.into(), member: true };
            assert_eq!(tracker(&down).sync_list(&change).unwrap(), not_theirs);
        }
    }

    #[test]
    fn a_rejected_token_asks_to_sign_in_and_throttling_is_retried() {
        let fake = Fake { read_status: Some(401), ..Fake::with(NO_ENTRY) };
        let error = tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap_err().to_string();
        assert!(error.contains("sign in to MyAnimeList again"), "the event stays owed: {error}");
        for status in [403, 429, 503] {
            let fake = Fake { write_status: status, ..Fake::with(NO_ENTRY) };
            let delivery = tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap();
            assert!(matches!(delivery, Delivery::Retry { .. }), "{status}: {delivery:?}");
        }
        let fake = Fake { read_status: Some(404), ..Fake::with("{}") };
        assert!(matches!(tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap(), Delivery::Unmatched(_)));
    }

    /// A transport that cannot do the call at all is the network, not a verdict.
    #[test]
    fn a_transport_error_is_retried() {
        struct Down;
        impl Transport for Down {
            fn get(&self, _: &Url) -> Result<Vec<u8>> {
                anyhow::bail!("down")
            }
            fn post_json(&self, _: &Url, _: &serde_json::Value) -> Result<Vec<u8>> {
                anyhow::bail!("down")
            }
        }
        let delivery = MalTracker::new(&Down, "t").with_gap(Duration::ZERO).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap();
        assert!(matches!(delivery, Delivery::Retry { .. }));
    }

    fn change(list: &str, member: bool) -> ListChange {
        ListChange { title: title(Some(52991), None), list: list.into(), member }
    }

    #[test]
    fn the_watchlist_plans_only_what_is_not_listed_and_unplans_only_a_plan() {
        let fake = Fake::with(NO_ENTRY);
        tracker(&fake).sync_list(&change("watchlist", true)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status status=plan_to_watch");
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).sync_list(&change("watchlist", true)).unwrap();
        assert_eq!(fake.seen().len(), 1, "a watched entry is not demoted");
        let fake = Fake::with(PLANNED);
        tracker(&fake).sync_list(&change("watchlist", false)).unwrap();
        assert_eq!(fake.seen()[1], "DELETE /v2/anime/52991/my_list_status");
        let fake = Fake::with(WATCHING_3_OF_12);
        tracker(&fake).sync_list(&change("watchlist", false)).unwrap();
        assert_eq!(fake.seen().len(), 1, "a started entry is not deleted");
        let fake = Fake::with(NO_ENTRY);
        assert!(matches!(tracker(&fake).sync_list(&change("favourites", true)).unwrap(), Delivery::Unmatched(_)));
        assert!(fake.seen().is_empty());
    }

    #[test]
    fn it_names_itself() {
        let fake = Fake::default();
        assert_eq!((tracker(&fake).id(), tracker(&fake).name()), ("mal", "MyAnimeList"));
    }

    #[test]
    fn a_completed_or_rewatched_entry_never_goes_back_to_watching() {
        const DONE: &str = r#"{"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":0}}"#;
        const AGAIN: &str = r#"{"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":0,"is_rewatching":true}}"#;
        let fake = Fake::with(DONE);
        assert_eq!(tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap(), Delivery::Delivered);
        assert_eq!(fake.seen().len(), 1, "only the read: {:?}", fake.seen());

        let fake = Fake::with(AGAIN);
        tracker(&fake).deliver(&event(episode(1), TrackedWatch::Watched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status num_watched_episodes=1");

        let fake =
            Fake::with(r#"{"num_episodes":12,"my_list_status":{"status":"completed","num_episodes_watched":3,"is_rewatching":true}}"#);
        tracker(&fake).deliver(&event(episode(3), TrackedWatch::Unwatched)).unwrap();
        assert_eq!(fake.seen()[1], "PUT /v2/anime/52991/my_list_status num_watched_episodes=2");

        for entry in [DONE, AGAIN] {
            for member in [true, false] {
                let fake = Fake::with(entry);
                tracker(&fake).sync_list(&change("watchlist", member)).unwrap();
                assert_eq!(fake.seen().len(), 1, "planning leaves it: {:?}", fake.seen());
            }
        }
    }
}
