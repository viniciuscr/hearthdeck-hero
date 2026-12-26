//! What a start screen says of the titles Continue watching lists: the episode each
//! goes on with, and which of those only just came out.
//!
//! Local, like the list itself: the episodes are the ones the details cache holds.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use heronite_data::paths::AppPaths;
use heronite_watch_core::metadata::{Episode, TitleDetails, TitleRef};
use heronite_watch_core::title::Title;
use heronite_watch_core::types::{MovieProgress, Standing};

use crate::continuing::{ask_now, continuing, details_of, ended, goes_on, is_over, last_watched, stopped_in, ASKED_AT_ONCE};
use crate::progress::LocalProgress;

/// For how long after it came out an episode is a new one.
const NEW_FOR: Duration = Duration::days(14);

/// For how long after it was last watched a series is one the person follows.
const FOLLOWED_FOR: Duration = Duration::days(180);

/// One title to go on with.
#[derive(Clone, Debug, PartialEq)]
pub struct NextUp {
    pub id: String,
    /// The title whose play put it here: itself, or the season before it.
    pub from: String,
    /// The episode Play starts; `None` for a film, or a series whose episodes are not
    /// known here.
    pub episode: Option<Episode>,
    /// The episode came out in the last two weeks and was not started.
    pub new: bool,
}

/// The titles to go on with, in no order: the caller has when each was watched.
pub fn next_up(app: &AppPaths, titles: &[Title]) -> Vec<NextUp> {
    let played: Vec<Title> = titles.iter().filter(|title| title.watched.is_some()).cloned().collect();
    let by_id: HashMap<&str, &Title> = titles.iter().map(|title| (title.key.id.as_str(), title)).collect();
    let local = LocalProgress::read(app);
    let now = Utc::now();
    let next = |(id, from): (String, String)| {
        let title = by_id.get(id.as_str())?;
        let record = local.of(title);
        let provider = title.providers.iter().next().map(|provider| provider.as_str()).unwrap_or_default();
        let series = title.key.kind.as_str() == "series";
        let details = series.then(|| details_of(app, provider, &id, "series")).flatten();
        let (episode, new) = details.map_or((None, false), |details| episode(title, record.as_deref(), &details, now));
        Some(NextUp { id, from, episode, new })
    };
    continuing(app, &played).into_iter().filter_map(next).collect()
}

/// When `title` was last watched, unless the person took it off since.
fn kept_on(title: &Title, record: Option<&MovieProgress>, removed: &BTreeMap<String, DateTime<Utc>>) -> Option<DateTime<Utc>> {
    let at = last_watched(title, record)?;
    removed.get(title.key.id.as_str()).is_none_or(|off| at > *off).then_some(at)
}

fn details_for(app: &AppPaths, title: &Title) -> Option<TitleDetails> {
    let provider = title.providers.iter().next().map(|provider| provider.as_str()).unwrap_or_default();
    details_of(app, provider, title.key.id.as_str(), title.key.kind.as_str())
}

/// The last title watched to its end, and when: it is not one to go on with, but it
/// may be the last thing done.
pub fn last_finished(app: &AppPaths, titles: &[Title]) -> Option<(String, DateTime<Utc>)> {
    let (local, removed, now) = (LocalProgress::read(app), heronite_watch_state::set_aside::read(app), Utc::now());
    let mut watched: Vec<(DateTime<Utc>, &Title)> = titles
        .iter()
        .filter(|title| title.watched.is_some())
        .filter_map(|title| Some((kept_on(title, local.of(title).as_deref(), &removed)?, title)))
        .collect();
    watched.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let over = |title: &Title| match title.key.kind.as_str() {
        "series" => is_over(title, local.of(title).as_deref(), || details_for(app, title), now),
        _ => title.watched.as_ref().is_some_and(|seen| seen.finished || ended(seen.position_ms, seen.duration_ms)),
    };
    watched.into_iter().find(|(_, title)| over(title)).map(|(at, title)| (title.key.id.as_str().to_owned(), at))
}

/// How far ahead [`coming`] looks.
const AHEAD: Duration = Duration::days(30);

/// The next episode of a series followed, and the day it comes out.
#[derive(Clone, Debug, PartialEq)]
pub struct Coming {
    pub id: String,
    pub name: String,
    pub episode: Episode,
    pub day: NaiveDate,
}

/// The episodes to come of the series followed, one of each, the soonest first.
pub fn coming(app: &AppPaths, titles: &[Title]) -> Vec<Coming> {
    let (local, removed, now) = (LocalProgress::read(app), heronite_watch_state::set_aside::read(app), Utc::now());
    let next = |title: &Title| {
        let record = local.of(title);
        kept_on(title, record.as_deref(), &removed).filter(|at| *at > now - FOLLOWED_FOR)?;
        let standing = record.as_deref().and_then(MovieProgress::standing).map(|fact| fact.standing);
        if matches!(standing, Some(Standing::OnHold | Standing::Dropped)) {
            return None;
        }
        let (day, episode) = to_come(&details_for(app, title)?, now.date_naive())?;
        Some(Coming { id: title.key.id.as_str().to_owned(), name: title.name.clone(), episode, day })
    };
    let mut coming: Vec<Coming> = titles.iter().filter(|title| title.key.kind.as_str() == "series").filter_map(next).collect();
    coming.sort_by(|a, b| a.day.cmp(&b.day).then_with(|| a.name.cmp(&b.name)));
    coming
}

/// The first episode out after `today`, not too far ahead.
fn to_come(details: &TitleDetails, today: NaiveDate) -> Option<(NaiveDate, Episode)> {
    let ahead = details.episodes.iter().filter(|episode| episode.season > 0).filter_map(|episode| Some((day_of(episode)?, episode)));
    let next = ahead.filter(|(day, _)| *day > today && *day <= today + AHEAD).min_by_key(|(day, e)| (*day, e.season, e.number));
    next.map(|(day, episode)| (day, episode.clone()))
}

/// Asks again for the episodes of the series followed whose list is old, a few at a
/// time and the last watched first, and for the seasons after the ones finished: what
/// makes a new episode show up without opening its page. Whether anything came.
///
/// Network work: never on the UI thread.
pub fn refresh_followed(app: &AppPaths) -> bool {
    let mut came = crate::continuing::bring_next_seasons_if_due(app).unwrap_or_else(|error| {
        log::warn!("watch next up: {error:#}");
        false
    });
    let local = LocalProgress::read(app);
    let since = Utc::now() - FOLLOWED_FOR;
    let titles = heronite_watch_state::collection::titles(&app.cache.join(heronite_watch_state::collection::ROOT));
    let series = titles.iter().filter(|title| title.key.kind.as_str() == "series");
    let mut followed: Vec<(DateTime<Utc>, TitleRef)> = series
        .filter_map(|title| {
            let at = last_watched(title, local.of(title).as_deref()).filter(|at| *at > since)?;
            let reference = TitleRef::new(title.providers.iter().next()?.as_str(), title.key.id.as_str(), "series");
            Some((at, reference.named(&title.name, title.release.as_deref())))
        })
        .collect();
    followed.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let old =
        followed.into_iter().map(|(_, title)| title).filter(|title| crate::metadata::kept(app, title).is_none_or(|(_, fresh)| !fresh));
    for title in old.filter(|title| ask_now(&title.id)).take(ASKED_AT_ONCE) {
        match crate::metadata::details(app, &title) {
            Ok(found) => came |= found.is_some(),
            Err(error) => log::debug!("watch next up: {} could not be asked: {error:#}", title.id),
        }
    }
    came
}

/// The episode a series goes on with, and whether it is a new one.
fn episode(title: &Title, record: Option<&MovieProgress>, details: &TitleDetails, now: DateTime<Utc>) -> (Option<Episode>, bool) {
    let on = goes_on(record, title.watched.as_ref(), details);
    let first = || details.episodes.iter().filter(|episode| episode.season > 0).min_by_key(|episode| (episode.season, episode.number));
    let episode = match &on {
        Some(on) => details.episode_with_id(&on.video),
        // The season after the one watched: nobody started it.
        None => first(),
    };
    let started = record.and_then(stopped_in).is_some() || on.is_some_and(|on| on.again);
    let new = !started && episode.is_some_and(|episode| just_out(episode, now));
    (episode.cloned(), new)
}

fn day_of(episode: &Episode) -> Option<NaiveDate> {
    episode.released.as_deref()?.trim().get(..10)?.parse().ok()
}

fn just_out(episode: &Episode, now: DateTime<Utc>) -> bool {
    day_of(episode).is_some_and(|day| {
        let age = now.date_naive() - day;
        age >= Duration::zero() && age <= NEW_FOR
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::title::{ProviderId, TitleKey, Watched};
    use heronite_watch_core::types::EpisodeProgress;

    const HOUR: u64 = 3_600_000;

    fn now() -> DateTime<Utc> {
        Utc::now()
    }

    fn show() -> Title {
        Title::new(TitleKey::of_source("series", "tt1", &ProviderId::declared("stremio")), "A Show")
    }

    /// Three episodes, out the given days ago.
    fn details(ages: [i64; 3]) -> TitleDetails {
        let episode = |(at, age): (usize, i64)| Episode {
            id: format!("tt1:1:{}", at + 1),
            season: 1,
            number: at as u32 + 1,
            released: Some((now() - Duration::days(age)).format("%Y-%m-%d").to_string()),
            ..Episode::default()
        };
        TitleDetails { episodes: ages.into_iter().enumerate().map(episode).collect(), ..TitleDetails::default() }
    }

    /// The first two watched, the third at `position`.
    fn record(position: u64) -> MovieProgress {
        let mut record = MovieProgress { id: "tt1".into(), duration_ms: HOUR, updated_at: now(), ..Default::default() };
        for number in 1..=3 {
            let position_ms = if number < 3 { HOUR } else { position };
            if position_ms > 0 {
                let seen = EpisodeProgress {
                    position_ms,
                    duration_ms: HOUR,
                    finished: number < 3,
                    season: Some(1),
                    number: Some(number),
                    ..Default::default()
                };
                record.episodes.insert(format!("tt1:1:{number}"), seen);
                record.video_id = Some(format!("tt1:1:{number}"));
                record.position_ms = position_ms;
            }
        }
        record
    }

    fn next(position: u64, ages: [i64; 3]) -> (u32, bool) {
        let mut title = show();
        title.watched = Some(Watched {
            at: Some(now() - Duration::hours(1)),
            minutes: 0.,
            position_ms: 0,
            duration_ms: HOUR,
            finished: false,
            video: None,
        });
        let (episode, new) = episode(&title, Some(&record(position)), &details(ages), now());
        (episode.expect("an episode").number, new)
    }

    #[test]
    fn an_episode_is_new_for_two_weeks_and_until_it_is_started() {
        assert_eq!(next(0, [20, 13, 6]), (3, true));
        assert_eq!(next(0, [400, 393, 386]), (3, false), "a show from last year is only gone on with");
        assert_eq!(next(HOUR / 2, [20, 13, 6]), (3, false), "started");
    }

    #[test]
    fn the_next_episode_to_come_is_the_soonest_and_not_far_off() {
        let next = |ages| to_come(&details(ages), now().date_naive()).map(|(_, episode)| episode.number);
        assert_eq!(next([3, -4, -11]), Some(2));
        assert_eq!(next([3, 0, -7]), Some(3), "today's is a new one");
        assert_eq!(next([20, 13, 6]), None);
        assert_eq!(next([20, 13, -90]), None);
    }

    #[test]
    fn a_title_taken_off_is_not_the_last_one_watched() {
        let mut title = show();
        let at = now() - Duration::hours(1);
        title.watched = Some(Watched { at: Some(at), minutes: 0., position_ms: HOUR, duration_ms: HOUR, finished: true, video: None });
        let off = |hours: i64| BTreeMap::from([("tt1".to_owned(), now() - Duration::hours(hours))]);
        assert_eq!(kept_on(&title, None, &BTreeMap::new()), Some(at));
        assert_eq!(kept_on(&title, None, &off(0)), None);
        assert_eq!(kept_on(&title, None, &off(2)), Some(at), "watched again since");
    }

    #[test]
    fn a_season_nobody_started_goes_on_with_its_first_episode() {
        let (episode, new) = episode(&show(), None, &details([3, -4, -11]), now());
        assert_eq!((episode.unwrap().number, new), (1, true));
    }
}
