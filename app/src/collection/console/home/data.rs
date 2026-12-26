//! What Home shows, read off the UI's thread: what to go on with from both spaces,
//! and the week.

use std::collections::HashMap;
use std::sync::Arc;

use chrono::{DateTime, Local, NaiveDate, Utc};
use gpui_kit::SharedString;
use heronite_data::paths::AppPaths;
use heronite_data::{CollectionGame, Library};
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_watch::next_up::{next_up, NextUp};
use heronite_watch::types::Title;
use heronite_watch::youtube::{self, Video};

use super::super::layouts::week_secs;
use super::super::youtube::picture;
use crate::collection::data::played_ago;
use crate::collection::Space;
use crate::fork::watch::{hub, sources};
use crate::images::ArtChains;

/// What a card stands for.
#[derive(Clone)]
pub(super) enum What {
    Game,
    Title(Box<Title>),
    Video(Box<Video>),
}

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
#[derive(Clone, Copy, Default)]
pub(super) struct Week {
    pub played: [f64; 7],
    pub watched: [f64; 7],
}

#[derive(Default)]
pub(super) struct Shown {
    /// The last played or watched first.
    pub cards: Vec<Card>,
    pub week: Week,
}

pub(super) fn load(app: &AppPaths, lib: &Arc<Library>, games: &[Arc<CollectionGame>], today: NaiveDate) -> Shown {
    let art = ArtChains::new(lib.clone());
    let mut cards: Vec<Card> = games.iter().map(|game| of_game(game, &art)).collect();
    let sessions = lib.games.iter().flat_map(|game| game.sessions.iter().flat_map(|sessions| sessions.iter()));
    let mut week = Week { played: week_secs(sessions, today, &Local), ..Week::default() };
    if heronite_watch::available() {
        match heronite_watch::library::library(app, false) {
            Ok(titles) => cards.extend(of_titles(app, Arc::new(titles))),
            Err(error) => log::warn!("home: the titles could not be read: {error:#}"),
        }
        cards.extend(of_videos(app));
        week.watched = hub::week(app, today);
    }
    cards.sort_by_key(|card| std::cmp::Reverse(card.when));
    Shown { cards, week }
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
        art: pictures(art, &game.key),
        what: What::Game,
    }
}

fn of_titles(app: &AppPaths, lib: Arc<Library>) -> Vec<Card> {
    let art = ArtChains::new(lib.clone());
    let titles: Vec<Title> = lib.games.iter().map(|game| heronite_watch::library::title_of_game(game)).collect();
    let by_id: HashMap<&str, (&Arc<CollectionGame>, &Title)> =
        lib.games.iter().zip(&titles).map(|(game, title)| (sources::id(game), (game, title))).collect();
    let card = |next: NextUp| {
        let (game, title) = by_id.get(next.id.as_str())?;
        let (from, _) = by_id.get(next.from.as_str())?;
        Some(Card {
            space: Space::Watch,
            key: game.key.clone().into(),
            name: game.title.clone().into(),
            line: line_of(&next, title).into(),
            when: moment(from.last_played.as_deref()),
            new: next.episode.filter(|_| next.new).and_then(|episode| episode.released),
            seen: sources::seen_part(game),
            art: pictures(&art, &game.key),
            what: What::Title(Box::new((*title).clone())),
        })
    };
    next_up(app, &titles).into_iter().filter_map(card).collect()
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
        art: picture(video),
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
