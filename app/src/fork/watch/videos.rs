//! The YouTube space's rules: what its tabs and shelves hold, and what is said of a
//! video. The screens are the ones of Games and Watch; `docs/YOUTUBE.md`.

use chrono::{DateTime, Local, Utc};
use gpui_kit::SharedString;
use heronite_data::console_theme::ShelfSpec;
use heronite_data::CollectionGame;
use heronite_i18n::{n_, tr, trn};

use super::sources::{self, has_genre, watch_state, WatchState};

/// The sources and shelves only this space has.
pub const NEW: &str = "new";
pub const STARTED: &str = "started";
pub const WATCHED: &str = "watched";
/// What was searched for in all of YouTube: a page of its own.
pub const SEARCH: &str = "search";
/// Stands for a shelf of each channel, as `systems` does for the emulated systems.
pub const CHANNELS: &str = "channels";
const RECENT: &str = "recent";
/// A channel is a video's genre.
const CHANNEL: &str = "genre:";

/// How a grid of videos can be ordered, by the index a filter keeps.
pub const SORT: [&str; 4] = [n_!("Newest"), n_!("A\u{2013}Z"), n_!("Oldest"), n_!("Last seen")];

/// Whether this space can show a tab of `source`.
pub fn has_source(source: &str) -> bool {
    matches!(source, "all" | NEW | STARTED | WATCHED | SEARCH) || source.starts_with(CHANNEL)
}

/// Whether this space can draw the shelf `kind`.
pub fn has_shelf(kind: &str) -> bool {
    matches!(kind, RECENT | NEW | CHANNELS) || kind.starts_with(CHANNEL)
}

/// Whether only this space knows the tab source or shelf `name`.
pub fn is_own(name: &str) -> bool {
    matches!(name, NEW | STARTED | WATCHED | CHANNELS | SEARCH)
}

fn is_started(game: &CollectionGame) -> bool {
    matches!(watch_state(game), WatchState::InProgress { .. })
}

pub fn is_watched(game: &CollectionGame) -> bool {
    watch_state(game) == WatchState::Watched
}

pub fn is_unseen(game: &CollectionGame) -> bool {
    watch_state(game) == WatchState::Unseen
}

/// Whether the video belongs to a tab of `source`; `None` for a source that is not
/// one of this space's.
pub fn in_source(game: &CollectionGame, source: &str) -> Option<bool> {
    Some(match source {
        "all" => true,
        NEW => is_unseen(game),
        STARTED => is_started(game),
        WATCHED => is_watched(game),
        // Which ones they are is the search's to say.
        SEARCH => false,
        _ => has_genre(game, source.strip_prefix(CHANNEL)?),
    })
}

/// The videos of the shelf `kind`: `games` as the library has them, the newest first.
/// `None` for a shelf that is not one of this space's.
pub fn of_shelf<'a>(games: &[&'a CollectionGame], kind: &str) -> Option<Vec<&'a CollectionGame>> {
    let pick = |keep: &dyn Fn(&CollectionGame) -> bool| games.iter().copied().filter(|game| keep(game)).collect::<Vec<_>>();
    Some(match kind {
        RECENT => {
            let mut started = pick(&is_started);
            started.sort_by(|a, b| b.last_played.cmp(&a.last_played));
            started
        }
        NEW => pick(&is_unseen),
        _ => {
            let channel = kind.strip_prefix(CHANNEL)?;
            pick(&|game| has_genre(game, channel))
        }
    })
}

/// A shelf for each channel of `games`, the one with the newest video first, but the
/// ones `shelves` has a place of their own for.
pub fn channel_shelves(games: &[&CollectionGame], shelves: &[ShelfSpec]) -> Vec<ShelfSpec> {
    let mut seen = std::collections::HashSet::new();
    games
        .iter()
        .map(|game| channel(game))
        .filter(|channel| !channel.is_empty() && seen.insert(*channel))
        .map(|channel| format!("{CHANNEL}{channel}"))
        .filter(|kind| !shelves.iter().any(|shelf| shelf.on && shelf.kind == *kind))
        .map(|kind| ShelfSpec::new(&kind, true))
        .collect()
}

/// What the grid is set to for a shelf's last tile: the state (as `kind_label` counts
/// them) and the channel.
pub fn filters_of(shelf: &str) -> (usize, Option<String>) {
    match shelf {
        NEW => (1, None),
        _ => (0, shelf.strip_prefix(CHANNEL).map(str::to_owned)),
    }
}

/// Keeps the videos in the state `kind` counts: all, new or watched.
pub fn retain_state(games: &mut Vec<&CollectionGame>, kind: usize) {
    match kind {
        1 => games.retain(|game| is_unseen(game)),
        2 => games.retain(|game| is_watched(game)),
        _ => {}
    }
}

/// The name of the state `kind` counts.
pub fn state_label(kind: usize) -> &'static str {
    match kind {
        1 => tr!("New"),
        2 => tr!("Watched"),
        _ => tr!("All"),
    }
}

pub fn channel(game: &CollectionGame) -> &str {
    game.metadata.as_ref().and_then(|metadata| metadata.genres.first()).map_or("", String::as_str)
}

/// When it came out, as the lists of videos say it.
pub fn age(game: &CollectionGame) -> Option<String> {
    let extra = game.game.extra.as_ref()?;
    let out = extra.get(heronite_watch::projection::RELEASED_KEY)?.as_str()?;
    Some(ago(DateTime::parse_from_rfc3339(out).ok()?.with_timezone(&Utc)))
}

fn ago(at: DateTime<Utc>) -> String {
    let hours = (Utc::now() - at).num_hours();
    let days = (Local::now().date_naive() - at.with_timezone(&Local).date_naive()).num_days();
    match (hours, days) {
        (..1, _) => tr!("Just now").into(),
        (1.., ..1) => tr!("Today").into(),
        (_, 1) => tr!("Yesterday").into(),
        (_, days @ ..30) => tr!("{days} days ago", days = days),
        (_, days @ ..365) => trn!(days as usize / 30, "{n} month ago", "{n} months ago"),
        (_, days) => trn!(days as usize / 365, "{n} year ago", "{n} years ago"),
    }
}

fn length(game: &CollectionGame) -> Option<String> {
    sources::runtime_minutes(game).map(heronite_data::collection::format_playtime_minutes)
}

/// What is said of a video beside its channel: when it came out, how long it is, and
/// whether it was watched.
pub fn facts(game: &CollectionGame) -> Vec<String> {
    let state = match watch_state(game) {
        WatchState::Watched => Some(tr!("Watched").to_owned()),
        WatchState::InProgress { percent: Some(percent) } => Some(tr!("{percent}% watched", percent = percent)),
        _ => None,
    };
    [age(game), length(game), state].into_iter().flatten().collect()
}

/// The same with their names, for a layout that puts one over each.
pub fn named_facts(game: &CollectionGame) -> Vec<(&'static str, String)> {
    let channel = Some(channel(game)).filter(|channel| !channel.is_empty()).map(|channel| (tr!("Channel"), channel.to_owned()));
    let age = age(game).map(|age| (tr!("Published"), age));
    let length = length(game).map(|length| (tr!("Length"), length));
    [channel, age, length].into_iter().flatten().collect()
}

/// How many there are, in words.
pub fn count(n: usize) -> String {
    trn!(n, "{n} video", "{n} videos")
}

/// The head of an empty screen and the line under it.
pub fn nothing_here(signed_in: bool, problem: Option<&str>) -> (SharedString, SharedString) {
    if !signed_in {
        return (tr!("Not signed in").into(), tr!("Sign in to YouTube under Settings \u{2192} Watch \u{2192} Accounts.").into());
    }
    match problem {
        Some(problem) => (tr!("YouTube did not answer").into(), problem.to_owned().into()),
        None => (tr!("No videos yet").into(), tr!("The new videos of the channels your account follows show here.").into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shelfs_last_tile_opens_the_grid_on_the_same_videos() {
        assert_eq!(filters_of("genre:Some Channel"), (0, Some("Some Channel".to_owned())));
        assert_eq!(filters_of(NEW), (1, None));
        assert_eq!(filters_of(RECENT), (0, None));
    }

    #[test]
    fn an_old_video_is_counted_in_months_and_years() {
        let before = |days: i64| ago(Utc::now() - chrono::Duration::days(days));
        assert_eq!([12, 45, 340, 400, 2200].map(before), ["12 days ago", "1 month ago", "11 months ago", "1 year ago", "6 years ago"]);
    }

    #[test]
    fn what_the_games_have_is_not_here() {
        for source in ["installed", "favourites", "type:movie", "shelf", "status:playing"] {
            assert!(!has_source(source), "{source}");
        }
        assert!(has_source("genre:Some Channel") && has_shelf("genre:Some Channel"));
        assert!(!has_shelf("statuses") && !has_shelf(WATCHED));
    }
}
