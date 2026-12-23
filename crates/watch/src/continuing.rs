//! What Continue watching lists: the titles with something left to play.
//!
//! A film leaves once it is played to its credits, or was marked watched. A
//! series stays while the episode the person stopped in has an end to see or
//! another one is out after it, and comes back when a new one airs. The episodes
//! are the ones the details cache holds: nothing here goes to the network, and a
//! series whose episodes nobody has loaded stays rather than leaving on a guess.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::paths::AppPaths;
use heronite_watch_core::metadata::{Episode, Related, SeasonEntry, TitleDetails, TitleRef};
pub use heronite_watch_core::progress::ended;
use heronite_watch_core::title::Title;
use heronite_watch_core::types::MovieProgress;

use crate::progress::LocalProgress;

/// What Continue watching lists of `titles`: each id, with the id of the title
/// whose play put it there. That is the title itself, or the season just watched
/// when the show's next one is what is left.
pub fn continuing(app: &AppPaths, titles: &[Title]) -> HashMap<String, String> {
    let local = LocalProgress::read(app);
    let now = Utc::now();
    let mut listed = HashMap::new();
    for title in titles {
        let id = title.key.id.as_str();
        let provider = title.providers.iter().next().map(|provider| provider.as_str()).unwrap_or_default();
        let details = || details_of(app, provider, id, title.key.kind.as_str());
        if continues(title, record_of(&local, title), details, now) {
            listed.insert(id.to_owned(), id.to_owned());
        }
    }
    for (watched, card) in seasons_after(app, titles, &local) {
        if details_of_card(app, &card).is_some_and(|details| has_aired(&details, now)) {
            listed.insert(card.id, watched);
        }
    }
    listed
}

/// How many seasons one pass asks the sources about.
const ASKED_AT_ONCE: usize = 6;

/// Puts the season after each one watched to its end in the library, once it is
/// out, so [`continuing`] has a title to list. `Ok(true)` when one was added.
///
/// Network work, for a season this machine has not read: never on the UI thread.
pub fn bring_next_seasons(app: &AppPaths) -> Result<bool> {
    let titles = heronite_watch_state::collection::titles(&app.cache.join(heronite_watch_state::collection::ROOT));
    let held: HashSet<&str> = titles.iter().map(|title| title.key.id.as_str()).collect();
    let started: Vec<Title> = titles.iter().filter(|title| title.watched.is_some()).cloned().collect();
    let mut asked = 0;
    let mut added = false;
    for (_, card) in seasons_after(app, &started, &LocalProgress::read(app)) {
        let Some(reference) = reference_of(&card) else { continue };
        let details = match crate::metadata::kept(app, &reference) {
            Some((details, true)) => Some(details),
            _ if asked == ASKED_AT_ONCE => continue,
            _ => {
                asked += 1;
                crate::metadata::details(app, &reference).unwrap_or_else(|error| {
                    log::warn!("watch continuing: {} could not be asked: {error:#}", card.id);
                    None
                })
            }
        };
        if !held.contains(card.id.as_str()) && details.is_some_and(|details| has_aired(&details, Utc::now())) {
            added |= crate::catalog::adopt_related(app, &card)?;
        }
    }
    Ok(added)
}

/// The season after each of `titles` that was watched to its end, with the id of
/// the one watched. A season already started is not one: it is listed, or not, for
/// itself.
fn seasons_after(app: &AppPaths, titles: &[Title], local: &LocalProgress) -> Vec<(String, Related)> {
    let started: HashSet<&str> = titles.iter().map(|title| title.key.id.as_str()).collect();
    let after = |title: &Title| {
        let id = title.key.id.as_str();
        let record = record_of(local, title).filter(|_| title.key.kind.as_str() == "series")?;
        let details = details_of(app, title.providers.iter().next()?.as_str(), id, "series")?;
        let next = season_after(&details.entries, id).filter(|_| caught_up(record, &details))?;
        let new = next.card.kind == "series" && !started.contains(next.card.id.as_str());
        new.then(|| (id.to_owned(), next.card.clone()))
    };
    titles.iter().filter_map(after).collect()
}

/// The season after `id` in its show, when each is a title of its own.
pub fn season_after<'a>(entries: &'a [SeasonEntry], id: &str) -> Option<&'a SeasonEntry> {
    let here = entries.iter().position(|entry| entry.card.id == id)?;
    entries.get(here + 1)
}

/// Whether an episode is out. A list without one date says nothing about it, so
/// an announced season is not taken for one to watch.
fn has_aired(details: &TitleDetails, now: DateTime<Utc>) -> bool {
    details.episodes.iter().any(|episode| episode.released.as_deref().is_some_and(|date| !date.trim().is_empty()) && is_out(episode, now))
}

fn record_of<'a>(local: &'a LocalProgress, title: &Title) -> Option<&'a MovieProgress> {
    title.providers.iter().find_map(|provider| local.for_title(provider.as_str(), title.key.id.as_str()))
}

/// What a season's details are kept under: the title its card becomes.
fn reference_of(card: &Related) -> Option<TitleRef> {
    let title = crate::metadata::related_title(card);
    let provider = title.providers.first()?;
    Some(TitleRef::new(provider.as_str(), &card.id, &card.kind).named(&card.name, card.year.as_deref()))
}

fn details_of_card(app: &AppPaths, card: &Related) -> Option<TitleDetails> {
    crate::metadata::kept(app, &reference_of(card)?).map(|(details, _)| details)
}

fn details_of(app: &AppPaths, provider: &str, id: &str, kind: &str) -> Option<TitleDetails> {
    crate::metadata::kept(app, &TitleRef::new(provider, id, kind)).map(|(details, _)| details)
}

fn continues(title: &Title, record: Option<&MovieProgress>, details: impl FnOnce() -> Option<TitleDetails>, now: DateTime<Utc>) -> bool {
    let Some(seen) = &title.watched else { return false };
    let series = title.key.kind.as_str() == "series";
    // The account saw it later than this machine: its position is the one that
    // counts, as it is for the play ([`crate::playback`]).
    let account = seen.at.is_some_and(|at| record.is_none_or(|record| at > record.updated_at)) || record.is_none();
    let account_stopped = account && seen.position_ms > 0 && !ended(seen.position_ms, seen.duration_ms);
    if account_stopped {
        return true;
    }
    let Some(record) = record else {
        // Ended there: a film is over, and which episode of a series it was is
        // not kept with the title.
        return series && seen.position_ms > 0;
    };
    if !series {
        return !account && record.spot(None, None, None).is_some_and(|spot| spot.resume_ms().is_some());
    }
    // The same account write that follows a play here lands a moment later, so the
    // episode is this record's either way.
    if stopped_in(record).is_some() {
        return true;
    }
    if !record.episodes.values().any(|episode| episode.finished) {
        return false;
    }
    match details().filter(|details| !details.episodes.is_empty()) {
        Some(details) => next_episode(record, &details.episodes, now).is_some(),
        None => true,
    }
}

/// The episode a series was left part-way through.
fn stopped_in(record: &MovieProgress) -> Option<&str> {
    let video = record.video_id.as_deref()?;
    let episode = record.episodes.get(video)?;
    record.spot(Some(video), episode.season, episode.number)?.resume_ms().map(|_| video)
}

/// The episode a series' page opens on: the one left part-way, else the next one
/// to watch, else the last one played.
pub fn opens_on(record: &MovieProgress, details: &TitleDetails) -> Option<String> {
    let next = || next_episode(record, &details.episodes, Utc::now()).map(|episode| episode.id.as_str());
    stopped_in(record).or_else(next).or(record.video_id.as_deref()).map(str::to_owned)
}

/// Whether everything out was watched: what is left of the show, if anything, is
/// another title (an anime's next season).
pub fn caught_up(record: &MovieProgress, details: &TitleDetails) -> bool {
    !details.episodes.is_empty()
        && stopped_in(record).is_none()
        && record.episodes.values().any(|episode| episode.finished)
        && next_episode(record, &details.episodes, Utc::now()).is_none()
}

/// The episode to play after the last one watched: the first after it that is out
/// and not watched. "The last" is the one the record points at when that is
/// watched, else the furthest one is. Specials (season 0) are never next.
fn next_episode<'a>(record: &MovieProgress, episodes: &'a [Episode], now: DateTime<Utc>) -> Option<&'a Episode> {
    let watched = |episode: &Episode| record.episode(&episode.id, episode.season, episode.number).is_some_and(|record| record.finished);
    let mut order: Vec<&Episode> = episodes.iter().filter(|episode| episode.season > 0).collect();
    order.sort_by_key(|episode| (episode.season, episode.number));
    let pointed = order.iter().position(|episode| record.video_id.as_deref() == Some(episode.id.as_str()) && watched(episode));
    let last = pointed.or_else(|| order.iter().rposition(|episode| watched(episode)))?;
    order.into_iter().skip(last + 1).find(|episode| is_out(episode, now) && !watched(episode))
}

/// Whether an episode has aired; one without a date is taken to have.
fn is_out(episode: &Episode, now: DateTime<Utc>) -> bool {
    let Some(date) = episode.released.as_deref().map(str::trim).filter(|date| !date.is_empty()) else { return true };
    if let Ok(at) = DateTime::parse_from_rfc3339(date) {
        return at <= now;
    }
    date.get(..10).and_then(|day| day.parse::<chrono::NaiveDate>().ok()).is_none_or(|day| day <= now.date_naive())
}

/// What the provider's account is told once an episode has ended: the next one,
/// at its beginning, or nothing left to resume. Without the episode list the
/// position goes as it is. The record kept here is not changed.
pub(crate) fn move_on(app: &AppPaths, kind: &str, progress: &mut MovieProgress) {
    if kind != "series" || !ended(progress.position_ms, progress.duration_ms) {
        return;
    }
    let Some(details) = details_of(app, &progress.provider, &progress.id, kind).filter(|details| !details.episodes.is_empty()) else {
        return;
    };
    match next_episode(progress, &details.episodes, Utc::now()) {
        // One, not zero: Stremio's own way to list an episode not started yet.
        Some(next) => {
            progress.position_ms = 1;
            progress.video_id = Some(next.id.clone());
        }
        None => progress.position_ms = 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::title::{ProviderId, TitleKey, Watched};
    use heronite_watch_core::types::{EpisodeProgress, Origin};

    const HOUR: u64 = 3_600_000;

    fn now() -> DateTime<Utc> {
        "2026-12-23T12:00:00Z".parse().unwrap()
    }

    fn title(kind: &str, at: DateTime<Utc>, position_ms: u64) -> Title {
        let mut title = Title::new(TitleKey::of_source(kind, "tt1", &ProviderId::declared("stremio")), "A Title");
        title.watched = Some(Watched { at: Some(at), minutes: 0.0, position_ms, duration_ms: HOUR, finished: false });
        title
    }

    fn film(position_ms: u64, finished: bool) -> MovieProgress {
        MovieProgress { id: "tt1".into(), position_ms, duration_ms: HOUR, updated_at: now(), finished, ..Default::default() }
    }

    fn show(watched: &[u32], pointer: u32) -> MovieProgress {
        let mut record = film(HOUR, false);
        for number in watched {
            let episode = EpisodeProgress {
                position_ms: HOUR,
                duration_ms: HOUR,
                finished: true,
                season: Some(1),
                number: Some(*number),
                ..Default::default()
            };
            record.episodes.insert(format!("tt1:1:{number}"), episode);
        }
        record.video_id = Some(format!("tt1:1:{pointer}"));
        record
    }

    fn episodes(dates: &[&str]) -> Option<TitleDetails> {
        let episode = |(at, date): (usize, &&str)| Episode {
            id: format!("tt1:1:{}", at + 1),
            season: 1,
            number: at as u32 + 1,
            released: Some((*date).to_owned()),
            ..Episode::default()
        };
        Some(TitleDetails { episodes: dates.iter().enumerate().map(episode).collect(), ..TitleDetails::default() })
    }

    #[test]
    fn a_film_leaves_when_it_ends_or_is_marked() {
        let lists = |record: MovieProgress| continues(&title("movie", now(), record.position_ms), Some(&record), || None, now());
        assert!(lists(film(HOUR / 2, false)));
        assert!(lists(film(HOUR * 80 / 100, true)), "watched, with its ending still to see");
        assert!(!lists(film(HOUR * 95 / 100, true)), "the credits");
        assert!(!lists(film(HOUR, true)), "marked by hand");
        assert!(!lists(film(0, false)), "a mark taken back is not a start");
        assert!(lists(film(HOUR / 5, true)), "a rewatch left part-way");
        assert!(!lists(MovieProgress { origin: Origin::Imported, ..film(HOUR / 5, true) }), "a tracker says it was watched");
    }

    #[test]
    fn the_accounts_later_word_on_a_film_wins() {
        let later = now() + chrono::Duration::hours(1);
        let half_here = film(HOUR / 2, false);
        assert!(!continues(&title("movie", later, HOUR), Some(&half_here), || None, now()), "ended on the phone");
        assert!(continues(&title("movie", later, HOUR / 4), Some(&film(HOUR, true)), || None, now()), "started again there");
        assert!(continues(&title("movie", later, HOUR / 4), None, || None, now()));
        assert!(!continues(&title("movie", later, HOUR), None, || None, now()));
    }

    #[test]
    fn a_series_leaves_after_its_last_episode_and_not_before() {
        let aired = ["2026-01-01", "2026-01-08", "2026-01-15"];
        let lists = |record: &MovieProgress, details: Option<TitleDetails>| {
            continues(&title("series", now(), HOUR), Some(record), move || details, now())
        };
        assert!(lists(&show(&[1], 1), episodes(&aired)), "another one is out");
        assert!(!lists(&show(&[1, 2, 3], 3), episodes(&aired)));
        assert!(!lists(&show(&[3], 3), episodes(&aired)), "skipping the first ones does not keep it");
        assert!(!lists(&show(&[1, 2], 2), episodes(&["2026-01-01", "2026-01-08", "2027-01-15"])), "the next is not out");
        assert!(lists(&show(&[1, 2, 3], 3), None), "nobody knows its episodes");
        assert!(!lists(&show(&[], 1), episodes(&aired)), "a mark taken back is not a start");

        let mut stopped = show(&[1, 2], 3);
        let half = EpisodeProgress { position_ms: HOUR / 2, duration_ms: HOUR, season: Some(1), number: Some(3), ..Default::default() };
        stopped.episodes.insert("tt1:1:3".into(), half);
        assert!(lists(&stopped, episodes(&aired)), "part-way through the last");

        let synced = title("series", now() + chrono::Duration::seconds(2), HOUR);
        assert!(!continues(&synced, Some(&show(&[1, 2, 3], 3)), || episodes(&aired), now()), "the account's copy of the same play");
    }

    #[test]
    fn a_series_opens_where_it_was_left_or_on_the_next_episode() {
        let details = episodes(&["2026-01-01", "2026-01-08", "2026-01-15"]).unwrap();
        let opens = |record: &MovieProgress| (opens_on(record, &details), caught_up(record, &details));
        let at = |number: u32| Some(format!("tt1:1:{number}"));
        assert_eq!(opens(&show(&[1], 1)), (at(2), false), "the first was watched");
        assert_eq!(opens(&MovieProgress { video_id: None, ..show(&[1, 2], 0) }), (at(3), false), "watched elsewhere, nothing played here");
        assert_eq!(opens(&show(&[1, 2, 3], 3)), (at(3), true), "nothing after the last");
        assert_eq!(opens(&show(&[], 2)), (at(2), false), "nothing watched yet");

        let mut stopped = show(&[1], 2);
        let half = EpisodeProgress { position_ms: HOUR / 2, duration_ms: HOUR, season: Some(1), number: Some(2), ..Default::default() };
        stopped.episodes.insert("tt1:1:2".into(), half);
        assert_eq!(opens(&stopped), (at(2), false));
    }

    #[test]
    fn a_watched_season_gives_its_place_to_the_next_once_it_airs() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let provider = ProviderId::declared("stremio");
        let root = app.cache.join(heronite_watch_state::collection::ROOT);
        let entry = |season: u32| SeasonEntry {
            season,
            card: Related {
                id: format!("anilist:{season}"),
                kind: "series".into(),
                name: format!("Season {season}"),
                ..Related::default()
            },
            ..SeasonEntry::default()
        };
        let keep = |id: &str, dates: &[&str]| {
            let details = TitleDetails { entries: vec![entry(1), entry(2)], ..episodes(dates).unwrap() };
            let cache = app.cache.join(heronite_watch_state::details::ROOT);
            let reference = TitleRef::new("stremio", id, "series");
            heronite_watch_state::details::write(&cache, &reference, &crate::metadata::sources_key(&app), &details, Utc::now()).unwrap();
        };
        let first = Title { watched: title("series", now(), HOUR).watched, ..crate::metadata::related_title(&entry(1).card) };
        assert!(first.providers.contains(&provider));
        heronite_watch_state::collection::adopt(&root, &first, heronite_watch_core::title::RailMark::feed("anilist", "opened")).unwrap();
        let record = MovieProgress { id: "anilist:1".into(), provider: "stremio".into(), ..show(&[1, 2], 2) };
        heronite_watch_state::store::update_movies(&app, |movies| {
            heronite_watch_state::store::upsert_progress(movies, record);
            Ok(())
        })
        .unwrap();
        let listed = || continuing(&app, std::slice::from_ref(&first));

        keep("anilist:1", &["2025-01-01", "2025-01-08"]);
        keep("anilist:2", &["2999-01-01"]);
        assert!(!bring_next_seasons(&app).unwrap(), "announced, not out");
        assert!(listed().is_empty());

        keep("anilist:2", &["2026-01-01", "2999-01-08"]);
        assert!(bring_next_seasons(&app).unwrap());
        assert!(!bring_next_seasons(&app).unwrap(), "once");
        assert!(heronite_watch_state::collection::titles(&root).iter().any(|title| title.key.id.as_str() == "anilist:2"));
        assert_eq!(listed(), HashMap::from([("anilist:2".to_owned(), "anilist:1".to_owned())]), "in the place of the first");

        let second = Title { watched: first.watched.clone(), ..crate::metadata::related_title(&entry(2).card) };
        let both = continuing(&app, &[first.clone(), second]);
        assert!(!both.values().any(|from| from == "anilist:1"), "once started it is there for itself: {both:?}");
    }

    #[test]
    fn the_season_after_the_last_one_is_none() {
        let entry = |id: &str| SeasonEntry { card: Related { id: id.into(), ..Related::default() }, ..SeasonEntry::default() };
        let show = [entry("anilist:1"), entry("anilist:2")];
        assert_eq!(season_after(&show, "anilist:1").map(|next| next.card.id.as_str()), Some("anilist:2"));
        assert_eq!(season_after(&show, "anilist:2"), None);
        assert_eq!(season_after(&show, "anilist:9"), None, "another show's");
    }

    #[test]
    fn the_account_moves_to_the_next_episode_or_has_nothing_left() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&heronite_data::DataPaths::at(dir.path().to_path_buf()));
        let mut unknown = MovieProgress { provider: "stremio".into(), ..show(&[1], 1) };
        move_on(&app, "series", &mut unknown);
        assert_eq!(unknown.position_ms, HOUR, "no list, no guess");

        let reference = TitleRef::new("stremio", "tt1", "series");
        let root = app.cache.join(heronite_watch_state::details::ROOT);
        let details = episodes(&["2026-01-01", "2026-01-08"]).unwrap();
        heronite_watch_state::details::write(&root, &reference, &crate::metadata::sources_key(&app), &details, Utc::now()).unwrap();
        let mut first = MovieProgress { provider: "stremio".into(), ..show(&[1], 1) };
        move_on(&app, "series", &mut first);
        assert_eq!((first.position_ms, first.video_id.as_deref()), (1, Some("tt1:1:2")));
        let mut last = MovieProgress { provider: "stremio".into(), ..show(&[1, 2], 2) };
        move_on(&app, "series", &mut last);
        assert_eq!((last.position_ms, last.video_id.as_deref()), (0, Some("tt1:1:2")));
    }
}
