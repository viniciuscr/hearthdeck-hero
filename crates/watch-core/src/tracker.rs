//! The port a **tracker** implements: a service that keeps a person's watch
//! history in step (Simkl today).
//!
//! A tracker is not a media provider: it plays nothing, it owns no titles, and it
//! is never on the way of a playback. The facade queues what happened in the
//! local outbox and hands it one event at a time, whenever the network is there.
//! That is what makes the local record the truth and the tracker a follower of it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Result;

/// What an event is about. The IMDb id is the identity Watch resolves titles by
/// (and the one every tracker here accepts); the name and year are the fallback
/// for a title whose id a tracker cannot match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackedTitle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb: Option<String>,
    /// `movie` or `series`.
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<String>,
    /// The anime databases' ids, for a title known there (an episode of
    /// `kitsu:12` played from the Anime tab): what an anime tracker (AniList,
    /// MyAnimeList, Simkl's anime path) matches by. Its episode is the view's
    /// `number`, counted within that entry, which is how those trackers count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anime: Option<AnimeIds>,
}

/// One anime's ids in the anime databases. Any of them may be missing; one is
/// enough for a tracker that knows that database.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimeIds {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kitsu: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anilist: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mal: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anidb: Option<u64>,
}

impl AnimeIds {
    /// The ids a title or video id names by its prefix: `kitsu:12`,
    /// `kitsu:12:5` (an episode), `anilist:21`, `mal:21`, `anidb:69`. Anything
    /// else (an IMDb id, a provider's own id) names none.
    pub fn of_id(id: &str) -> Option<Self> {
        let mut parts = id.trim().split(':');
        let (space, number) = (parts.next()?, parts.next()?.parse::<u64>().ok()?);
        let mut ids = Self::default();
        match space {
            "kitsu" => ids.kitsu = Some(number),
            "anilist" => ids.anilist = Some(number),
            "mal" => ids.mal = Some(number),
            "anidb" => ids.anidb = Some(number),
            _ => return None,
        }
        Some(ids)
    }

    /// The episode an anime video id names (`kitsu:12:5` → 5), counted within
    /// that entry.
    pub fn episode_of(video: &str) -> Option<u32> {
        let mut parts = video.trim().split(':');
        let space = parts.next()?;
        if !matches!(space, "kitsu" | "anilist" | "mal" | "anidb") {
            return None;
        }
        parts.next()?;
        parts.next()?.parse().ok()
    }

    /// Whether no database is named.
    pub fn is_empty(&self) -> bool {
        self.kitsu.is_none() && self.anilist.is_none() && self.mal.is_none() && self.anidb.is_none()
    }

    /// Whether both name the same anime in one database at least. Two services
    /// rarely report the same set (AniList knows the MAL id, Kitsu's tab only its
    /// own), so equal sets would miss the same title seen from two sides.
    pub fn shares(&self, other: &Self) -> bool {
        let same = |a: Option<u64>, b: Option<u64>| a.is_some() && a == b;
        same(self.anilist, other.anilist) || same(self.kitsu, other.kitsu) || same(self.mal, other.mal) || same(self.anidb, other.anidb)
    }

    /// Whether both name one database with different ids: two different anime,
    /// whatever their names say (a 1999 series and its 2011 remake share one).
    pub fn conflicts(&self, other: &Self) -> bool {
        let differ = |a: Option<u64>, b: Option<u64>| matches!((a, b), (Some(a), Some(b)) if a != b);
        differ(self.anilist, other.anilist)
            || differ(self.kitsu, other.kitsu)
            || differ(self.mal, other.mal)
            || differ(self.anidb, other.anidb)
    }

    /// Fills the ids this one lacks from `other`.
    pub fn fill(&mut self, other: &Self) {
        self.kitsu = self.kitsu.or(other.kitsu);
        self.anilist = self.anilist.or(other.anilist);
        self.mal = self.mal.or(other.mal);
        self.anidb = self.anidb.or(other.anidb);
    }
}

/// Which part of a title the event is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "view")]
pub enum TrackedView {
    Movie,
    Episode { season: u32, number: u32 },
}

/// What happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase", tag = "watch")]
pub enum TrackedWatch {
    /// Finished: the tracker's history gets a watch event, stamped with
    /// [`TrackEvent::at`].
    Watched,
    /// Started, not finished: only a tracker with a place for a resume position
    /// (Simkl's paused playback) has anything to do with it.
    InProgress { position_ms: u64, duration_ms: u64 },
    /// The person un-marked it: whatever the tracker recorded goes away.
    Unwatched,
    /// The person took the title off Continue watching: a tracker that files titles
    /// as "watching" stops doing so, and one that keeps a position forgets it. What
    /// was watched stays. About the whole title; the view says where it was left.
    SetAside,
}

/// One thing that happened, as the outbox keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackEvent {
    /// Assigned by the outbox; used to tell one attempt from the next.
    pub seq: u64,
    /// When it happened (the session's end, the click), which is the timestamp a
    /// tracker records with the event — not when it was delivered.
    pub at: DateTime<Utc>,
    pub title: TrackedTitle,
    pub view: TrackedView,
    pub watch: TrackedWatch,
}

impl TrackedTitle {
    /// Whether this names the same title as `imdb`/`title` — the identity rule
    /// [`TrackEvent::same_target`] uses, exposed for callers holding only a
    /// record (the pushed log, an import).
    pub fn is(&self, imdb: Option<&str>, title: &str) -> bool {
        match (&self.imdb, imdb) {
            (Some(one), Some(two)) => one == two,
            _ => self.title == title,
        }
    }
}

impl TrackEvent {
    /// The [`TrackEvent::at`] of a watch nobody dated: how Simkl writes "I don't
    /// remember when".
    pub fn no_date() -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + chrono::Duration::seconds(1)
    }

    /// The day it happened on this machine's calendar, for a service that keeps
    /// days; `None` when nobody knows.
    pub fn day(&self) -> Option<chrono::NaiveDate> {
        (self.at > Self::no_date()).then(|| self.at.with_timezone(&chrono::Local).date_naive())
    }

    /// Whether `other` describes the same thing: the same title, the same episode
    /// (or the same film). The outbox folds those into the newest, so a
    /// half-watched event never survives a later finished one.
    ///
    /// The identity is the IMDb id when both have one, and the name otherwise —
    /// a title without an id is still one title.
    pub fn same_target(&self, other: &Self) -> bool {
        if self.title.kind != other.title.kind || self.view != other.view {
            return false;
        }
        match (&self.title.imdb, &other.title.imdb) {
            (Some(one), Some(two)) => one == two,
            _ => match (&self.title.anime, &other.title.anime) {
                (Some(one), Some(two)) if one.shares(two) => true,
                (Some(one), Some(two)) if one.conflicts(two) => false,
                _ => self.title.title == other.title.title,
            },
        }
    }
}

/// One list membership change to deliver: a title entering or leaving a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListChange {
    pub title: TrackedTitle,
    /// The list kind: `watchlist`, `favourites`.
    pub list: String,
    /// `true` to add, `false` to remove.
    pub member: bool,
}

/// The [`Delivery::Unmatched`] reason of a title that is simply not this tracker's
/// (an ordinary film, sent to an anime tracker): settled like any refusal, and not
/// worth a notice.
pub const NOT_THEIRS: &str = "not a title this tracker keeps";

/// How one delivery went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivery {
    /// The tracker has it.
    Delivered,
    /// The tracker does not know this title, or refuses this kind of write:
    /// asking again cannot help. The message is shown, never retried.
    Unmatched(String),
    /// Temporary (a network fault, a 429, a 5xx): the outbox keeps it and asks
    /// again later. `after` is the wait the provider named (`Retry-After`), when
    /// it named one: a daily quota resets on its own clock, not on our ladder.
    Retry { reason: String, after: Option<chrono::Duration> },
}

/// A service that keeps a person's watch history in step.
pub trait WatchTracker: Send + Sync {
    /// The value the outbox and the credentials name it by (`simkl`).
    fn id(&self) -> &'static str;
    /// How an error or a log line calls it.
    fn name(&self) -> &'static str;
    /// Delivers one event. Blocking: the facade calls it off the UI thread.
    fn deliver(&self, event: &TrackEvent) -> Result<Delivery>;

    /// Delivers an un-mark of a film that is on the person's watchlist here. A
    /// tracker whose un-mark takes the whole entry away (Simkl) puts it back to
    /// "plan to watch" instead; one that keeps the entry has nothing to add.
    fn unwatch_planned(&self, event: &TrackEvent) -> Result<Delivery> {
        self.deliver(event)
    }

    /// The least time between two writes this service accepts.
    fn pace(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// Delivers one list membership change. A tracker that keeps no lists — or
    /// not that kind of list — answers [`Delivery::Unmatched`] instead of
    /// pretending, so the caller can say so once and move on.
    fn sync_list(&self, change: &ListChange) -> Result<Delivery> {
        let _ = change;
        Ok(Delivery::Unmatched("this tracker keeps no lists".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(imdb: Option<&str>, name: &str, view: TrackedView, watch: TrackedWatch) -> TrackEvent {
        TrackEvent {
            seq: 1,
            at: Utc::now(),
            title: TrackedTitle {
                imdb: imdb.map(str::to_owned),
                kind: "series".into(),
                title: name.into(),
                year: Some("2011".into()),
                anime: None,
            },
            view,
            watch,
        }
    }

    #[test]
    fn anime_ids_match_on_one_shared_database() {
        let anilist = AnimeIds { anilist: Some(21), mal: Some(21), ..AnimeIds::default() };
        let kitsu_view = AnimeIds { kitsu: Some(12), mal: Some(21), ..AnimeIds::default() };
        assert!(anilist.shares(&kitsu_view), "the MAL id is the bridge");
        assert!(!anilist.shares(&AnimeIds { kitsu: Some(12), ..AnimeIds::default() }), "nothing in common");
        assert!(!AnimeIds::default().shares(&AnimeIds::default()), "empty sets name nothing");
        assert!(AnimeIds { anilist: Some(1), ..AnimeIds::default() }.conflicts(&AnimeIds { anilist: Some(2), ..AnimeIds::default() }));
        assert!(!anilist.conflicts(&AnimeIds { kitsu: Some(12), ..AnimeIds::default() }), "different databases do not conflict");
    }

    #[test]
    fn the_same_target_is_the_same_title_and_episode() {
        let first = event(Some("tt1"), "A Show", TrackedView::Episode { season: 1, number: 2 }, TrackedWatch::Watched);
        let same = event(
            Some("tt1"),
            "Renamed",
            TrackedView::Episode { season: 1, number: 2 },
            TrackedWatch::InProgress { position_ms: 1, duration_ms: 2 },
        );
        assert!(first.same_target(&same), "the id identifies the title, the name does not");
        assert!(!first.same_target(&event(Some("tt1"), "A Show", TrackedView::Episode { season: 1, number: 3 }, TrackedWatch::Watched)));
        assert!(!first.same_target(&event(Some("tt2"), "A Show", TrackedView::Episode { season: 1, number: 2 }, TrackedWatch::Watched)));
    }

    #[test]
    fn a_title_without_an_id_is_identified_by_its_name() {
        let first = event(None, "A Film", TrackedView::Movie, TrackedWatch::Watched);
        assert!(first.same_target(&event(None, "A Film", TrackedView::Movie, TrackedWatch::Unwatched)));
        assert!(!first.same_target(&event(None, "Another Film", TrackedView::Movie, TrackedWatch::Watched)));
        // When only one side carries an id the name decides: the same library
        // record either has one or not, so folding by name loses nothing.
        assert!(first.same_target(&event(Some("tt1"), "A Film", TrackedView::Movie, TrackedWatch::Watched)));
    }
}

#[cfg(test)]
mod anime_tests {
    use super::*;

    #[test]
    fn an_anime_id_names_its_database_and_an_episode_its_number() {
        assert_eq!(AnimeIds::of_id("kitsu:12").unwrap().kitsu, Some(12));
        assert_eq!(AnimeIds::of_id("kitsu:12:5").unwrap().kitsu, Some(12));
        assert_eq!(AnimeIds::of_id("anilist:21").unwrap().anilist, Some(21));
        assert_eq!(AnimeIds::of_id("mal:21").unwrap().mal, Some(21));
        assert!(AnimeIds::of_id("tt0388629").is_none());
        assert!(AnimeIds::of_id("tt0388629:1:2").is_none());
        assert!(AnimeIds::of_id("kitsu:abc").is_none());
        assert_eq!(AnimeIds::episode_of("kitsu:12:5"), Some(5));
        assert_eq!(AnimeIds::episode_of("kitsu:12"), None);
        assert_eq!(AnimeIds::episode_of("tt1:1:2"), None);
    }

    #[test]
    fn an_old_record_without_anime_ids_still_reads() {
        let title: TrackedTitle = serde_json::from_str(r#"{"imdb":"tt1","kind":"movie","title":"A Film"}"#).unwrap();
        assert_eq!(title.anime, None);
        let written = serde_json::to_string(&title).unwrap();
        assert!(!written.contains("anime"), "{written}");
    }
}
