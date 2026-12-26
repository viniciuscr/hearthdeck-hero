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

use super::super::layouts::week_secs;
use crate::collection::data::played_ago;
use crate::collection::Space;
use crate::fork::watch::{hub, sources};
use crate::images::ArtChains;

/// A game or a title to go on with.
#[derive(Clone)]
pub(super) struct Card {
    pub space: Space,
    /// Its key in its library.
    pub key: SharedString,
    pub name: SharedString,
    /// When it was played, or the episode it goes on with.
    pub line: SharedString,
    pub when: Option<DateTime<Utc>>,
    /// The day its new episode came out.
    pub new: Option<String>,
    /// How far it was seen.
    pub seen: Option<f32>,
    pub art: Vec<ImageRef>,
    /// `None` for a game.
    pub title: Option<Title>,
}

impl Card {
    /// One name for it over both spaces.
    pub fn id(&self) -> String {
        format!("{:?}:{}", self.space, self.key)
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
        title: None,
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
            title: Some((*title).clone()),
        })
    };
    next_up(app, &titles).into_iter().filter_map(card).collect()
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
