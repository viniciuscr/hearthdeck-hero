//! AniList as a **tracker**: the person's progress, on their AniList list.
//!
//! Progress is a count of episodes within one AniList entry (`progress`), which
//! is exactly how the app counts an anime episode, so a watched episode N is a
//! `SaveMediaListEntry(progress: N)`. The entry is found by its AniList id, else
//! by its MyAnimeList id (`Media(idMal:)`), else by what ARM maps the Kitsu or
//! AniDB id to; a title with none of those is `Unmatched`, never guessed by name.
//!
//! What AniList cannot keep is said, not faked: it has no resume positions, so an
//! in-progress event is `Unmatched`. A dead token is `Unmatched` too, with the
//! words that tell the person what to do; a 429, a 5xx or a network fault is a
//! `Retry`, carrying the wait AniList named.

use anyhow::Result;
use chrono::Datelike;
use serde::Deserialize;
use serde_json::json;

use heronite_watch_animeids::resolve;
use heronite_watch_core::http::Transport;
use heronite_watch_core::tracker::{Delivery, ListChange, TrackEvent, TrackedTitle, TrackedView, TrackedWatch, WatchTracker, NOT_THEIRS};

use crate::client::{graphql, refused, Refused};

/// The one selection a lookup asks: the media, and this account's entry for it
/// (which needs the token; without one it is `null`).
const LOOKUP_FIELDS: &str = "id episodes format mediaListEntry{id status progress}";

const SAVE: &str = "mutation($id:Int,$status:MediaListStatus,$progress:Int){\
SaveMediaListEntry(mediaId:$id,status:$status,progress:$progress){id status progress}}";
/// The same, for an entry this write finishes, with the day it was finished.
const FINISH: &str = "mutation($id:Int,$status:MediaListStatus,$progress:Int,$day:FuzzyDateInput){\
SaveMediaListEntry(mediaId:$id,status:$status,progress:$progress,completedAt:$day){id status progress}}";
const DELETE: &str = "mutation($id:Int){DeleteMediaListEntry(id:$id){deleted}}";

/// AniList as a tracker, over one signed-in account.
pub struct AnilistTracker<'a> {
    http: &'a dyn Transport,
    token: String,
}

impl<'a> AnilistTracker<'a> {
    pub fn new(http: &'a dyn Transport, token: &str) -> Self {
        Self { http, token: token.to_owned() }
    }
}

impl WatchTracker for AnilistTracker<'_> {
    fn id(&self) -> &'static str {
        crate::PROVIDER
    }

    fn name(&self) -> &'static str {
        "AniList"
    }

    fn deliver(&self, event: &TrackEvent) -> Result<Delivery> {
        settle(self.event(event))
    }

    fn sync_list(&self, change: &ListChange) -> Result<Delivery> {
        settle(self.list(change))
    }
}

/// The media AniList found, and this account's entry on it.
#[derive(Debug, Deserialize)]
struct Found {
    id: u64,
    #[serde(default)]
    episodes: Option<u32>,
    #[serde(default, rename = "mediaListEntry")]
    entry: Option<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: u64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    progress: u32,
}

/// What a write does to the list.
enum Write<'a> {
    Save { status: &'a str, progress: u32 },
    Nothing,
}

impl AnilistTracker<'_> {
    fn event(&self, event: &TrackEvent) -> Result<Delivery> {
        let (view, watch) = (&event.view, &event.watch);
        if !is_anime(&event.title) {
            return Ok(unknown(&event.title));
        }
        if matches!(watch, TrackedWatch::InProgress { .. }) {
            // Before any request: nothing to look up for a thing AniList cannot keep.
            return Ok(Delivery::Unmatched("AniList keeps no positions".into()));
        }
        let Some(found) = self.find(&event.title)? else { return Ok(unknown(&event.title)) };
        let number = match view {
            TrackedView::Episode { number, .. } => *number,
            TrackedView::Movie => 1,
        };
        let entry = found.entry.as_ref();
        let write = match (watch, view) {
            // Off the "watching" list, the count kept. A rewatch given up is a
            // finished show again.
            (TrackedWatch::SetAside, _) => match entry {
                Some(entry) if entry.status == "CURRENT" => Write::Save { status: "PAUSED", progress: entry.progress },
                Some(entry) if entry.status == "REPEATING" => {
                    Write::Save { status: "COMPLETED", progress: found.episodes.unwrap_or(entry.progress) }
                }
                _ => Write::Nothing,
            },
            // Finished there already: its date is the person's.
            (TrackedWatch::Watched, TrackedView::Movie) if entry.is_some_and(|entry| entry.status == "COMPLETED") => Write::Nothing,
            (TrackedWatch::Watched, TrackedView::Movie) => Write::Save { status: "COMPLETED", progress: 1 },
            // Counted differently there (a show listed as one long season): a guess
            // would mark another season's episodes.
            (TrackedWatch::Watched, TrackedView::Episode { .. }) if found.episodes.is_some_and(|total| total > 0 && number > total) => {
                return Ok(Delivery::Unmatched(format!("AniList's entry has no episode {number}")));
            }
            (TrackedWatch::Watched, TrackedView::Episode { .. }) => {
                // A watch never moves progress backwards: replaying episode 3
                // of a show at episode 10 leaves the list alone — whatever the
                // status, so a paused or dropped entry keeps the count it has.
                // A completed entry is all watched even when it counts 0, and a
                // rewatch stays a rewatch: neither becomes "watching".
                let ahead = entry.is_some_and(|entry| entry.progress >= number || entry.status == "COMPLETED");
                if ahead {
                    Write::Nothing
                } else {
                    let done = found.episodes.is_some_and(|total| total > 0 && number >= total);
                    let rewatch = entry.is_some_and(|entry| entry.status == "REPEATING");
                    let status = match (done, rewatch) {
                        (true, _) => "COMPLETED",
                        (false, true) => "REPEATING",
                        (false, false) => "CURRENT",
                    };
                    Write::Save { status, progress: number }
                }
            }
            // Un-watching a film puts a completed entry back to planning rather
            // than deleting it: the entry is also the person's score, notes and
            // dates, none of which an un-mark is about. Any other status was not
            // set by watching it, so it stays.
            (TrackedWatch::Unwatched, TrackedView::Movie) => match entry {
                Some(entry) if entry.status == "COMPLETED" => Write::Save { status: "PLANNING", progress: 0 },
                _ => Write::Nothing,
            },
            // Progress is a count, not a set: only the **latest** counted episode
            // can be taken back (to the one before it). Un-marking an earlier one
            // would have to lower the count past episodes still watched, so it is
            // said and left; asking again could not change that.
            (TrackedWatch::Unwatched, TrackedView::Episode { .. }) => match entry {
                Some(entry) if entry.progress == number => {
                    let status = if entry.status == "COMPLETED" { "CURRENT" } else { entry.status.as_str() };
                    Write::Save { status: if status.is_empty() { "CURRENT" } else { status }, progress: number - 1 }
                }
                Some(entry) if entry.progress > number => {
                    return Ok(Delivery::Unmatched(format!(
                        "AniList counts progress, not episodes: episode {number} stays counted while you have watched up to {}",
                        entry.progress
                    )));
                }
                _ => Write::Nothing,
            },
            (TrackedWatch::InProgress { .. }, _) => unreachable!("answered above"),
        };
        // A rewatch that ends keeps the day it was first finished.
        let rewatch = entry.is_some_and(|entry| entry.status == "REPEATING");
        match (write, event.day()) {
            (Write::Save { status: "COMPLETED", progress }, Some(day)) if *watch == TrackedWatch::Watched && !rewatch => {
                let day = json!({ "year": day.year(), "month": day.month(), "day": day.day() });
                let variables = json!({ "id": found.id, "status": "COMPLETED", "progress": progress, "day": day });
                graphql(self.http, Some(&self.token), FINISH, &variables)?;
                Ok(Delivery::Delivered)
            }
            (write, _) => self.apply(found.id, write),
        }
    }

    fn list(&self, change: &ListChange) -> Result<Delivery> {
        if !is_anime(&change.title) {
            return Ok(unknown(&change.title));
        }
        if change.list != "watchlist" {
            return Ok(Delivery::Unmatched("AniList keeps only a watchlist (its Planning list)".into()));
        }
        let Some(found) = self.find(&change.title)? else { return Ok(unknown(&change.title)) };
        match (&found.entry, change.member) {
            // Whatever the person already has on it (watching, finished) is more
            // than "planning": never downgrade it.
            (Some(_), true) | (None, false) => Ok(Delivery::Delivered),
            (None, true) => self.apply(found.id, Write::Save { status: "PLANNING", progress: 0 }),
            (Some(entry), false) if entry.status == "PLANNING" => self.delete(entry.id),
            // Started or finished: leaving the watchlist is not deleting progress.
            (Some(_), false) => Ok(Delivery::Delivered),
        }
    }

    fn apply(&self, media: u64, write: Write<'_>) -> Result<Delivery> {
        let Write::Save { status, progress } = write else { return Ok(Delivery::Delivered) };
        graphql(self.http, Some(&self.token), SAVE, &json!({ "id": media, "status": status, "progress": progress }))?;
        Ok(Delivery::Delivered)
    }

    fn delete(&self, entry: u64) -> Result<Delivery> {
        graphql(self.http, Some(&self.token), DELETE, &json!({ "id": entry }))?;
        Ok(Delivery::Delivered)
    }

    /// The media for a title and this account's entry on it. `None` when the
    /// title names no anime database, or none of them maps to an AniList media.
    fn find(&self, title: &TrackedTitle) -> Result<Option<Found>> {
        let Some(known) = title.anime.as_ref().filter(|ids| !ids.is_empty()) else { return Ok(None) };
        if let Some(id) = known.anilist {
            if let Some(found) = self.lookup("id", id)? {
                return Ok(Some(found));
            }
        }
        if let Some(mal) = known.mal {
            if let Some(found) = self.lookup("idMal", mal)? {
                return Ok(Some(found));
            }
        }
        if known.anilist.is_none() {
            // ARM maps the other databases' ids (and a MyAnimeList id AniList did
            // not know) to AniList's.
            let mapped = resolve(self.http, known)?;
            if let Some(id) = mapped.and_then(|mapping| mapping.anime.anilist) {
                return self.lookup("id", id);
            }
        }
        Ok(None)
    }

    /// `Media(<by>: id)` with this account's entry; `None` when AniList has no such
    /// media (a 404).
    fn lookup(&self, by: &str, id: u64) -> Result<Option<Found>> {
        let query = format!("query($id:Int){{Media({by}:$id,type:ANIME){{{LOOKUP_FIELDS}}}}}");
        let data = match graphql(self.http, Some(&self.token), &query, &json!({ "id": id })) {
            Ok(data) => data,
            Err(error) if matches!(refused(&error), Some(Refused::Query { status: 404, .. })) => return Ok(None),
            Err(error) => return Err(error),
        };
        match data.get("Media") {
            Some(media) if !media.is_null() => Ok(Some(serde_json::from_value(media.clone())?)),
            _ => Ok(None),
        }
    }
}

/// Whether the title names an anime database: anything else is not AniList's.
fn is_anime(title: &TrackedTitle) -> bool {
    title.anime.as_ref().is_some_and(|ids| !ids.is_empty())
}

fn unknown(title: &TrackedTitle) -> Delivery {
    Delivery::Unmatched(if is_anime(title) { "AniList does not know this anime".into() } else { NOT_THEIRS.into() })
}

/// What a failed call means for the outbox: a refusal of the request will not fix
/// itself, and everything else is worth another go. A dead token is an `Err`: it is
/// about the account, not the title, so the outbox keeps what it owes until the
/// person signs in again.
fn settle(result: Result<Delivery>) -> Result<Delivery> {
    let error = match result {
        Ok(delivery) => return Ok(delivery),
        Err(error) => error,
    };
    Ok(match refused(&error) {
        Some(Refused::Unauthorized) => return Err(error),
        Some(Refused::RateLimited { after }) => Delivery::Retry { reason: "AniList is rate limiting requests".into(), after: *after },
        Some(Refused::Server(status)) => Delivery::Retry { reason: format!("AniList answered HTTP {status}"), after: None },
        Some(Refused::Query { message, .. }) => Delivery::Unmatched(format!("AniList refused the write: {message}")),
        // The network, or ARM: not the title's fault.
        None => Delivery::Retry { reason: format!("{error:#}"), after: None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::fake::{Fake, Reply};
    use chrono::Utc;
    use heronite_watch_core::tracker::AnimeIds;

    const NO_MEDIA: &str = r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#;
    const SAVED: &str = r#"{"data":{"SaveMediaListEntry":{"id":7,"status":"CURRENT","progress":3}}}"#;

    fn found(episodes: Option<u32>, entry: Option<(&str, u32)>) -> Reply {
        let episodes = episodes.map_or("null".to_owned(), |count| count.to_string());
        let entry =
            entry.map_or("null".to_owned(), |(status, progress)| format!(r#"{{"id":99,"status":"{status}","progress":{progress}}}"#));
        Reply::ok(&format!(r#"{{"data":{{"Media":{{"id":21,"episodes":{episodes},"format":"TV","mediaListEntry":{entry}}}}}}}"#))
    }

    fn title(anime: Option<AnimeIds>) -> TrackedTitle {
        TrackedTitle { imdb: None, kind: "series".into(), title: "One Piece".into(), year: None, anime }
    }

    fn anilist(id: u64) -> Option<AnimeIds> {
        Some(AnimeIds { anilist: Some(id), ..AnimeIds::default() })
    }

    fn event(anime: Option<AnimeIds>, view: TrackedView, watch: TrackedWatch) -> TrackEvent {
        TrackEvent { seq: 1, at: Utc::now(), title: title(anime), view, watch }
    }

    fn episode(number: u32) -> TrackedView {
        TrackedView::Episode { season: 1, number }
    }

    fn deliver(fake: &Fake, event: &TrackEvent) -> Delivery {
        AnilistTracker::new(fake, "tok").deliver(event).unwrap()
    }

    #[test]
    fn a_watched_episode_is_progress_and_current() {
        let fake = Fake::new(vec![found(Some(24), None), Reply::ok(SAVED)]);
        let delivered = deliver(&fake, &event(anilist(21), episode(3), TrackedWatch::Watched));
        assert_eq!(delivered, Delivery::Delivered);
        assert_eq!(fake.variables(0), json!({"id": 21}));
        assert!(fake.query(0).contains("Media(id:$id,type:ANIME)"));
        assert!(fake.query(1).contains("SaveMediaListEntry"));
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "CURRENT", "progress": 3}));
        assert!(fake.tokens.lock().unwrap().iter().all(|token| token.as_deref() == Some("tok")));
    }

    #[test]
    fn the_last_episode_completes_the_entry_and_an_unknown_count_never_does() {
        let fake = Fake::new(vec![found(Some(12), None), Reply::ok(SAVED), found(None, None), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), episode(12), TrackedWatch::Watched));
        assert_eq!(fake.variables(1)["status"], "COMPLETED");
        deliver(&fake, &event(anilist(21), episode(1100), TrackedWatch::Watched));
        assert_eq!(fake.variables(3)["status"], "CURRENT");
    }

    #[test]
    fn a_title_set_aside_is_paused_where_it_is() {
        let set = |status: &str| {
            let fake = Fake::new(vec![found(Some(24), Some((status, 5))), Reply::ok(SAVED)]);
            assert_eq!(deliver(&fake, &event(anilist(21), episode(6), TrackedWatch::SetAside)), Delivery::Delivered);
            (fake.requests() == 2).then(|| fake.variables(1))
        };
        assert_eq!(set("CURRENT"), Some(json!({"id": 21, "status": "PAUSED", "progress": 5})));
        assert_eq!(set("REPEATING"), Some(json!({"id": 21, "status": "COMPLETED", "progress": 24})));
        for left in ["COMPLETED", "PLANNING", "DROPPED", "PAUSED"] {
            assert_eq!(set(left), None, "{left} is not being watched");
        }
    }

    #[test]
    fn a_watch_does_not_move_progress_backwards() {
        let fake = Fake::new(vec![found(Some(24), Some(("CURRENT", 10)))]);
        assert_eq!(deliver(&fake, &event(anilist(21), episode(3), TrackedWatch::Watched)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "only the lookup");
    }

    #[test]
    fn a_watch_never_lowers_a_paused_or_dropped_entry() {
        for status in ["PAUSED", "DROPPED", "PLANNING"] {
            let fake = Fake::new(vec![found(Some(24), Some((status, 10)))]);
            assert_eq!(deliver(&fake, &event(anilist(21), episode(3), TrackedWatch::Watched)), Delivery::Delivered);
            assert_eq!(fake.requests(), 1, "{status}: only the lookup");
        }
    }

    #[test]
    fn unmarking_an_early_episode_leaves_the_count_and_says_so() {
        let fake = Fake::new(vec![found(Some(24), Some(("COMPLETED", 24)))]);
        let delivered = deliver(&fake, &event(anilist(21), episode(1), TrackedWatch::Unwatched));
        assert!(matches!(&delivered, Delivery::Unmatched(text) if text.contains("up to 24")), "{delivered:?}");
        assert_eq!(fake.requests(), 1, "no write: the count is not reset to 0");

        // The latest episode of a finished entry steps back, and a paused
        // entry stays paused.
        let fake = Fake::new(vec![found(Some(24), Some(("COMPLETED", 24))), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), episode(24), TrackedWatch::Unwatched));
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "CURRENT", "progress": 23}));
        let fake = Fake::new(vec![found(Some(24), Some(("PAUSED", 5))), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), episode(5), TrackedWatch::Unwatched));
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "PAUSED", "progress": 4}));
    }

    #[test]
    fn a_watched_film_is_completed_with_progress_one() {
        let fake = Fake::new(vec![found(Some(1), None), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), TrackedView::Movie, TrackedWatch::Watched));
        let today = Utc::now().with_timezone(&chrono::Local).date_naive();
        let day = json!({"year": today.year(), "month": today.month(), "day": today.day()});
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "COMPLETED", "progress": 1, "day": day}));
        assert!(fake.query(1).contains("completedAt:$day"));
    }

    #[test]
    fn an_unwatched_episode_steps_progress_back_and_a_film_goes_back_to_planning() {
        let fake = Fake::new(vec![found(Some(24), Some(("CURRENT", 5))), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), episode(5), TrackedWatch::Unwatched));
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "CURRENT", "progress": 4}));

        let fake = Fake::new(vec![found(Some(1), Some(("COMPLETED", 1))), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), TrackedView::Movie, TrackedWatch::Unwatched));
        assert!(fake.query(1).contains("SaveMediaListEntry"), "the entry (score, notes) is not deleted");
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "PLANNING", "progress": 0}));

        let fake = Fake::new(vec![found(Some(1), Some(("DROPPED", 0)))]);
        assert_eq!(deliver(&fake, &event(anilist(21), TrackedView::Movie, TrackedWatch::Unwatched)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "a status watching did not set is left alone");

        let fake = Fake::new(vec![found(Some(24), None)]);
        assert_eq!(deliver(&fake, &event(anilist(21), episode(5), TrackedWatch::Unwatched)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "nothing to take back from a title that is not on the list");
    }

    #[test]
    fn a_position_is_unmatched_without_a_request() {
        let fake = Fake::new(vec![]);
        let half = TrackedWatch::InProgress { position_ms: 1, duration_ms: 2 };
        let delivered = deliver(&fake, &event(anilist(21), episode(1), half));
        assert_eq!(delivered, Delivery::Unmatched("AniList keeps no positions".into()));
        assert_eq!(fake.requests(), 0);
    }

    #[test]
    fn a_title_without_anime_ids_is_not_theirs_and_costs_no_request() {
        let fake = Fake::new(vec![]);
        for anime in [None, Some(AnimeIds::default())] {
            let not_theirs = Delivery::Unmatched(NOT_THEIRS.into());
            let half = TrackedWatch::InProgress { position_ms: 1, duration_ms: 2 };
            for watch in [TrackedWatch::Watched, half] {
                assert_eq!(deliver(&fake, &event(anime.clone(), episode(1), watch)), not_theirs);
            }
            assert_eq!(sync(&fake, &change(anime.clone(), "watchlist", true)), not_theirs);
            assert_eq!(sync(&fake, &change(anime, "favourites", true)), not_theirs);
        }
        assert_eq!(fake.requests(), 0);
    }

    #[test]
    fn a_title_known_only_by_its_mal_id_is_looked_up_by_idmal() {
        let fake = Fake::new(vec![found(Some(24), None), Reply::ok(SAVED)]);
        let mal = Some(AnimeIds { mal: Some(21), ..AnimeIds::default() });
        assert_eq!(deliver(&fake, &event(mal, episode(2), TrackedWatch::Watched)), Delivery::Delivered);
        assert!(fake.query(0).contains("Media(idMal:$id,type:ANIME)"), "{}", fake.query(0));
        assert_eq!(fake.variables(0), json!({"id": 21}));
        assert_eq!(fake.variables(1)["id"], 21, "the write uses AniList's own media id");
    }

    #[test]
    fn a_kitsu_id_goes_through_arm_to_an_anilist_id() {
        let arm = r#"{"anidb":69,"anilist":21,"imdb":"tt0388629","kitsu":12,"myanimelist":21,"themoviedb":37854}"#;
        let fake = Fake::new(vec![found(Some(24), None), Reply::ok(SAVED)]).arm(arm);
        let kitsu = Some(AnimeIds { kitsu: Some(12), ..AnimeIds::default() });
        assert_eq!(deliver(&fake, &event(kitsu, episode(1), TrackedWatch::Watched)), Delivery::Delivered);
        assert!(fake.gets.lock().unwrap()[0].contains("source=kitsu&id=12"));
        assert_eq!(fake.variables(0), json!({"id": 21}));
    }

    #[test]
    fn a_media_anilist_does_not_have_is_unmatched() {
        let fake = Fake::new(vec![Reply::status(404, NO_MEDIA)]);
        let delivered = deliver(&fake, &event(anilist(1), episode(1), TrackedWatch::Watched));
        assert_eq!(delivered, Delivery::Unmatched("AniList does not know this anime".into()));
    }

    #[test]
    fn a_dead_token_says_to_sign_in_again_and_a_429_is_a_retry_with_its_wait() {
        let fake = Fake::new(vec![Reply::status(401, r#"{"errors":[{"message":"Unauthorized.","status":401}]}"#)]);
        let dead = event(anilist(21), episode(1), TrackedWatch::Watched);
        let delivered = AnilistTracker::new(&fake, "tok").deliver(&dead).unwrap_err().to_string();
        assert!(delivered.contains("sign in to AniList again"), "the event stays owed: {delivered}");

        let fake = Fake::new(vec![Reply::status(429, "{}").header("Retry-After", "45")]);
        let delivered = deliver(&fake, &event(anilist(21), episode(1), TrackedWatch::Watched));
        assert_eq!(
            delivered,
            Delivery::Retry { reason: "AniList is rate limiting requests".into(), after: Some(chrono::Duration::seconds(45)) }
        );

        let fake = Fake::new(vec![found(None, None), Reply::status(503, "")]);
        let delivered = deliver(&fake, &event(anilist(21), episode(1), TrackedWatch::Watched));
        assert!(matches!(delivered, Delivery::Retry { after: None, .. }));
    }

    fn change(anime: Option<AnimeIds>, list: &str, member: bool) -> ListChange {
        ListChange { title: title(anime), list: list.into(), member }
    }

    fn sync(fake: &Fake, change: &ListChange) -> Delivery {
        AnilistTracker::new(fake, "tok").sync_list(change).unwrap()
    }

    #[test]
    fn the_watchlist_is_planning_and_never_downgrades_an_entry() {
        let fake = Fake::new(vec![found(Some(12), None), Reply::ok(SAVED)]);
        assert_eq!(sync(&fake, &change(anilist(21), "watchlist", true)), Delivery::Delivered);
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "PLANNING", "progress": 0}));

        let fake = Fake::new(vec![found(Some(12), Some(("CURRENT", 4)))]);
        assert_eq!(sync(&fake, &change(anilist(21), "watchlist", true)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "an entry already there is left alone");
    }

    #[test]
    fn leaving_the_watchlist_deletes_only_a_planning_entry() {
        let fake =
            Fake::new(vec![found(Some(12), Some(("PLANNING", 0))), Reply::ok(r#"{"data":{"DeleteMediaListEntry":{"deleted":true}}}"#)]);
        assert_eq!(sync(&fake, &change(anilist(21), "watchlist", false)), Delivery::Delivered);
        assert_eq!(fake.variables(1), json!({"id": 99}));

        let fake = Fake::new(vec![found(Some(12), Some(("COMPLETED", 12)))]);
        assert_eq!(sync(&fake, &change(anilist(21), "watchlist", false)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "progress is not deleted by leaving the watchlist");
    }

    #[test]
    fn other_lists_are_unmatched_and_the_tracker_names_itself() {
        let fake = Fake::new(vec![]);
        assert!(matches!(sync(&fake, &change(anilist(21), "favourites", true)), Delivery::Unmatched(_)));
        assert_eq!(fake.requests(), 0);
        let tracker = AnilistTracker::new(&fake, "tok");
        assert_eq!((tracker.id(), tracker.name()), ("anilist", "AniList"));
    }

    #[test]
    fn a_completed_or_rewatched_entry_never_goes_back_to_watching() {
        let fake = Fake::new(vec![found(Some(24), Some(("COMPLETED", 0)))]);
        assert_eq!(deliver(&fake, &event(anilist(21), episode(1), TrackedWatch::Watched)), Delivery::Delivered);
        assert_eq!(fake.requests(), 1, "only the lookup");

        let fake = Fake::new(vec![found(Some(24), Some(("REPEATING", 0))), Reply::ok(SAVED)]);
        deliver(&fake, &event(anilist(21), episode(1), TrackedWatch::Watched));
        assert_eq!(fake.variables(1), json!({"id": 21, "status": "REPEATING", "progress": 1}));

        // Planning leaves both as they are.
        for status in ["COMPLETED", "REPEATING"] {
            for member in [true, false] {
                let fake = Fake::new(vec![found(Some(24), Some((status, 0)))]);
                assert_eq!(sync(&fake, &change(anilist(21), "watchlist", member)), Delivery::Delivered);
                assert_eq!(fake.requests(), 1, "{status}");
            }
        }
    }
}
