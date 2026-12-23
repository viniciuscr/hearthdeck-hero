//! The film page's focus routing, as plain numbers: how many marks a title
//! draws, and which mark, episode or card a press lands on.
//!
//! Fork-owned (`docs/WATCH-PAGE.md`, Phase 2). Nothing here draws or reads a
//! record, so it is tested without a window, and the page's render and pad
//! handler take their answers from the same functions, so they cannot disagree.

use crate::collection::watch_personal::Flag;
use crate::console::list::Row;

use super::Mark;

/// How many marks the row draws: the watched one when the page draws it, then
/// the two flags. Every title has the two flags, so the count is at least two.
/// Reads no record, so the pad can ask it on every press.
///
/// Its argument is `watched_mark`'s answer, and the render asks the same function
/// for the marks it draws: one predicate, so a press cannot land on the icon
/// beside the one it shows.
pub(super) fn marks_len(watched: bool) -> usize {
    usize::from(watched) + Flag::ALL.len()
}

/// The mark at `index` of the row, for a title whose watched mark is (or is not)
/// drawn: read back from the same order `watch_marks` draws.
pub(super) fn mark_at(index: usize, watched: bool) -> Option<Mark> {
    let row: &[Mark] = if watched { &[Mark::Watched, Mark::Watchlist, Mark::Favourite] } else { &[Mark::Watchlist, Mark::Favourite] };
    row.get(index).copied()
}

/// The episode of the row the list is on, when that row is an episode: the
/// card follows the focus.
pub(super) fn focused_episode(rows: &[Row], focus: usize) -> Option<usize> {
    rows.get(focus)?.id.strip_prefix("episode:")?.parse().ok()
}

/// The card a press on a rail opens: the one the focus is on, `None` when the
/// rail holds fewer cards than the focus (a title the library lost mid-render).
/// The render, the focus count and the press read the same list, so this cannot
/// name a card that was not drawn.
pub(super) fn rail_press(len: usize, focus: usize) -> Option<usize> {
    (focus < len).then_some(focus)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_nobody_has_played_still_draws_the_two_flags() {
        assert_eq!(marks_len(false), Flag::ALL.len());
        assert_eq!(marks_len(true), Flag::ALL.len() + 1);
        assert_eq!(mark_at(0, false), Some(Mark::Watchlist));
        assert_eq!(mark_at(0, true), Some(Mark::Watched));
        assert_eq!(mark_at(usize::MAX, true), None);
    }

    #[test]
    fn only_an_episode_row_names_an_episode() {
        let rows = vec![Row::action("episode:3", "Episode 4"), Row::action("primary", "Play")];
        assert_eq!(focused_episode(&rows, 0), Some(3));
        assert_eq!(focused_episode(&rows, 1), None, "a row that is not an episode names none");
        assert_eq!(focused_episode(&rows, 9), None, "a focus past the list names none");
    }

    #[test]
    fn the_picker_lists_a_season_choice_and_episode_rows() {
        // The two row kinds `watch_rows` builds for a series.
        let season = Row::choice("season", "Season", vec!["Season 1".into()], 0);
        let episode = Row::action("episode:3", "Episode 4");
        let rows = [season, episode];
        assert_eq!(rows[0].id.as_ref(), "season", "the picker's first row is the season, not a playable row");
        assert_eq!(focused_episode(&rows, 0), None, "a season row names no episode");
        assert_eq!(focused_episode(&rows, 1), Some(3), "an episode row names the episode it plays");
    }

    #[test]
    fn a_press_on_a_rail_opens_only_a_card_that_was_drawn() {
        assert_eq!(rail_press(3, 0), Some(0));
        assert_eq!(rail_press(3, 2), Some(2), "the last drawn card opens");
        assert_eq!(rail_press(3, 3), None, "a focus past the list opens nothing");
        assert_eq!(rail_press(0, 0), None, "an empty rail opens nothing");
    }
}
