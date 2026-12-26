//! The YouTube page: a grid of wide pictures under three tabs — what is new, what was
//! left part-way, and what was watched here.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::paths::AppPaths;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_watch::youtube::{self, Feed, Seen, Version, Video};

use super::super::layouts::body_width;
use super::super::tile::{focus_frame, seen_bar};
use crate::console::kit::{self, u};
use crate::console::pointer;
use crate::console::{hint, look, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::services::widgets::Covers;
use crate::theme;

pub(super) const TOP: f32 = 92.;
pub(super) const SIDE: f32 = 46.;
const BOTTOM: f32 = 66.;
const GAP: f32 = 22.;
const COLS: usize = 4;
/// The two lines under a picture.
const WORDS: f32 = 74.;
/// How often what is due is looked at, and the account asked again at the most.
const TICK: Duration = Duration::from_secs(30);
const ASK_AGAIN: Duration = Duration::from_secs(10 * 60);
/// The most videos watched that are listed.
const WATCHED: usize = 100;

pub(super) enum YoutubeEvent {
    Play(Video),
    /// Nobody is signed in: to Settings.
    Accounts,
    Failed(SharedString),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    New,
    Started,
    Watched,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::New, Tab::Started, Tab::Watched];

    fn label(self) -> &'static str {
        match self {
            Tab::New => tr!("New"),
            Tab::Started => tr!("Continue"),
            Tab::Watched => tr!("Watched"),
        }
    }

    fn next(self, forward: bool) -> Self {
        let at = Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0);
        Self::ALL[(at + if forward { 1 } else { Self::ALL.len() - 1 }) % Self::ALL.len()]
    }
}

#[derive(Default)]
struct Shown {
    signed_in: bool,
    asked: bool,
    lists: [Vec<(Video, Option<f32>)>; 3],
}

impl Shown {
    fn of(feed: &Feed, seen: &BTreeMap<String, Seen>, signed_in: bool) -> Self {
        let mut watched: Vec<&Seen> = seen.values().filter(|seen| seen.finished).collect();
        watched.sort_by_key(|seen| std::cmp::Reverse(seen.at));
        Self {
            signed_in,
            asked: feed.asked.is_some(),
            lists: [
                youtube::unseen(feed, seen).map(|video| (video.clone(), None)).collect(),
                youtube::started(seen).into_iter().map(|seen| (seen.video.clone(), seen.part())).collect(),
                watched.into_iter().take(WATCHED).map(|seen| (seen.video.clone(), None)).collect(),
            ],
        }
    }
}

pub(super) struct YoutubeView {
    app: AppPaths,
    shown: Option<Shown>,
    /// What `shown` was read from.
    stamp: Option<Version>,
    loading: bool,
    asking: bool,
    asked_at: Option<Instant>,
    tab: Tab,
    focus: usize,
    /// The first row drawn: it follows the focus.
    row: usize,
    covers: Covers,
}

impl EventEmitter<YoutubeEvent> for YoutubeView {}

impl YoutubeView {
    pub(super) fn new(data: DataPaths, app: AppPaths, cx: &mut Context<Self>) -> Self {
        let covers = Covers::new(&data, &app, cx, |this: &mut Self| &mut this.covers);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        })
        .detach();
        Self { app, shown: None, stamp: None, loading: false, asking: false, asked_at: None, tab: Tab::New, focus: 0, row: 0, covers }
    }

    /// Reads the lists again when a file changed, and asks the account when it is time.
    fn ensure(&mut self, cx: &mut Context<Self>) {
        let stamp = youtube::version(&self.app);
        if !self.loading && self.stamp != Some(stamp) {
            (self.stamp, self.loading) = (Some(stamp), true);
            let app = self.app.clone();
            cx.spawn(async move |this, cx| {
                let shown = cx
                    .background_spawn(async move { Shown::of(&youtube::kept(&app), &youtube::seen(&app), youtube::signed_in(&app)) })
                    .await;
                this.update(cx, |this, cx| {
                    this.loading = false;
                    let first = this.shown.is_none();
                    this.shown = Some(shown);
                    // Nothing new, but something left half-way: that is what is wanted.
                    if first && this.list().is_empty() && this.shown.as_ref().is_some_and(|shown| !shown.lists[1].is_empty()) {
                        this.tab = Tab::Started;
                    }
                    this.focus = this.focus.min(this.list().len().saturating_sub(1));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        if self.shown.is_some() && self.asked_at.is_none_or(|at| at.elapsed() >= ASK_AGAIN) {
            self.ask(false, cx);
        }
    }

    fn ask(&mut self, now: bool, cx: &mut Context<Self>) {
        if self.asking {
            return;
        }
        (self.asking, self.asked_at) = (true, Some(Instant::now()));
        let app = self.app.clone();
        cx.spawn(async move |this, cx| {
            let answer = cx.background_spawn(async move { youtube::refresh(&app, now) }).await;
            this.update(cx, |this, cx| {
                this.asking = false;
                // The account may have changed though no list did.
                this.stamp = None;
                if let Err(error) = answer {
                    log::warn!("youtube: {error:#}");
                    // The list on screen stands; only who waits for one has to know.
                    if now || this.shown.as_ref().is_some_and(|shown| !shown.asked) {
                        cx.emit(YoutubeEvent::Failed(format!("{error:#}").into()));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn list(&self) -> &[(Video, Option<f32>)] {
        self.shown.as_ref().map_or(&[][..], |shown| shown.lists[self.tab as usize].as_slice())
    }

    fn signed_out(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| !shown.signed_in)
    }

    fn turn(&mut self, tab: Tab) {
        (self.tab, self.focus, self.row) = (tab, 0, 0);
    }

    pub(super) fn pad(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        cx.notify();
        match pad {
            Pad::LB | Pad::RB => self.turn(self.tab.next(pad == Pad::RB)),
            Pad::Left | Pad::Right | Pad::Up | Pad::Down => self.focus = step(self.focus, self.list().len(), pad),
            Pad::A => self.press(cx),
            Pad::X => self.mark(cx),
            Pad::Y if !self.signed_out() => self.ask(true, cx),
            _ => return false,
        }
        true
    }

    fn press(&mut self, cx: &mut Context<Self>) {
        match self.list().get(self.focus) {
            Some((video, _)) => cx.emit(YoutubeEvent::Play(video.clone())),
            None if self.signed_out() => cx.emit(YoutubeEvent::Accounts),
            None => {}
        }
    }

    /// Watched elsewhere, or not wanted; in Watched, taken back.
    fn mark(&mut self, cx: &mut Context<Self>) {
        let Some((video, _)) = self.list().get(self.focus) else { return };
        if let Err(error) = youtube::mark(&self.app, video, self.tab != Tab::Watched) {
            cx.emit(YoutubeEvent::Failed(format!("{error:#}").into()));
        }
    }

    pub(super) fn hints(&self) -> Vec<Hint> {
        let mut hints = Vec::new();
        if !self.list().is_empty() {
            hints.push(hint(Btn::A, tr!("Play")));
            hints.push(hint(Btn::X, if self.tab == Tab::Watched { tr!("Not watched") } else { tr!("Mark as watched") }));
        } else if self.signed_out() {
            hints.push(hint(Btn::A, tr!("Settings")));
        }
        if !self.signed_out() {
            hints.push(hint(Btn::Y, tr!("Refresh")));
        }
        hints.push(hint(Btn::Bumpers, tr!("Tabs")));
        hints
    }

    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let pill = |tab: Tab| {
            let on = tab == self.tab;
            div()
                .id(tab.label())
                .px(u(16.))
                .py(u(7.))
                .rounded_full()
                .text_size(u(16.))
                .text_color(if on { theme::text_primary() } else { theme::text_muted() })
                .when(on, |d| d.bg(kit::ink(0.16)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.turn(tab);
                        cx.notify();
                    }),
                )
                .child(tab.label())
        };
        div()
            .absolute()
            .top_0()
            .left(u(SIDE))
            .h(u(TOP))
            .flex()
            .items_center()
            .gap(u(8.))
            .child(kit::title("YouTube", 34.).mr(u(18.)))
            .children(Tab::ALL.map(pill))
            .when(self.asking, |d| {
                d.child(div().ml(u(12.)).text_size(u(14.)).text_color(theme::text_muted()).child(tr!("Refreshing\u{2026}")))
            })
    }

    fn nothing(&self) -> Div {
        let asked = self.shown.as_ref().is_some_and(|shown| shown.asked);
        let (title, body) = match self.tab {
            _ if self.signed_out() && self.tab == Tab::New => (
                tr!("Nobody is signed in"),
                tr!("Connect YouTube in Settings, under Watch, Accounts, to see the new videos of the channels you follow."),
            ),
            Tab::New if !asked && self.asking => (tr!("Reading your channels\u{2026}"), tr!("The first time takes a moment.")),
            Tab::New if !asked => (tr!("Your channels were not read yet"), tr!("Press Y to try again.")),
            Tab::New => (tr!("Nothing new"), tr!("You are up to date with the channels you follow.")),
            Tab::Started => (tr!("Nothing left half-way"), tr!("A video you stop in the middle waits here.")),
            Tab::Watched => (tr!("Nothing watched yet"), tr!("What you watch on YouTube here is listed on this page.")),
        };
        div().absolute().inset_0().flex().items_center().justify_center().child(kit::empty(Icon::BrandYouTube, title, body))
    }
}

/// Where a press leads in a grid of `len`. A row that ends early is entered at its end.
fn step(at: usize, len: usize, pad: Pad) -> usize {
    let last = len.saturating_sub(1);
    match pad {
        Pad::Left if !at.is_multiple_of(COLS) => at - 1,
        Pad::Right if at % COLS + 1 < COLS => (at + 1).min(last),
        Pad::Up if at >= COLS => at - COLS,
        Pad::Down if at / COLS < last / COLS => (at + COLS).min(last),
        _ => at,
    }
}

/// How long ago, in the words the lists use.
fn ago(at: DateTime<Utc>) -> String {
    let hours = (Utc::now() - at).num_hours();
    let days = (Local::now().date_naive() - at.with_timezone(&Local).date_naive()).num_days();
    match (hours, days) {
        (..1, _) => tr!("Just now").into(),
        (1.., ..1) => tr!("Today").into(),
        (_, 1) => tr!("Yesterday").into(),
        (_, days) => tr!("{days} days ago", days = days),
    }
}

/// `12:05`, or `1:02:03`.
fn length(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The picture of a video, for the image loader.
pub(in crate::collection::console) fn picture(video: &Video) -> Vec<ImageRef> {
    if video.picture.is_empty() {
        return Vec::new();
    }
    vec![ImageRef::Url(video.picture.clone())]
}

impl Render for YoutubeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.covers.drop_evicted(window);
        self.ensure(cx);
        let (vw, vh) = (body_width(window), f32::from(crate::ui::content_size(window).height) / kit::scale());
        let w = (vw - 2. * SIDE - GAP * (COLS - 1) as f32) / COLS as f32;
        let h = w * 9. / 16.;
        let each = h + WORDS + GAP;
        let rows = (((vh - TOP - BOTTOM + GAP) / each) as usize).max(1);
        let at = self.focus / COLS;
        self.row = self.row.clamp((at + 1).saturating_sub(rows), at);

        let round = u(look::tile_radius());
        let mut tiles = Vec::new();
        // One row more than fits: it says that the page goes on.
        let drawn: Vec<(usize, Video, Option<f32>)> = self
            .list()
            .iter()
            .enumerate()
            .skip(self.row * COLS)
            .take((rows + 1) * COLS)
            .map(|(i, (video, part))| (i, video.clone(), *part))
            .collect();
        for (i, video, part) in drawn {
            let on = i == self.focus;
            let art = self.covers.get_art(&video.id, &picture(&video), w * kit::scale(), h * kit::scale(), window.scale_factor());
            let time = video.seconds.map(length).or_else(|| video.live.then(|| tr!("Live").to_owned()));
            let face = div()
                .relative()
                .size_full()
                .rounded(round)
                .overflow_hidden()
                .bg(kit::ink(0.08))
                .children(art.map(|art| img(art).absolute().inset_0().size_full().object_fit(ObjectFit::Cover).rounded(round)))
                .children(time.map(|time| {
                    div()
                        .absolute()
                        .right(u(8.))
                        .bottom(u(if part.is_some() { 18. } else { 8. }))
                        .px(u(6.))
                        .py(u(2.))
                        .rounded(u(4.))
                        .bg(theme::black_a(0.78))
                        .text_size(u(12.))
                        .text_color(white())
                        .child(time)
                }))
                .children(part.map(|part| seen_bar(part, 0.)));
            let words = div()
                .absolute()
                .left_0()
                .right_0()
                .top(u(h + 14.))
                .flex()
                .flex_col()
                .gap(u(3.))
                .child(
                    div()
                        .truncate()
                        .text_size(u(16.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_primary())
                        .child(video.title.clone()),
                )
                .child(div().truncate().text_size(u(13.5)).text_color(theme::text_muted()).child(format!(
                    "{} \u{b7} {}",
                    video.by,
                    ago(video.published)
                )));
            let frame = focus_frame(SharedString::from(format!("yt-{}", video.id)), on, w, h, face);
            tiles.push((
                on,
                div()
                    .absolute()
                    .left(u(SIDE + (i % COLS) as f32 * (w + GAP)))
                    .top(u(TOP + (i / COLS - self.row) as f32 * each))
                    .w(u(w))
                    .h(u(h))
                    .on_mouse_move(cx.listener(move |this, _, window, cx| {
                        if this.focus != i && pointer::take_hover(window) {
                            this.focus = i;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.focus = i;
                            this.press(cx);
                            cx.notify();
                        }),
                    )
                    .child(frame)
                    .child(words),
            ));
        }
        // The focused one grows over its neighbours: it is drawn last.
        tiles.sort_by_key(|(on, _)| *on);
        let nothing = (self.shown.is_some() && tiles.is_empty()).then(|| self.nothing());
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .children(nothing)
            .children(tiles.into_iter().map(|(_, tile)| tile))
            .child(self.tabs(cx))
    }
}

#[cfg(test)]
mod tests {
    // By name: gpui has a `test` of its own.
    use super::{length, step, Pad, Shown, Tab};
    use chrono::Utc;
    use heronite_watch::youtube::{Feed, Seen, Video};

    fn video(id: &str) -> Video {
        Video {
            id: id.into(),
            title: id.into(),
            channel: "UCexample".into(),
            by: "Example Channel".into(),
            published: Utc::now(),
            picture: String::new(),
            seconds: Some(600),
            live: false,
        }
    }

    #[test]
    fn a_video_is_under_one_tab() {
        let feed = Feed { videos: vec![video("new"), video("half"), video("done")], ..Feed::default() };
        let seen = |id: &str, finished| {
            (id.to_owned(), Seen { video: video(id), position_ms: 240_000, duration_ms: 600_000, finished, at: Utc::now() })
        };
        let shown = Shown::of(&feed, &[seen("half", false), seen("done", true)].into(), true);
        let ids = shown.lists.each_ref().map(|list| list.iter().map(|(video, _)| video.id.as_str()).collect::<Vec<_>>());
        assert_eq!(ids, [vec!["new"], vec!["half"], vec!["done"]]);
        assert_eq!(shown.lists[1][0].1, Some(0.4));
    }

    #[test]
    fn the_focus_stays_in_the_grid() {
        // Six videos: a row of four and one of two.
        assert_eq!(step(3, 6, Pad::Right), 3);
        assert_eq!(step(4, 6, Pad::Left), 4);
        assert_eq!(step(3, 6, Pad::Down), 5, "a short row is entered at its end");
        assert_eq!(step(5, 6, Pad::Down), 5);
        assert_eq!(step(5, 6, Pad::Right), 5);
        assert_eq!(step(5, 6, Pad::Up), 1);
        assert_eq!(step(0, 0, Pad::Down), 0);
    }

    #[test]
    fn the_tabs_go_round_and_a_length_reads_like_a_clock() {
        assert_eq!(Tab::New.next(false), Tab::Watched);
        assert_eq!(Tab::Watched.next(true), Tab::New);
        assert_eq!((length(725), length(3723)), ("12:05".into(), "1:02:03".into()));
    }
}
