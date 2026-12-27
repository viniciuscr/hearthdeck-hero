//! What Home shows, read off the UI's thread: what to go on with from both spaces,
//! and the week.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use gpui_kit::SharedString;
use heronite_data::paths::AppPaths;
use heronite_data::{CollectionGame, Library};
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_watch::next_up::{coming, last_finished, next_up, Coming, NextUp};
use heronite_watch::types::Title;
use heronite_watch::youtube::{self, Video};

use super::super::layouts::{daily_rank, week_secs};
use crate::collection::data::played_ago;
use crate::collection::Space;
use crate::fork::watch::{my_list, sources};
use crate::images::ArtChains;

/// What a card stands for.
#[derive(Clone)]
pub(super) enum What {
    Game,
    Title(Box<Title>),
    Video(Box<Video>),
}

/// How many titles of the watchlist the day's pick can be changed for.
const PICKS: usize = 20;

/// How many days a video is new.
const NEW_VIDEO_DAYS: i64 = 7;

/// A game, a title or a video to go on with, or a new one.
#[derive(Clone)]
pub(super) struct Card {
    pub space: Space,
    /// Its key in its library.
    pub key: SharedString,
    pub name: SharedString,
    /// When it was played, or the episode it goes on with.
    pub line: SharedString,
    pub when: Option<DateTime<Utc>>,
    /// When its new episode, or the video, came out.
    pub new: Option<String>,
    /// How far it was seen.
    pub seen: Option<f32>,
    /// Watched to its end: here only as the last thing done.
    pub done: bool,
    pub art: Vec<ImageRef>,
    pub what: What,
}

impl Card {
    /// One name for it over both spaces.
    pub fn id(&self) -> String {
        let kind = match self.what {
            What::Game => "game",
            What::Title(_) => "title",
            What::Video(_) => "video",
        };
        format!("{kind}:{}", self.key)
    }
}

/// Seconds on each of the last seven days, the oldest first.
#[derive(Clone, Default)]
pub(super) struct Week {
    pub played: [f64; 7],
    pub watched: [f64; 7],
    /// The game and the title most of it went to.
    pub game: Option<String>,
    pub title: Option<String>,
}

#[derive(Default)]
pub(super) struct Shown {
    /// The last played or watched first.
    pub cards: Vec<Card>,
    pub week: Week,
    /// Titles of the watchlist, the day's first.
    pub picks: Vec<Card>,
    pub soon: Vec<Coming>,
    /// YouTube can be opened here.
    pub youtube: bool,
}

pub(super) fn load(app: &AppPaths, lib: &Arc<Library>, games: &[Arc<CollectionGame>], today: NaiveDate) -> Shown {
    let art = ArtChains::new(lib.clone());
    let mut cards: Vec<Card> = games.iter().map(|game| of_game(game, &art)).collect();
    let mut shown = Shown { week: played(lib, today), ..Shown::default() };
    if heronite_watch::available() {
        match heronite_watch::library::library(app, false) {
            Ok(titles) => cards.extend(of_titles(app, Arc::new(titles), today, &mut shown)),
            Err(error) => log::warn!("home: the titles could not be read: {error:#}"),
        }
        cards.extend(of_videos(app));
        let recap = heronite_watch::stats::last_days(app, today, 7);
        shown.week.watched = std::array::from_fn(|i| recap.day_seconds(today - chrono::Duration::days(6 - i as i64)));
        shown.week.title = recap.titles.into_iter().next().map(|row| row.title);
        shown.youtube = youtube::signed_in(app) || youtube::configured(app);
    }
    shown.cards = by_time(cards);
    shown
}

/// The last done first. What is over is only worth a tile as the last thing done.
fn by_time(mut cards: Vec<Card>) -> Vec<Card> {
    cards.sort_by_key(|card| std::cmp::Reverse(card.when));
    let mut first = true;
    cards.retain(|card| std::mem::take(&mut first) || !card.done);
    cards
}

/// The games' half of the week.
fn played(lib: &Library, today: NaiveDate) -> Week {
    let mut week = Week::default();
    let mut most = 0.;
    for game in &lib.games {
        let days = week_secs(game.sessions.iter().flat_map(|sessions| sessions.iter()), today, &Local);
        week.played.iter_mut().zip(days).for_each(|(sum, day)| *sum += day);
        let time = days.iter().sum::<f64>();
        if time > most {
            (most, week.game) = (time, Some(game.title.clone()));
        }
    }
    week
}

fn moment(text: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text?).ok().map(|at| at.with_timezone(&Utc))
}

/// The wide art first, and the cover for what has none.
fn pictures(art: &ArtChains, key: &str) -> Vec<ImageRef> {
    let mut chain = art.stage(key);
    chain.extend(art.cover(key));
    chain
}

fn of_game(game: &CollectionGame, art: &ArtChains) -> Card {
    Card {
        space: Space::Games,
        key: game.key.clone().into(),
        name: game.title.clone().into(),
        line: game.last_played.as_deref().and_then(played_ago).unwrap_or_default().into(),
        when: moment(game.last_played.as_deref()),
        new: None,
        seen: None,
        done: false,
        art: pictures(art, &game.key),
        what: What::Game,
    }
}

/// The titles to go on with, and the last one finished; `shown` gets the rest.
fn of_titles(app: &AppPaths, lib: Arc<Library>, today: NaiveDate, shown: &mut Shown) -> Vec<Card> {
    let art = ArtChains::new(lib.clone());
    let titles: Vec<Title> = lib.games.iter().map(|game| heronite_watch::library::title_of_game(game)).collect();
    let by_id: HashMap<&str, (&Arc<CollectionGame>, &Title)> =
        lib.games.iter().zip(&titles).map(|(game, title)| (sources::id(game), (game, title))).collect();
    let plain = |game: &CollectionGame, title: &Title, line: String| Card {
        space: Space::Watch,
        key: game.key.clone().into(),
        name: game.title.clone().into(),
        line: line.into(),
        when: None,
        new: None,
        seen: None,
        done: false,
        art: pictures(&art, &game.key),
        what: What::Title(Box::new(title.clone())),
    };
    let card = |next: NextUp| {
        let (game, title) = by_id.get(next.id.as_str())?;
        let (from, _) = by_id.get(next.from.as_str())?;
        Some(Card {
            when: moment(from.last_played.as_deref()),
            new: next.episode.as_ref().filter(|_| next.new).and_then(|episode| episode.released.clone()),
            seen: sources::seen_part(game),
            ..plain(game, title, line_of(&next, title))
        })
    };
    let mut cards: Vec<Card> = next_up(app, &titles).into_iter().filter_map(card).collect();
    let over = last_finished(app, &titles).and_then(|(id, at)| {
        let (game, title) = by_id.get(id.as_str())?;
        let ago = played_ago(&at.to_rfc3339()).unwrap_or_default();
        Some(Card { when: Some(at), done: true, ..plain(game, title, ago) })
    });
    // The season after it may be what to go on with, from the same evening.
    cards.extend(over.filter(|over| cards.iter().all(|card| card.key != over.key && card.when < over.when)));

    let personal = heronite_watch::personal::read(app);
    let mut picks = my_list::titles(my_list::List::Watchlist.source(), &personal, &lib.games, |_| false);
    picks.retain(|game| my_list::to_start(game) && cards.iter().all(|card| card.key != game.key));
    let day = u64::from(today.num_days_from_ce().unsigned_abs());
    picks.sort_by_key(|game| daily_rank(&game.key, day));
    let picked = picks.iter().take(PICKS).filter_map(|game| {
        let (game, title) = by_id.get(sources::id(game))?;
        Some(plain(game, title, about(game)))
    });
    shown.picks = picked.collect();
    shown.soon = coming(app, &titles);
    cards
}

/// The year and the length, for a title nobody started.
fn about(game: &CollectionGame) -> String {
    let year = heronite_data::organize::release_year(game).map(|year| year.to_string());
    let length = sources::runtime_minutes(game).map(heronite_data::collection::format_playtime_minutes);
    year.into_iter().chain(length).collect::<Vec<_>>().join(" \u{b7} ")
}

/// The videos left half-way, and the last days' new ones: one of each channel, so that
/// a busy one does not hide the others.
fn of_videos(app: &AppPaths) -> Vec<Card> {
    let (feed, seen) = (youtube::kept(app), youtube::seen(app));
    let card = |video: &Video| Card {
        space: Space::Watch,
        key: video.id.clone().into(),
        name: video.title.clone().into(),
        line: video.by.clone().into(),
        when: None,
        new: None,
        seen: None,
        done: false,
        art: picture_of(video),
        what: What::Video(Box::new(video.clone())),
    };
    let going = youtube::started(&seen).into_iter().map(|seen| Card { when: Some(seen.at), seen: seen.part(), ..card(&seen.video) });
    let mut channels = std::collections::HashSet::new();
    let oldest = Utc::now() - chrono::Duration::days(NEW_VIDEO_DAYS);
    let new = youtube::unseen(&feed, &seen)
        .filter(|video| video.published > oldest && channels.insert(video.channel.as_str()))
        .map(|video| Card { new: Some(video.published.to_rfc3339()), ..card(video) });
    going.chain(new).collect()
}

/// Where a video's picture is, every place it can be.
fn picture_of(video: &Video) -> Vec<ImageRef> {
    let first = youtube::picture(video);
    let others = youtube::other_pictures(&first);
    std::iter::once(first).chain(others).map(ImageRef::Url).collect()
}

/// The episode a series goes on with, or what is left of a film.
fn line_of(next: &NextUp, title: &Title) -> String {
    if let Some(episode) = &next.episode {
        let name = episode.name.trim();
        return if name.is_empty() { episode.code() } else { format!("{} \u{b7} {name}", episode.code()) };
    }
    let left = title.watched.as_ref().filter(|_| title.key.kind.as_str() != "series").and_then(|seen| {
        let minutes = seen.duration_ms.checked_sub(seen.position_ms)?.div_ceil(60_000);
        (seen.position_ms > 1 && minutes > 0).then(|| heronite_data::collection::format_playtime_minutes(minutes))
    });
    left.map(|time| tr!("{time} left", time = time)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    // By name: gpui has a `test` of its own.
    use super::{by_time, Card, Space, Utc, What};

    #[test]
    fn what_is_over_shows_only_as_the_last_thing_done() {
        let card = |name: &str, hours: i64, done: bool| Card {
            space: Space::Watch,
            key: name.to_owned().into(),
            name: name.to_owned().into(),
            line: "".into(),
            when: Some(Utc::now() - chrono::Duration::hours(hours)),
            new: None,
            seen: None,
            done,
            art: Vec::new(),
            what: What::Game,
        };
        let names = |cards| by_time(cards).iter().map(|card| card.name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(vec![card("game", 2, false), card("film", 1, true)]), ["film", "game"]);
        assert_eq!(names(vec![card("game", 1, false), card("film", 2, true)]), ["game"]);
    }
}
