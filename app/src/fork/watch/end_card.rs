//! What the card in the corner says once a film or an episode ends: upstream's
//! session card (`console/session_card.rs`), with the words Watch has for it.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::collection::format_playtime_minutes;
use heronite_i18n::{tr, trn};
use heronite_watch::ending::{Ending, LastTime};

use crate::console::kit::{self, u};
use crate::theme;

/// How many insights fit the line.
const INSIGHTS: usize = 3;

/// A shorter time away than this is not worth saying.
const AWAY: usize = 3;

/// The card's height: it holds more lines than a game's.
pub const HEIGHT: f32 = 148.;

/// A playback that ended, as the card tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    /// The Collection key.
    pub key: String,
    /// The film, or the show and its episode.
    pub title: String,
    pub ending: Ending,
    /// What comes after it, already worded.
    pub next: Option<String>,
}

/// The first line: how it ended.
fn headline(ending: &Ending) -> String {
    match (ending.ended, ending.series, ending.percent) {
        (true, true, _) => tr!("Episode finished").into(),
        (true, false, _) => tr!("Film finished").into(),
        (false, _, Some(percent)) => tr!("Stopped at {percent}%", percent),
        (false, _, None) => tr!("Session ended").into(),
    }
}

fn time(seconds: u64) -> String {
    if seconds < 60 {
        tr!("<1m").into()
    } else {
        format_playtime_minutes(seconds / 60)
    }
}

/// The times: this session with its episodes when it had several, what is left of
/// what was stopped, and the title's total when that is more than this session.
fn figures(ending: &Ending) -> Vec<(String, &'static str)> {
    let mut figures = Vec::new();
    if ending.in_a_row > 1 {
        figures.push((ending.in_a_row.to_string(), tr!("episodes")));
    }
    figures.push((time(ending.seconds), tr!("this session")));
    if !ending.ended && ending.left_seconds >= 60 {
        figures.push((time(ending.left_seconds), tr!("left")));
    }
    if ending.total_seconds >= ending.seconds + 60 {
        figures.push((time(ending.total_seconds), tr!("total")));
    }
    figures
}

/// What is worth saying about it, the most telling first.
fn insights(ending: &Ending) -> Vec<String> {
    let mut lines = Vec::new();
    match ending.episodes {
        Some((seen, all)) if ending.series && seen >= all => lines.push(tr!("Every episode watched").into()),
        Some((seen, all)) if ending.series && seen > 0 => lines.push(tr!("{seen} of {all} episodes watched", seen, all)),
        _ => {}
    }
    if ending.series && ending.today > ending.in_a_row.max(1) {
        lines.push(trn!(ending.today, "{n} episode today", "{n} episodes today"));
    }
    if !ending.series && ending.ended && ending.sittings > 1 {
        lines.push(trn!(ending.sittings, "Seen in {n} sitting", "Seen in {n} sittings"));
    }
    if let Some(days) = ending.away_days.filter(|days| *days >= AWAY) {
        lines.push(trn!(days, "Back after {n} day", "Back after {n} days"));
    }
    if ending.series && ending.streak > 1 {
        lines.push(trn!(ending.streak, "{n} day in a row", "{n} days in a row"));
    }
    lines.truncate(INSIGHTS);
    lines
}

/// The card's words, in place of a game's.
pub fn words(story: &Story) -> Div {
    let ending = &story.ending;
    let line = |text: String, size: f32| div().text_size(u(size)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(text);
    let mut times = div().flex().items_baseline().gap(u(10.));
    for (index, (value, label)) in figures(ending).into_iter().enumerate() {
        if index > 0 {
            times = times.child(div().text_size(u(15.)).text_color(theme::text_dim()).child("·"));
        }
        times = times.child(
            div()
                .flex()
                .items_baseline()
                .gap(u(6.))
                .flex_none()
                .child(div().text_size(u(17.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(value))
                .child(div().text_size(u(13.)).text_color(theme::text_muted()).child(label)),
        );
    }
    let told = insights(ending);
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .gap(u(3.))
        .child(line(headline(ending), 13.).text_color(theme::text_muted()))
        .child(line(story.title.clone(), 19.).font_weight(theme::W_BOLD).text_color(theme::text_primary()))
        .children(ending.percent.filter(|_| !ending.ended).map(|percent| {
            div()
                .my(u(3.))
                .h(u(4.))
                .w_full()
                .rounded(u(2.))
                .bg(kit::ink(0.16))
                .child(div().h_full().w(relative(f32::from(percent) / 100.)).rounded(u(2.)).bg(theme::console_focus()))
        }))
        .child(times)
        .when(!told.is_empty(), |words| words.child(line(told.join(" · "), 13.).text_color(theme::text_muted())))
        .children(story.next.clone().map(|next| line(next, 13.).text_color(theme::text_primary())))
}

/// The same words between two episodes, on the screen the next one starts from:
/// what was watched so far, until its picture is up. That screen has the title's
/// art and says what is next.
pub fn recap(story: &Story) -> Div {
    panel(words(&Story { next: None, ..story.clone() }))
}

/// What the same place says to a person who comes back to a series: the episode
/// about to play, when the last one was, and how far along they are.
pub fn reminder(last: &LastTime) -> Div {
    let (first, rest) = reminded(last);
    panel(
        div()
            .flex()
            .flex_col()
            .gap(u(3.))
            .child(div().text_size(u(19.)).font_weight(theme::W_BOLD).text_color(theme::text_primary()).child(first))
            .children(rest.into_iter().map(|line| div().text_size(u(15.)).text_color(theme::text_muted()).child(line))),
    )
}

fn reminded(last: &LastTime) -> (String, Vec<String>) {
    let mut when = match last.days {
        0 => tr!("Last watched today").to_owned(),
        1 => tr!("Last watched yesterday").to_owned(),
        days => trn!(days, "Last watched {n} day ago", "Last watched {n} days ago"),
    };
    let starting = last.starting.as_ref().map(|(season, number, _)| (*season, *number));
    // The same episode again needs saying once.
    if let Some((season, number)) = last.episode.filter(|episode| Some(*episode) != starting) {
        when.push_str(&format!(" · S{season}E{number}"));
    }
    let mut second = Vec::new();
    if let Some((seen, all)) = last.episodes.filter(|(seen, _)| *seen > 0) {
        second.push(tr!("{seen} of {all} episodes watched", seen, all));
    }
    if last.total_seconds >= 60 {
        second.push(tr!("{time} total", time = time(last.total_seconds)));
    }
    let far = Some(second.join(" · ")).filter(|line| !line.is_empty());
    match &last.starting {
        Some((season, number, name)) => {
            let name = Some(name).filter(|name| !name.is_empty()).map(|name| format!(" · {name}")).unwrap_or_default();
            (format!("S{season}E{number}{name}"), std::iter::once(when).chain(far).collect())
        }
        None => (when, far.into_iter().collect()),
    }
}

fn panel(content: Div) -> Div {
    div().absolute().top(u(68.)).right(u(28.)).w(u(500.)).max_w(relative(0.9)).child(
        div()
            .w_full()
            .px(u(20.))
            .py(u(16.))
            .rounded(u(14.))
            .bg(Rgba { a: 0.72, ..theme::console_sidebar() })
            .border_1()
            .border_color(kit::ink(0.12))
            .child(content),
    )
}

#[cfg(test)]
mod tests {
    // By name: gpui has a `test` of its own.
    use super::{figures, headline, insights, reminded, Ending, LastTime};

    fn stopped() -> Ending {
        Ending { seconds: 1800, total_seconds: 1800, percent: Some(43), left_seconds: 2400, sittings: 1, streak: 1, ..Default::default() }
    }

    #[test]
    fn a_series_come_back_to_says_what_starts_and_where_it_was_left() {
        let far = "5 of 12 episodes watched · 4h 10m total";
        let last = LastTime { days: 6, episode: Some((1, 4)), total_seconds: 15_000, episodes: Some((5, 12)), starting: None };
        assert_eq!(reminded(&last), ("Last watched 6 days ago · S1E4".to_owned(), vec![far.to_owned()]));
        let next = LastTime { days: 1, starting: Some((1, 5, "The Fifth".into())), ..last.clone() };
        assert_eq!(reminded(&next), ("S1E5 · The Fifth".to_owned(), vec!["Last watched yesterday · S1E4".to_owned(), far.to_owned()]));
        let again = LastTime { days: 0, starting: Some((1, 4, String::new())), ..last };
        assert_eq!(reminded(&again), ("S1E4".to_owned(), vec!["Last watched today".to_owned(), far.to_owned()]));
    }

    #[test]
    fn a_film_left_part_way_says_where_and_how_much_is_left() {
        let ending = stopped();
        assert_eq!(headline(&ending), "Stopped at 43%");
        assert_eq!(figures(&ending), [("30m".to_owned(), "this session"), ("40m".to_owned(), "left")]);
        assert!(insights(&ending).is_empty(), "a first evening has nothing to compare with");
    }

    #[test]
    fn a_film_that_ended_says_how_it_was_seen() {
        let ending = Ending { ended: true, percent: Some(97), total_seconds: 7200, sittings: 3, streak: 4, ..stopped() };
        assert_eq!(headline(&ending), "Film finished");
        assert_eq!(figures(&ending), [("30m".to_owned(), "this session"), ("2h".to_owned(), "total")]);
        assert_eq!(insights(&ending), ["Seen in 3 sittings"], "a streak is a series' own");
    }

    #[test]
    fn episodes_in_a_row_are_said_once() {
        let ending = Ending { ended: true, series: true, seconds: 8100, total_seconds: 8100, in_a_row: 3, today: 3, ..stopped() };
        assert_eq!(figures(&ending), [("3".to_owned(), "episodes"), ("2h 15m".to_owned(), "this session")],);
        assert!(insights(&ending).is_empty(), "today's three are those");
        assert_eq!(insights(&Ending { today: 4, ..ending }), ["4 episodes today"]);
    }

    #[test]
    fn a_series_says_how_far_along_it_is() {
        let ending = Ending { ended: true, series: true, episodes: Some((5, 12)), today: 2, sittings: 3, ..stopped() };
        assert_eq!(headline(&ending), "Episode finished");
        assert_eq!(insights(&ending), ["5 of 12 episodes watched", "2 episodes today"]);
        let again = Ending { today: 1, streak: 4, away_days: Some(1), ..ending.clone() };
        assert_eq!(insights(&again), ["5 of 12 episodes watched", "4 days in a row"]);
        let back = Ending { today: 1, away_days: Some(6), ..ending.clone() };
        assert_eq!(insights(&back), ["5 of 12 episodes watched", "Back after 6 days"]);
        assert_eq!(insights(&Ending { episodes: Some((12, 12)), today: 1, ..ending }), ["Every episode watched"]);
    }
}
