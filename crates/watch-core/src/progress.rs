//! What a stored record means: the three states the screens, the recap and the
//! trackers agree on.
//!
//! The state is **derived**, never stored: `movies.json` keeps a position, a
//! length and a `finished` flag, and one rule turns those into "not started",
//! "started" or "watched". That is what lets a file written by an older build
//! read correctly here, and it keeps the two callers from drifting apart.

use chrono::{DateTime, Utc};

use crate::types::{EpisodeProgress, MovieProgress, Origin, StandingFact};

/// Reached this share of the length: watched. Stremio's own threshold
/// (`WATCHED_THRESHOLD_COEF`), so a title watched in Stremio is watched here.
pub const FINISHED_PERCENT: u64 = 70;

/// Under a minute is a mis-click or an mpv that never started, not watching.
pub const STARTED_MS: u64 = 60_000;

/// From here on there is nothing left to resume: the next play starts over. It is
/// not [`FINISHED_PERCENT`]: a film stopped at 80 % counts as watched **and** still
/// has its ending to show. Stremio's own threshold (`CREDITS_THRESHOLD_COEF`), past
/// which it clears the position and the title leaves Continue watching.
pub const RESUME_UNTIL_PERCENT: u64 = 90;

/// Whether `position_ms` of `duration_ms` is into the credits: played to its end.
pub fn ended(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && u128::from(position_ms) * 100 >= u128::from(duration_ms) * u128::from(RESUME_UNTIL_PERCENT)
}

/// Whether `position_ms` of `duration_ms` is finished. A length the player never
/// reported (`0`) is not finished: nothing could have reached 70 % of it.
pub fn finished(position_ms: u64, duration_ms: u64) -> bool {
    duration_ms > 0 && u128::from(position_ms) * 100 >= u128::from(duration_ms) * u128::from(FINISHED_PERCENT)
}

/// How far a record got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchedState {
    /// Never played, or played too briefly to count.
    Unwatched,
    /// Played and left part-way: the mark the screens show differently from a
    /// tick, and the state a tracker with a "continue watching" place maps.
    InProgress {
        position_ms: u64,
        duration_ms: u64,
    },
    Watched,
}

impl WatchedState {
    /// The state of a position in a title (or an episode). `finished` wins over
    /// the position: it is what a provider told us.
    pub fn of(position_ms: u64, duration_ms: u64, finished: bool) -> Self {
        if finished {
            return Self::Watched;
        }
        if position_ms < STARTED_MS {
            return Self::Unwatched;
        }
        Self::InProgress { position_ms, duration_ms }
    }

    pub fn is_watched(self) -> bool {
        self == Self::Watched
    }

    pub fn is_started(self) -> bool {
        !matches!(self, Self::Unwatched)
    }

    /// How far in, from 0 to 100. `None` when there is no length to measure
    /// against — a record from a player that reported none.
    pub fn percent(self) -> Option<u8> {
        match self {
            Self::Unwatched => Some(0),
            Self::Watched => Some(100),
            Self::InProgress { position_ms, duration_ms } if duration_ms > 0 => {
                let percent = (u128::from(position_ms) * 100 / u128::from(duration_ms)).min(100) as u8;
                Some(percent.max(1))
            }
            Self::InProgress { .. } => None,
        }
    }

    /// How much is left, when the length is known.
    pub fn remaining_ms(self) -> Option<u64> {
        match self {
            Self::InProgress { position_ms, duration_ms } if duration_ms > position_ms => Some(duration_ms - position_ms),
            _ => None,
        }
    }
}

/// Where one film or one episode stands: what a play resumes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    pub position_ms: u64,
    pub duration_ms: u64,
    /// When it was observed, by the clock of whoever observed it: two devices are
    /// compared by this.
    pub at: DateTime<Utc>,
    pub finished: bool,
    origin: Origin,
}

impl Spot {
    /// The position a play starts from; `None` starts at the beginning.
    pub fn resume_ms(&self) -> Option<u64> {
        if self.position_ms == 0 {
            return None;
        }
        // A tick somebody else gave says the title was watched to its end there;
        // the older position still kept here is not where a rewatch starts. The
        // same goes for a tick with no length to measure the position against.
        let watched_elsewhere = self.origin == Origin::Imported && !finished(self.position_ms, self.duration_ms);
        if self.finished && (watched_elsewhere || self.duration_ms == 0) {
            return None;
        }
        (!ended(self.position_ms, self.duration_ms)).then_some(self.position_ms)
    }

    /// The later of two observations: another device may have watched further.
    pub fn later(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(if b.at > a.at { b } else { a }),
            (a, b) => a.or(b),
        }
    }
}

fn observed_at(origin: Origin, remote: Option<DateTime<Utc>>, updated_at: DateTime<Utc>) -> DateTime<Utc> {
    // An import stamps `updated_at` with the time it ran, not the time of the watch.
    remote.filter(|_| origin == Origin::Imported).unwrap_or(updated_at)
}

impl MovieProgress {
    /// When the record says the title was watched: the service's own date for an
    /// import, which stamps `updated_at` with the time it ran.
    pub fn observed_at(&self) -> DateTime<Utc> {
        observed_at(self.origin, self.remote_updated_at, self.updated_at)
    }

    /// When the title was last watched, as far as this record knows: what another
    /// service's word on it is compared with.
    ///
    /// A series an import made has no date of its own (`updated_at` is when the
    /// import ran), only its episodes' — taken as the record's, an old history
    /// would hide what the account saw since.
    pub fn last_seen(&self) -> DateTime<Utc> {
        let episode = |episode: &EpisodeProgress| observed_at(episode.origin, episode.remote_updated_at, episode.updated_at);
        let played = self.episodes.is_empty() || self.video_id.is_some();
        self.episodes.values().map(episode).chain(played.then(|| self.observed_at())).max().unwrap_or_else(|| self.observed_at())
    }

    /// When something of it was last watched or marked **here**; `None` when all of
    /// it came from an import.
    pub fn last_here(&self) -> Option<DateTime<Utc>> {
        let own = self.origin == Origin::Local && (self.episodes.is_empty() || self.video_id.is_some());
        let episodes = self.episodes.values().filter(|episode| episode.origin == Origin::Local).map(|episode| episode.updated_at);
        episodes.chain(own.then_some(self.updated_at)).max()
    }

    /// The one standing the trackers come down to: the latest change any of them
    /// had, since moving a show on one of them is the person's last word.
    pub fn standing(&self) -> Option<StandingFact> {
        self.standings.values().copied().max_by_key(|fact| fact.since)
    }

    /// Where the film (`video_id` is `None`) or one episode stands in this record.
    ///
    /// An episode answers from its own entry. The title's position belongs to
    /// whatever played last, so it is only used for the episode the pointer names,
    /// and only when that episode has no entry (a provider's record, an old file).
    pub fn spot(&self, video_id: Option<&str>, season: Option<u32>, number: Option<u32>) -> Option<Spot> {
        let own = Spot {
            position_ms: self.position_ms,
            duration_ms: self.duration_ms,
            at: observed_at(self.origin, self.remote_updated_at, self.updated_at),
            finished: self.finished,
            origin: self.origin,
        };
        let pointer = self.video_id.as_deref();
        let Some(video) = video_id else {
            // A film stores its own id as the pointer, or none.
            return pointer.is_none_or(|pointer| pointer == self.id).then_some(own);
        };
        let entry = match (season, number) {
            (Some(season), Some(number)) => self.episode(video, season, number),
            _ => self.episodes.get(video),
        };
        match entry {
            Some(entry) => Some(Spot {
                position_ms: entry.position_ms,
                duration_ms: entry.duration_ms,
                at: observed_at(entry.origin, entry.remote_updated_at, entry.updated_at),
                finished: entry.finished,
                origin: entry.origin,
            }),
            None => (pointer == Some(video)).then_some(own),
        }
    }

    /// The record for one episode: by the provider's own video id **or** by its
    /// season and number.
    ///
    /// Playback keys episodes by the video id it played (`tt1:1:2`); an imported
    /// episode is keyed the way a tracker names it. Both are the same episode, and
    /// a screen asking which one is watched must not care which writer got there
    /// first.
    pub fn episode(&self, video_id: &str, season: u32, number: u32) -> Option<&EpisodeProgress> {
        self.episodes
            .get(video_id)
            .or_else(|| self.episodes.values().find(|episode| episode.season == Some(season) && episode.number == Some(number)))
    }

    /// The film's own state. A series keeps one per episode —
    /// [`MovieProgress::episodes`] — and its standing is [`SeriesStanding`].
    pub fn state(&self) -> WatchedState {
        WatchedState::of(self.position_ms, self.duration_ms, self.finished)
    }

    /// A series' standing from its per-episode records.
    pub fn series_standing(&self) -> SeriesStanding {
        let mut standing = SeriesStanding::default();
        for episode in self.episodes.values() {
            match episode.state() {
                WatchedState::Watched => standing.watched += 1,
                WatchedState::InProgress { .. } => standing.in_progress += 1,
                WatchedState::Unwatched => {}
            }
        }
        standing
    }
}

impl EpisodeProgress {
    pub fn state(&self) -> WatchedState {
        WatchedState::of(self.position_ms, self.duration_ms, self.finished)
    }
}

/// How many episodes of a series are watched, and how many are part-way.
/// A series' total is the source's (`TitleDetails::episodes`), not ours: we only
/// know the episodes something was played for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeriesStanding {
    pub watched: usize,
    pub in_progress: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(position_ms: u64, duration_ms: u64, finished: bool) -> EpisodeProgress {
        EpisodeProgress { position_ms, duration_ms, updated_at: Utc::now(), finished, season: None, number: None, ..Default::default() }
    }

    fn record(position_ms: u64, duration_ms: u64, finished: bool) -> MovieProgress {
        MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms,
            duration_ms,
            updated_at: Utc::now(),
            finished,
            video_id: None,
            imdb: Some("tt1".into()),
            episodes: Default::default(),
            ..Default::default()
        }
    }

    #[test]
    fn a_film_resumes_until_its_credits_even_when_it_counts_as_watched() {
        let resume = |position, done| record(position, 100_000, done).spot(None, None, None).and_then(|spot| spot.resume_ms());
        assert_eq!(resume(80_000, true), Some(80_000), "stopped at 80 %: watched, and it still resumes");
        assert_eq!(resume(89_999, true), Some(89_999));
        assert_eq!(resume(90_000, true), None, "the credits start it over");
        assert_eq!(resume(20_000, true), Some(20_000), "a rewatch stopped early resumes too");
        assert_eq!(resume(0, false), None);
        let elsewhere = MovieProgress { origin: Origin::Imported, ..record(20_000, 100_000, true) };
        assert_eq!(elsewhere.spot(None, None, None).unwrap().resume_ms(), None, "watched elsewhere: the old position is stale");
    }

    #[test]
    fn an_episode_resumes_from_its_own_position() {
        let mut show = MovieProgress { video_id: Some("tt1:1:2".into()), ..record(50_000, 100_000, false) };
        show.episodes.insert("tt1:1:1".into(), EpisodeProgress { season: Some(1), number: Some(1), ..episode(30_000, 100_000, false) });
        let at = |video: &str, number| show.spot(Some(video), Some(1), Some(number)).map(|spot| spot.position_ms);
        assert_eq!(at("tt1:1:1", 1), Some(30_000), "not the title's 50 %, which is episode 2's");
        assert_eq!(at("other-id", 1), Some(30_000), "the same episode under another writer's key");
        assert_eq!(at("tt1:1:2", 2), Some(50_000), "the pointer's episode, from a record with no entry for it");
        assert_eq!(at("tt1:1:3", 3), None);
        assert!(show.spot(None, None, None).is_none(), "a show's pointer is not a film's position");
    }

    #[test]
    fn the_later_observation_is_the_one_resumed() {
        let spot = |position, at| MovieProgress { updated_at: at, ..record(position, 100_000, false) }.spot(None, None, None);
        let (monday, tuesday) = (Utc::now() - chrono::Duration::days(1), Utc::now());
        let phone = Spot::later(spot(20_000, monday), spot(80_000, tuesday)).unwrap();
        assert_eq!(phone.position_ms, 80_000);
        assert_eq!(Spot::later(spot(20_000, tuesday), spot(80_000, monday)).unwrap().position_ms, 20_000);
        // An import that ran today about a watch of yesterday is yesterday's.
        let imported = MovieProgress { origin: Origin::Imported, remote_updated_at: Some(monday), ..record(10_000, 100_000, false) };
        assert_eq!(imported.spot(None, None, None).unwrap().at, monday);
    }

    #[test]
    fn a_minute_is_the_line_between_never_played_and_started() {
        assert_eq!(WatchedState::of(0, 6_000_000, false), WatchedState::Unwatched);
        assert_eq!(WatchedState::of(59_999, 6_000_000, false), WatchedState::Unwatched);
        assert_eq!(WatchedState::of(60_000, 6_000_000, false), WatchedState::InProgress { position_ms: 60_000, duration_ms: 6_000_000 });
    }

    #[test]
    fn seventy_percent_is_watched_and_a_told_finish_wins() {
        assert!(!finished(0, 0), "a length nobody reported is not finished");
        assert!(!finished(419, 600));
        assert!(finished(420, 600));
        assert!(finished(600, 600));
        // What a provider said beats the arithmetic.
        assert_eq!(WatchedState::of(60_000, 6_000_000, true), WatchedState::Watched);
        assert_eq!(WatchedState::of(0, 0, true), WatchedState::Watched);
    }

    #[test]
    fn a_part_way_title_says_how_far_and_how_much_is_left() {
        let state = record(2_400_000, 6_000_000, false).state();
        assert_eq!(state.percent(), Some(40));
        assert_eq!(state.remaining_ms(), Some(3_600_000));
        assert_eq!(record(0, 6_000_000, false).state().percent(), Some(0));
        assert_eq!(record(6_000_000, 6_000_000, true).state().percent(), Some(100));
        // A record whose player reported no length has no percentage to show.
        assert_eq!(WatchedState::of(120_000, 0, false).percent(), None);
        assert_eq!(WatchedState::of(120_000, 60_000, false).percent(), Some(100), "past the end is the end");
    }

    #[test]
    fn a_series_counts_its_episodes_instead_of_guessing_from_the_pointer() {
        let mut progress = record(1_200_000, 3_000_000, false);
        progress.episodes.insert("ep1".into(), episode(3_000_000, 3_000_000, true));
        progress.episodes.insert("ep2".into(), episode(3_600_000, 3_000_000, true));
        progress.episodes.insert("ep3".into(), episode(900_000, 3_000_000, false));
        progress.episodes.insert("ep4".into(), episode(10_000, 3_000_000, false));
        assert_eq!(progress.series_standing(), SeriesStanding { watched: 2, in_progress: 1 });
        assert_eq!(progress.episodes["ep3"].state().percent(), Some(30));
        assert_eq!(progress.episodes["ep4"].state(), WatchedState::Unwatched);
        // A film's own record has no episodes.
        assert_eq!(record(0, 0, false).series_standing(), SeriesStanding::default());
    }
}
