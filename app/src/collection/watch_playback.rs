//! Watch playback in the Collection: the streams of the focused title, the
//! one Play starts and the mpv session behind it.
//!
//! Fork-owned like `console/watch_panel.rs`. The protocol and the player live
//! in `crates/watch`; this module only turns them into view state, rows and
//! sections, and keeps the blocking work off the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use futures::channel::mpsc::unbounded;
use futures::StreamExt;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::paths::AppPaths;
use heronite_data::CollectionGame;
use heronite_i18n::{tr, trn};
use heronite_watch::continuing::GoesOn;
use heronite_watch::metadata::{Episode, SeasonEntry, TitleDetails, TitleRef};
use heronite_watch::playback::Moment;
use heronite_watch::types::StreamChoice;

use super::watch_service::Wanted;
use super::CollectionView;
use crate::console::list::{ListNav, Row};
use crate::console::Pad;
use crate::fork::watch::end_card::Story;
use crate::icons::Icon;
use crate::theme;
use crate::ui::icon;

/// How many times a page's set is written before the page gives up on it.
const RAILS_TRIES: u8 = 3;

/// What a page's rails should do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RailStep {
    /// A keep, or the load it asked for, is in flight.
    Wait,
    /// Every title the page has is in the library.
    Done,
    /// Keep the page's whole set.
    Keep { missing: usize },
    /// Written [`RAILS_TRIES`] times and the library still lacks titles.
    Failed { missing: usize },
}

/// Where a page's rails stand: which page, the attempts so far, and the keep or
/// load in flight.
///
/// Extracted from the view so it can be tested without a window: both dead ends
/// an independent review found lived here — a failed keep that looked like a new
/// page (so the count restarted on every render), and a failed load that left the
/// "reload on its way" latch set for ever.
#[derive(Default)]
pub(super) struct Rails {
    /// The page whose titles were asked for, recorded when the page is entered
    /// and **whatever the outcome**: a failed ask is not a new page.
    page: Option<String>,
    tries: u8,
    /// A keep is on its way out.
    loading: bool,
    /// The keep was written and the load it asked for is on its way.
    waiting: bool,
    /// The wait (or the failure) has been said once.
    spoken: bool,
    failed: bool,
    /// Nothing more is coming for this page: what is still missing (hidden by
    /// the person, or given up on) is left out instead of waited for.
    settled: bool,
    /// The ids the projection held when the page was entered: a title the person
    /// **hid** is still kept, so it must not read as missing for ever.
    held: std::collections::HashSet<String>,
}

impl Rails {
    /// The page in view; `true` when it is a new one (its attempts start over,
    /// and `held` is read — once per page, never per frame).
    fn enter(&mut self, page: &str, held: impl FnOnce() -> std::collections::HashSet<String>) -> bool {
        if self.page.as_deref() == Some(page) {
            return false;
        }
        self.page = Some(page.to_owned());
        self.tries = 0;
        self.loading = false;
        self.waiting = false;
        self.spoken = false;
        self.failed = false;
        self.settled = false;
        self.held = held();
        true
    }

    fn step(&self, missing: usize) -> RailStep {
        if self.loading || self.waiting {
            return RailStep::Wait;
        }
        if missing == 0 {
            return RailStep::Done;
        }
        if self.tries >= RAILS_TRIES {
            return RailStep::Failed { missing };
        }
        RailStep::Keep { missing }
    }

    /// Says the current wait or failure once: `true` the first time.
    fn speak(&mut self) -> bool {
        if self.spoken {
            return false;
        }
        self.spoken = true;
        true
    }

    fn spoke(&self) -> bool {
        self.spoken
    }

    fn say(&mut self) {
        self.spoken = true;
    }

    /// A keep is on its way out (one attempt counted).
    fn began(&mut self) {
        self.tries = self.tries.saturating_add(1);
        self.loading = true;
        self.failed = false;
        self.settled = false;
        self.spoken = false;
    }

    /// The keep was written; the load it asked for is on its way.
    fn kept(&mut self) {
        self.loading = false;
        self.waiting = true;
    }

    fn keep_failed(&mut self) {
        self.loading = false;
        self.failed = true;
    }

    /// The load landed: a still-missing title may be asked for again.
    fn reloaded(&mut self) {
        self.waiting = false;
        self.spoken = false;
    }

    /// The load the keep asked for failed: ask again on the next render instead
    /// of waiting for a load that will never come.
    fn reload_lost(&mut self) {
        self.waiting = false;
        self.spoken = false;
    }

    /// Whether this page is waiting for a load it asked for.
    fn was_waiting(&self) -> bool {
        self.waiting
    }

    fn failed(&self) -> bool {
        self.failed
    }

    fn held(&self) -> &std::collections::HashSet<String> {
        &self.held
    }
}

/// What the detail page knows about the focused title's sources.
#[derive(Default)]
pub(super) struct WatchPlayback {
    /// The title `state` describes (the Collection key).
    item: Option<String>,
    /// The episode `state` is for, when the title is a series.
    video: Option<String>,
    state: StreamsState,
    /// The stream the main Play starts; the first when the list arrives.
    selected: usize,
    /// Which source this play is on when Play chose it (the first is 1): one
    /// that does not open makes way for the next. `None` when the person picked
    /// the row: then it is that one or nothing.
    source: Option<u32>,
    /// mpv is playing this title.
    running: Option<Running>,
    /// What the metadata sources say about the title (`console/watch_page.rs`).
    info: TitleInfo,
    /// The season and episode the picker shows (`console/watch_page.rs`).
    pick: Pick,
    /// Which card the page shows beside the list: the title's details or its
    /// streams.
    tab: DetailTab,
    /// Which side the pad drives: the title's list, its marks or the card.
    pane: Pane,
    /// The focus of the card's stream list.
    streams_nav: ListNav,
    /// The mark of the page's icon row the pad is on (`console/watch_page.rs`).
    mark: usize,
    /// The watched mark the page last **drew** (`watched_mark`'s answer), `None`
    /// when the row had none. The pad predicts the row's shape from this instead
    /// of asking the record again: the icon a press lands on is the icon that was
    /// drawn, and a press costs no file read.
    drawn: Option<bool>,
    /// The title the page last opened: another one starts on the list.
    page: Option<String>,
    /// Play the first stream as soon as this title/episode's list arrives (A on
    /// an episode, or Play, starts the best at once). `Some(None)` is a film.
    pending: Option<Option<String>>,
    /// A trailer was asked for before the title's details arrived (from a
    /// cover, where nobody has opened the page yet): it plays with them.
    trailer_pending: Option<String>,
    /// Play was pressed on a series whose episode list had not arrived (the
    /// desktop never opens the page that loads it): it plays with it.
    series_pending: Option<String>,
    /// The next episode, counting down to start by itself.
    up_next: Option<UpNext>,
    /// The sources of the episode after the one that plays, looked for before that
    /// one ends.
    ahead: Option<Ahead>,
    /// How many episodes started by themselves since the last press on Play.
    unattended: u32,
    /// The card of the grid on screen (the stills, Similar, Community) the pad
    /// is on.
    rail: usize,
    /// The still open over the window.
    viewer: Option<usize>,
    /// A title a rail's card opened, by IMDb id: the page turns to it once the
    /// library holds it (the press adds it and reloads).
    opening: Option<String>,
    /// The seasons of the show on screen, when each is a title of its own: kept
    /// while the page turns from one to the next, whose details are on the way.
    show: Vec<SeasonEntry>,
    /// The season the page is turning to, and how the page stood.
    turning: Option<Turning>,
    /// Where the page's rails stand (see [`Rails`]).
    rails: Rails,
    /// "Full page" from Hero or Sheet: draw the Stage page until this page
    /// closes. It is a view choice, not a saved style.
    full: bool,
    /// Hero's More sheet is open.
    more: bool,
    /// The focus of the sheet's rows (Hero's More, Sheet).
    sheet_nav: ListNav,
}

/// An episode about to start by itself: of which title, and which one. A new one
/// replaces it, so a countdown knows its own by comparing.
#[derive(Clone, Debug, PartialEq, Eq)]
struct UpNext {
    key: String,
    video: String,
}

/// Sources found before they were asked for.
struct Ahead {
    next: UpNext,
    streams: Vec<StreamChoice>,
    at: std::time::Instant,
}

/// Older ones are asked for again.
const AHEAD_KEEPS: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// How many sources one press on Play goes through before it says none opened.
const SOURCES_PER_PLAY: u32 = 4;

/// The countdown before the next episode, in seconds.
const UP_NEXT_SECONDS: u32 = 8;

/// How many episodes may start by themselves in a row: past it the page waits
/// for Play, or a night asleep would mark a whole season watched everywhere.
const UNATTENDED: u32 = 4;

/// A page changing season: the next title takes the last one's place, so the pad
/// stays on the season row instead of starting the page over.
struct Turning {
    /// The id of the title it turns to: another one opened meanwhile starts anew.
    id: String,
    tab: DetailTab,
    pane: Pane,
    full: bool,
}

impl WatchPlayback {
    /// The card of the rail the pad is on (clamped to `len`).
    fn rail_focus(&self, len: usize) -> usize {
        self.rail.min(len.saturating_sub(1))
    }

    /// Whether a press waits for the streams or the details.
    pub(super) fn holds_a_play(&self) -> bool {
        self.up_next.is_some() || self.pending.is_some() || self.series_pending.is_some() || self.trailer_pending.is_some()
    }

    /// The running session's stop flag.
    pub(super) fn running_stop(&self) -> Option<&AtomicBool> {
        self.running.as_ref().map(|running| &*running.stop)
    }

    /// Forgets every play that waits for an answer; a running one goes on.
    fn drop_held(&mut self) {
        self.up_next = None;
        self.pending = None;
        self.series_pending = None;
        self.trailer_pending = None;
    }

    /// The details of `key` were asked for: a press that waited for another
    /// title's must not fire later.
    fn drop_held_for_other(&mut self, key: &str) {
        for held in [&mut self.series_pending, &mut self.trailer_pending] {
            if held.as_deref().is_some_and(|held| held != key) {
                *held = None;
            }
        }
    }
}

/// Where a press on a rail takes the focus, `None` when the press leaves the
/// rail for the title's list: ◀ from the first card, ▲ from the top row (the
/// grid's edges, as B does anywhere).
///
/// The grid is `len` cards laid out `columns` to a row — the page draws it that
/// way, so the arithmetic lives here, where a test can walk it.
pub(super) fn rail_step(focus: usize, columns: usize, len: usize, pad: Pad) -> Option<usize> {
    if len == 0 || columns == 0 {
        return None;
    }
    let last = len - 1;
    let focus = focus.min(last);
    match pad {
        Pad::Left if focus == 0 => None,
        Pad::Left => Some(focus - 1),
        Pad::Right => Some((focus + 1).min(last)),
        Pad::Up if focus < columns => None,
        Pad::Up => Some(focus - columns),
        // The last row is short: a step past it stays on the card it is on.
        Pad::Down => Some((focus + columns).min(last)),
        _ => None,
    }
}

/// The series picker's state: which season and episode the page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    /// Index into the title's seasons, not the season number.
    pub season: usize,
    /// Index into that season's episodes.
    pub episode: usize,
}

/// The cards the film page shows beside the list: what the title is, where it
/// plays, its pictures, what people recommend beside it and what its sources
/// call alike.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DetailTab {
    #[default]
    Details,
    Streams,
    /// The source's stills, a grid whose pictures open over the window. Drawn
    /// only for a title that has any.
    Images,
    /// Titles people recommend alongside this one (Simkl's community list,
    /// AniList's recommendations).
    Community,
    /// Titles the sources say are alike (Simkl's `similar`, AniList's related
    /// anime).
    Similar,
}

impl DetailTab {
    /// Whether the card is one of the two rails: the pad walks its cards with
    /// ◀ ▶, and A opens the one it is on.
    pub(super) fn is_rail(self) -> bool {
        matches!(self, Self::Community | Self::Similar)
    }

    /// Whether the card is a grid the pad walks: the stills or a rail.
    pub(super) fn is_grid(self) -> bool {
        self == Self::Images || self.is_rail()
    }

    /// The card beside this one in the tab bar, wrapping at either end: RB walks
    /// it forwards, LB back.
    pub(super) fn next(self, forward: bool, images: usize) -> Self {
        let tabs = Self::tabs(images);
        let at = tabs.iter().position(|tab| *tab == self).unwrap_or(0);
        let next = if forward { (at + 1) % tabs.len() } else { (at + tabs.len() - 1) % tabs.len() };
        tabs[next]
    }

    /// The cards a title with `images` stills draws: no gallery without a picture.
    pub(super) fn tabs(images: usize) -> Vec<Self> {
        DETAIL_TABS.iter().copied().filter(|tab| *tab != Self::Images || images > 0).collect()
    }
}

/// The page's cards, in the order the tab bar draws them and LB / RB walk them.
/// `Images` is filtered by [`DetailTab::tabs`] when the title has no
/// picture.
pub(super) const DETAIL_TABS: [DetailTab; 5] =
    [DetailTab::Details, DetailTab::Streams, DetailTab::Images, DetailTab::Community, DetailTab::Similar];

/// Which side of the film page the pad drives: the title's list (Play, season,
/// episodes), its row of marks (watched, watch later, favourite) or the card
/// beside it (the details to scroll, or the streams).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    List,
    /// The watched / watch later / favourite icons above the list.
    Marks,
    Card,
}

/// The selection and the title it belongs to.
#[derive(Default)]
struct Pick {
    item: Option<String>,
    selection: Selection,
}

/// The metadata sources' answer for the title, and where the load stands.
#[derive(Default)]
struct TitleInfo {
    /// The title `state` describes (the Collection key).
    item: Option<String>,
    state: TitleState,
    /// The episode the series goes on with: what Play starts. Focusing another
    /// one in the list does not change it, a play and a mark do.
    resume: Option<GoesOn>,
}

#[derive(Default)]
enum TitleState {
    #[default]
    Idle,
    Loading,
    Ready(Arc<TitleDetails>),
    /// No metadata source knows this title; the page shows the library's own.
    Missing,
    /// The sources could not be asked; the page says so.
    Failed,
}

#[derive(Clone, Default)]
enum StreamsState {
    #[default]
    Idle,
    Loading,
    Ready(Vec<StreamChoice>),
    Error(String),
}

/// What a playback's thread tells the view.
enum Heard {
    Showing,
    NearlyOver,
    Ended(Result<Played, anyhow::Error>),
}

/// How a playback ended, and what there is to say about it.
type Played = (heronite_watch::player::PlaybackOutcome, Option<heronite_watch::ending::Ending>);

/// What follows a title that played to its end.
pub(super) struct Following {
    pub(super) text: String,
    /// It is counting down to its start, which already says so.
    pub(super) counting: bool,
}

struct Running {
    key: String,
    stop: Arc<AtomicBool>,
}

/// What the page knows about a title's trailer, before asking anyone.
#[derive(Debug)]
enum Trailer {
    /// The first trailer's page, for mpv.
    Found(String),
    /// The sources answered, and the title has none.
    NotFound,
    /// The sources could not be asked.
    Unavailable,
    /// Nobody has asked yet: the details are still on their way.
    Unasked,
}

/// What is known about `key`'s trailer from the details in hand: `item` names
/// the title `state` describes, which is another one once a cover asks for its
/// own (nothing is loaded for it yet).
fn trailer_of(item: Option<&str>, key: &str, state: &TitleState) -> Trailer {
    if item != Some(key) {
        return Trailer::Unasked;
    }
    match state {
        TitleState::Ready(details) => match details.trailers.first() {
            Some(trailer) => Trailer::Found(trailer.url.clone()),
            None => Trailer::NotFound,
        },
        TitleState::Missing => Trailer::NotFound,
        TitleState::Failed => Trailer::Unavailable,
        TitleState::Idle | TitleState::Loading => Trailer::Unasked,
    }
}

/// What the details in hand say about `key`'s episodes.
#[derive(Debug, PartialEq)]
enum Episodes {
    Listed,
    /// The sources answered, and there is nothing to pick.
    NoneListed,
    /// The sources could not be asked.
    Unavailable,
    /// Nobody has asked yet, or the answer is still on its way.
    Unasked,
}

fn episodes_of_title(item: Option<&str>, key: &str, state: &TitleState) -> Episodes {
    if item != Some(key) {
        return Episodes::Unasked;
    }
    match state {
        TitleState::Ready(details) if details.episodes.is_empty() => Episodes::NoneListed,
        TitleState::Ready(_) => Episodes::Listed,
        TitleState::Missing => Episodes::NoneListed,
        TitleState::Failed => Episodes::Unavailable,
        TitleState::Idle | TitleState::Loading => Episodes::Unasked,
    }
}

impl CollectionView {
    /// Forgets every play that waits for an answer: the streams, the episode
    /// list or the Stremio service. A running title goes on.
    pub(super) fn watch_drop_held_plays(&mut self) {
        self.watch.playback.drop_held();
        self.watch.service.cancel();
    }

    /// Whether mpv is busy with a title or a trailer.
    pub(super) fn watch_is_playing(&self) -> bool {
        self.watch.playback.running.is_some()
    }

    /// Drops the loaded sources and asks a running mpv to quit.
    pub(super) fn watch_reset(&mut self) {
        if let Some(running) = &self.watch.playback.running {
            running.stop.store(true, Ordering::Relaxed);
        }
        self.watch.playback = WatchPlayback::default();
        self.watch.service.cancel();
        self.watch_loading_done();
        self.unpark_watch();
    }

    /// Loads what is known about `game`, once per title: what this machine kept is
    /// drawn at once, however old, and the sources are asked behind it when it is no
    /// longer fresh.
    pub(super) fn watch_ensure_details(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        let key = game.key.clone();
        if self.watch.playback.info.item.as_deref() == Some(key.as_str()) && !matches!(self.watch.playback.info.state, TitleState::Idle) {
            return;
        }
        self.watch.playback.drop_held_for_other(&key);
        self.watch.playback.info.item = Some(key.clone());
        self.watch.playback.info.state = TitleState::Loading;
        cx.notify();

        let app = self.app_paths.clone();
        let provider = game.runner.clone();
        let id = crate::fork::watch::sources::id(game).to_owned();
        // What the loaded record already draws: the cheap reason not to read the
        // projection again on every re-focus (`adopt_cached_art` reads it).
        let drawn = (game.game.art_cover.clone(), game.game.art_background.clone());
        // What the account last saw of it: the episode another device stopped in.
        let seen = heronite_watch::library::title_of_game(game).watched;
        let title = TitleRef::new(&provider, &id, crate::fork::watch::sources::kind(game))
            .named(&game.title, crate::fork::watch::sources::year(game));
        cx.spawn(async move |this, cx| {
            let answer = move |details: Option<TitleDetails>, app: &AppPaths, title: &TitleRef| {
                // Where the person stopped, here or on the account, read from what
                // this machine keeps: offline and free, and what the picker opens on.
                let resume = details.as_ref().and_then(|details| {
                    let progress = heronite_watch::progress::local(app, &title.provider, &title.id);
                    heronite_watch::continuing::goes_on(progress.as_ref(), seen.as_ref(), details)
                });
                let art = details.as_ref().is_some_and(|details| adopt_art(app, title, &drawn, details));
                Answered { details, resume, art }
            };
            let kept = {
                let (app, title, answer) = (app.clone(), title.clone(), answer.clone());
                cx.background_spawn(async move {
                    heronite_watch::metadata::kept(&app, &title).map(|(details, fresh)| (answer(Some(details), &app, &title), fresh))
                })
                .await
            };
            let (drawn_already, fresh) = kept.as_ref().map_or((false, false), |(_, fresh)| (true, *fresh));
            if let Some((kept, _)) = kept {
                this.update(cx, |this, cx| this.watch_details_landed(&key, Ok(kept), false, cx)).ok();
            }
            if fresh {
                return;
            }
            let asked = cx
                .background_spawn(
                    async move { heronite_watch::metadata::details(&app, &title).map(|details| answer(details, &app, &title)) },
                )
                .await;
            this.update(cx, |this, cx| this.watch_details_landed(&key, asked, drawn_already, cx)).ok();
        })
        .detach();
    }

    /// Takes an answer about `key`. `again`: the page already draws what was kept,
    /// so only better details change it, and the picked episode stays.
    fn watch_details_landed(&mut self, key: &str, result: anyhow::Result<Answered>, again: bool, cx: &mut Context<Self>) {
        // Another title took the page while this one loaded: a press that waited
        // for these details waited for nothing, and must not play a trailer by
        // itself when they are asked for again.
        if self.watch.playback.info.item.as_deref() != Some(key) {
            if self.watch.playback.trailer_pending.as_deref() == Some(key) {
                self.watch.playback.trailer_pending = None;
            }
            if self.watch.playback.series_pending.as_deref() == Some(key) {
                self.watch.playback.series_pending = None;
            }
            self.watch_loading_settle();
            return;
        }
        let art = result.as_ref().is_ok_and(|answer| answer.art);
        if again {
            match result {
                Ok(Answered { details: Some(details), resume, .. }) => {
                    // An episode that aired since what was kept is the next one now.
                    self.watch.playback.info.resume = resume;
                    let same = matches!(&self.watch.playback.info.state, TitleState::Ready(drawn) if **drawn == details);
                    if !same {
                        log::info!(target: "heronite_app", "watch details: {key} refreshed");
                        let pick = &mut self.watch.playback.pick;
                        if let (true, TitleState::Ready(drawn)) = (pick.item.as_deref() == Some(key), &self.watch.playback.info.state) {
                            pick.selection = follow_selection(drawn, &details, pick.selection);
                        }
                        self.watch.playback.info.state = TitleState::Ready(Arc::new(details));
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    log::warn!(target: "heronite_app", "watch details: {key} could not be asked, keeping what is here: {error:#}")
                }
            }
        } else {
            self.watch.playback.info.state = match result {
                Ok(Answered { details: Some(details), resume, .. }) => {
                    log::info!(
                        target: "heronite_app",
                        "watch details: {key} answered — similar {}, recommended {}",
                        details.similar.len(),
                        details.recommended.len()
                    );
                    self.watch.playback.info.resume = resume;
                    // The new details decide which episode the picker opens on.
                    self.watch.playback.pick = Pick::default();
                    TitleState::Ready(Arc::new(details))
                }
                Ok(_) => {
                    log::info!(target: "heronite_app", "watch details: the sources know nothing about {key}");
                    TitleState::Missing
                }
                Err(error) => {
                    log::warn!(target: "heronite_app", "watch details: {key} could not be asked: {error:#}");
                    TitleState::Failed
                }
            };
        }
        // A trailer pressed on a cover asked for these details: it plays now, or
        // says why it cannot. A failed answer is said here, so a press never asks
        // the sources twice in a row.
        if self.watch.playback.trailer_pending.as_deref() == Some(key) {
            self.watch.playback.trailer_pending = None;
            if matches!(self.watch.playback.info.state, TitleState::Failed) {
                self.watch_loading_failed(tr!("Details unavailable right now."), cx);
            } else if let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() {
                self.watch_play_trailer(&game, cx);
            }
        }
        // The same for Play on a series: its episode is known now.
        if self.watch.playback.series_pending.as_deref() == Some(key) {
            self.watch.playback.series_pending = None;
            if matches!(self.watch.playback.info.state, TitleState::Failed) {
                self.watch_loading_failed(tr!("Details unavailable right now."), cx);
            } else if let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() {
                let video = self.watch_picked_video(&game);
                self.watch_start_picked(&game, video.as_deref(), cx);
            }
        }
        self.watch_loading_settle();
        // The record gained a real picture: load the library again so the card
        // draws it. Only on a write, which happens once per title; titles adopting
        // art while the person browses share one reload.
        if art {
            self.watch_reload_soon(cx);
        }
        cx.notify();
    }

    /// The id of the title the page is open on: the page a keep belongs to, and
    /// the only one whose rails the library keeps (`related:{id}`).
    pub(super) fn watch_page_id(&self) -> Option<String> {
        let key = SharedString::from(self.watch.playback.info.item.clone()?);
        let game = self.lib.as_ref()?.get(&key)?;
        Some(crate::fork::watch::sources::id(game).to_owned())
    }

    /// A rail is on screen: its titles join the library, so its cards are the
    /// app's own tiles (theme, focus, titles under them) and a press opens a
    /// title that already exists.
    ///
    /// It runs when a rail is **shown**, not when the details land: a person who
    /// never opens Community or Similar never pays for its titles, and pressing
    /// the trailer on a cover adds nothing. The set is scoped to this page
    /// (`related:{imdb}`), so the next page's rails take these away instead of
    /// the library growing with every page ever looked at.
    pub(super) fn watch_ensure_rails(&mut self, cx: &mut Context<Self>) {
        let TitleState::Ready(details) = &self.watch.playback.info.state else {
            log::debug!(target: "heronite_app", "watch rails: the details are not in yet");
            return;
        };
        let Some(page) = self.watch_page_id() else {
            log::debug!(target: "heronite_app", "watch rails: no page id to keep titles for");
            return;
        };
        let app = self.app_paths.clone();
        // The page is recorded **before** any ask, whatever the outcome: a keep
        // that fails must not look like a new page on the next render, which is
        // what reset the attempt count and hid the failure the card draws.
        if self.watch.playback.rails.enter(&page, || heronite_watch::catalog::kept_ids(&app)) {
            log::info!(target: "heronite_app", "watch rails: {page} is in view");
        }
        let rails = details.similar.len() + details.recommended.len();
        // What the library holds, hidden titles included: a title the person hid
        // would otherwise read as missing for ever.
        let known: std::collections::HashSet<String> = self
            .lib
            .iter()
            .flat_map(|lib| lib.games.iter())
            .map(|game| crate::fork::watch::sources::id(game).to_owned())
            .chain(self.watch.playback.rails.held().iter().cloned())
            .collect();
        // The **whole** set, never only what looks missing: the keep replaces the
        // page's scoped feed, so handing it a subset deletes the rest — which came
        // back as "missing" on the next reload, and that is a loop.
        let cards: Vec<heronite_watch::metadata::Related> = details.similar.iter().chain(details.recommended.iter()).cloned().collect();
        let missing =
            details.similar.iter().chain(details.recommended.iter()).filter(|related| !known.contains(related.id.as_str())).count();
        match self.watch.playback.rails.step(missing) {
            RailStep::Wait => {
                if self.watch.playback.rails.speak() {
                    log::debug!(target: "heronite_app", "watch rails: {page} is being kept or reloading");
                }
            }
            RailStep::Done => {
                self.watch.playback.rails.settled = true;
                if self.watch.playback.rails.speak() {
                    log::info!(target: "heronite_app", "watch rails: {page} has all {rails} titles in the library");
                }
            }
            RailStep::Failed { missing } => {
                self.watch.playback.rails.settled = true;
                if self.watch.playback.rails.speak() {
                    log::warn!(
                        target: "heronite_app",
                        "watch rails: {page} still misses {missing} of {rails} titles after {RAILS_TRIES} keeps; giving up"
                    );
                }
            }
            RailStep::Keep { missing } => {
                log::info!(
                    target: "heronite_app",
                    "watch rails: keeping {rails} titles for {page} ({missing} missing, similar {}, recommended {})",
                    details.similar.len(),
                    details.recommended.len()
                );
                self.watch.playback.rails.began();
                let asking = page.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx.background_spawn(async move { heronite_watch::catalog::keep_related(&app, &asking, cards) }).await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(added) => {
                                log::info!(target: "heronite_app", "watch rails: wrote {added} title(s) for {page}, reloading");
                                this.watch.playback.rails.kept();
                                // The reload is what turns them into library
                                // titles: a tile takes its art from the library.
                                this.reload(cx);
                            }
                            Err(error) => {
                                log::warn!(target: "heronite_app", "watch rails: keeping {page}'s titles failed: {error:#}");
                                this.watch.playback.rails.keep_failed();
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// Whether a card still missing is not coming any more.
    pub(super) fn watch_rails_settled(&self) -> bool {
        self.watch.playback.rails.settled
    }

    /// Whether that ask failed (the rail says so instead of waiting for ever).
    pub(super) fn watch_rails_failed(&self) -> bool {
        self.watch.playback.rails.failed()
    }

    /// Whether this wait has already been said (renders must not repeat it).
    pub(super) fn watch_rails_spoke(&self) -> bool {
        self.watch.playback.rails.spoke()
    }

    /// Says it: the next render of this wait is silent.
    pub(super) fn watch_rails_say(&mut self) {
        self.watch.playback.rails.say();
    }

    /// The load the keep asked for failed: the next render may ask again (the
    /// bound decides when to stop), instead of waiting for a load that will never
    /// come.
    pub(super) fn watch_rails_reload_failed(&mut self) {
        if !self.watch.playback.rails.was_waiting() {
            return;
        }
        self.watch.playback.rails.reload_lost();
        log::warn!(target: "heronite_app", "watch rails: the reload the keep asked for failed; the page asks again");
    }

    /// A reload landed: say what the library holds of the page's rails, so the
    /// next keep is asked for only when something is really missing.
    pub(super) fn watch_rails_reloaded(&mut self) {
        if !self.watch.playback.rails.was_waiting() {
            return;
        }
        self.watch.playback.rails.reloaded();
        let TitleState::Ready(details) = &self.watch.playback.info.state else { return };
        // The projection counts too: a hidden title is kept, not missing.
        let known: std::collections::HashSet<String> = self
            .lib
            .iter()
            .flat_map(|lib| lib.games.iter())
            .map(|game| crate::fork::watch::sources::id(game).to_owned())
            .chain(self.watch.playback.rails.held().iter().cloned())
            .collect();
        let total = details.similar.len() + details.recommended.len();
        let found = details.similar.iter().chain(details.recommended.iter()).filter(|related| known.contains(related.id.as_str())).count();
        let page = self.watch_page_id().unwrap_or_default();
        if found == total {
            log::info!(target: "heronite_app", "watch rails: reload landed — all {total} titles for {page} have a library key");
        } else {
            log::warn!(target: "heronite_app", "watch rails: reload landed — only {found} of {total} titles for {page} have a library key");
        }
    }

    /// The details of `key`, when they arrived. The `Arc` keeps the page able to
    /// draw them while it borrows the view mutably.
    pub(super) fn watch_details(&self, key: &str) -> Option<Arc<TitleDetails>> {
        if self.watch.playback.info.item.as_deref() != Some(key) {
            return None;
        }
        match &self.watch.playback.info.state {
            TitleState::Ready(details) => Some(details.clone()),
            _ => None,
        }
    }

    /// Whether the sources could not be asked for `key`'s details.
    pub(super) fn watch_details_failed(&self, key: &str) -> bool {
        self.watch.playback.info.item.as_deref() == Some(key) && matches!(self.watch.playback.info.state, TitleState::Failed)
    }

    /// What the page's own stream probe found for `game`, when it was about the
    /// title itself: a film's answer is newer than the projection's, which only
    /// knows what the last load asked. A series' answer is one episode's, so it
    /// says nothing here.
    pub(super) fn watch_streams_known(&self, game: &CollectionGame) -> Option<bool> {
        if self.watch.playback.item.as_deref() != Some(game.key.as_str()) || self.watch.playback.video.is_some() {
            return None;
        }
        match &self.watch.playback.state {
            StreamsState::Ready(streams) => Some(!streams.is_empty()),
            _ => None,
        }
    }

    /// The genres a card shows for `game`: the merged metadata's when that
    /// answer has arrived (the focused title, cached for a week), else the
    /// catalogue's own list from the projection.
    pub(super) fn watch_card_genres(&self, game: &CollectionGame) -> Vec<String> {
        self.watch_details(&game.key)
            .map(|details| details.genres.clone())
            .filter(|genres| !genres.is_empty())
            .unwrap_or_else(|| game.genres().into_iter().map(str::to_owned).collect())
    }

    /// The score a card shows for `game`, with whose it is (`IMDb 8.7`), once the
    /// details arrived: no catalogue brings one.
    pub(super) fn watch_card_rating(&self, game: &CollectionGame) -> Option<String> {
        let details = self.watch_details(&game.key)?;
        let rating = details.rating.as_deref().map(str::trim).filter(|rating| !rating.is_empty())?;
        Some(details.rating_source.as_deref().map_or_else(|| rating.to_owned(), |source| format!("{source} {rating}")))
    }

    /// The length a card shows for `game` (`2h 53m`): the merged details'
    /// runtime when it has arrived, else the catalogue's. `None` when neither
    /// says — a source that knew the film may name no runtime at all. For a
    /// series this is **one episode's**; the label comes from
    /// `sources::length_label`.
    pub(super) fn watch_card_runtime(&self, game: &CollectionGame) -> Option<String> {
        self.watch_details(&game.key)
            .and_then(|details| details.runtime.as_deref().and_then(crate::fork::watch::sources::runtime_minutes_of))
            .or_else(|| crate::fork::watch::sources::runtime_minutes(game))
            .map(heronite_data::collection::format_playtime_minutes)
    }

    /// The whole show at the length its episodes run: what watching it from the
    /// first episode to the last takes. The episode count is the merged
    /// details', so this arrives with that answer (and not before).
    pub(super) fn watch_card_binge(&self, game: &CollectionGame) -> Option<String> {
        use crate::fork::watch::sources;
        if !sources::is_series(game) {
            return None;
        }
        let details = self.watch_details(&game.key)?;
        let per_episode = details.runtime.as_deref().and_then(sources::runtime_minutes_of).or_else(|| sources::runtime_minutes(game));
        sources::binge_minutes(per_episode, details.episode_count()).map(heronite_data::collection::format_playtime_minutes)
    }

    /// What is known about `key`'s trailer without asking: the details may not
    /// describe this title yet (a cover never opened it).
    fn watch_trailer(&self, key: &str) -> Trailer {
        trailer_of(self.watch.playback.info.item.as_deref(), key, &self.watch.playback.info.state)
    }

    /// Loads the streams of `game` (or of one episode, when `video` names it)
    /// unless that answer is already there. Play resets a failure to ask again.
    /// Says something about the Watch space where the screen says it.
    ///
    /// In console mode it is **upstream's console notification** — the corner
    /// card a background task's toast uses, with its tone, its life and its place
    /// in the queue (`console_notify`) — because that is where a person watching
    /// the console looks, and a second alert shape at the bottom of the screen is
    /// the fork inventing a vocabulary upstream already has. On the desk it stays
    /// the collection's own toast, which is where a desktop window puts one.
    pub(super) fn watch_notify(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        if crate::console::active() {
            self.console_notify(text, error, cx);
        } else {
            self.show_toast(text, error, cx);
        }
    }

    pub(super) fn watch_ensure_streams(&mut self, game: &CollectionGame, video: Option<&str>, cx: &mut Context<Self>) {
        let key = game.key.clone();
        let video = video.map(str::to_owned);
        let current = self.watch.playback.item.as_deref() == Some(key.as_str()) && self.watch.playback.video == video;
        // Loading, loaded or failed: the page draws what it has. Play resets a
        // failure to ask again.
        if current && !matches!(self.watch.playback.state, StreamsState::Idle) {
            return;
        }
        // A placeholder — a title an import found and no source here has — names
        // no provider to ask. Asking its `imported` runner only said "turned off
        // in Settings → Watch", which is not what is wrong with it: the page says
        // there is no stream and the press says why. (A title kept from a
        // tracker's list is not one: the projection stamps the stream provider
        // that resolves its IMDb id, `library::from_parts_resolved`.)
        if crate::fork::watch::sources::imported(game) {
            if !current {
                self.watch.playback.streams_nav.reset();
            }
            self.watch.playback.item = Some(key);
            self.watch.playback.video = video;
            self.watch.playback.selected = 0;
            self.watch.playback.state = StreamsState::Ready(Vec::new());
            cx.notify();
            return;
        }
        if !current {
            self.watch.playback.streams_nav.reset();
        }
        // Found while the episode before it still played.
        let ahead = self.watch.playback.ahead.take_if(|ahead| ahead.next.key == key && Some(&ahead.next.video) == video.as_ref());
        if let Some(ahead) = ahead.filter(|ahead| ahead.at.elapsed() < AHEAD_KEEPS) {
            self.watch.playback.item = Some(key.clone());
            self.watch.playback.video = video.clone();
            self.watch.playback.selected = 0;
            self.watch_streams_arrived(&key, &video, Ok(ahead.streams), cx);
            return;
        }
        self.watch.playback.item = Some(key.clone());
        self.watch.playback.video = video.clone();
        self.watch.playback.state = StreamsState::Loading;
        self.watch.playback.selected = 0;
        cx.notify();

        let app = self.app_paths.clone();
        let id = video.clone().unwrap_or_else(|| crate::fork::watch::sources::id(game).to_owned());
        let provider = game.runner.clone();
        let kind = crate::fork::watch::sources::kind(game).to_owned();
        let title_id = crate::fork::watch::sources::id(game).to_owned();
        cx.spawn(async move |this, cx| {
            let (tx, mut early) = unbounded();
            let search = cx.background_spawn(async move {
                // The search itself is logged by the facade (info found, warn
                // not found, warn refused); this records its answer.
                let answer = heronite_watch::playback::streams(&app, &provider, &kind, &id, &title_id, &mut |streams| {
                    let _ = tx.unbounded_send(streams.to_vec());
                });
                // What the addons answered is the only proof a title can be
                // played: the projection keeps it so a card can dim a title
                // no source here has. A film's answer is the title's own; a
                // series' is one episode's and says nothing about the show.
                if kind == "movie" {
                    if let Ok(streams) = &answer {
                        if let Err(error) = heronite_watch::streams::note(&app, &provider, &kind, &title_id, streams.len()) {
                            log::warn!("recording the stream probe for {provider}:{title_id}: {error:#}");
                        }
                    }
                } else if answer.is_ok() {
                    // Kept out of the probe on purpose, which is worth a line
                    // in a debug log when a person asks why nothing greys.
                    log::debug!("watch streams: {provider}:{title_id} is a series; its answer is one episode's, so no probe is kept");
                }
                answer
            });
            // What the quick addons gave, while a slow one is still waited for.
            while let Some(streams) = early.next().await {
                this.update(cx, |this, cx| this.watch_streams_arrived(&key, &video, Ok(streams), cx)).ok();
            }
            let result = search.await;
            this.update(cx, |this, cx| this.watch_streams_arrived(&key, &video, result, cx)).ok();
        })
        .detach();
    }

    /// Streams of the title or episode the page asked for: the list so far, or the
    /// whole of it, which starts with the same rows. A press waiting for them plays
    /// the best one.
    fn watch_streams_arrived(
        &mut self,
        key: &str,
        video: &Option<String>,
        result: anyhow::Result<Vec<StreamChoice>>,
        cx: &mut Context<Self>,
    ) {
        // Another title or episode took the page while this one loaded.
        if self.watch.playback.item.as_deref() != Some(key) || self.watch.playback.video != *video {
            return;
        }
        self.watch.playback.state = match result {
            Ok(streams) => StreamsState::Ready(streams),
            Err(error) => StreamsState::Error(tr!("Could not load streams: {error}", error = format!("{error:#}")).to_string()),
        };
        // A on an episode, or Play: the best stream starts as soon as it is known.
        let play_now = self.watch.playback.pending.take() == Some(self.watch.playback.video.clone());
        let has_streams = matches!(&self.watch.playback.state, StreamsState::Ready(streams) if !streams.is_empty());
        cx.notify();
        if play_now {
            match (has_streams, self.lib.as_ref().and_then(|lib| lib.get(key)).cloned()) {
                (true, Some(game)) => self.watch_play_best(&game, cx),
                (false, _) => self.watch_loading_failed(tr!("No streams found for this title."), cx),
                (true, None) => {}
            }
        }
        self.watch_loading_settle();
    }

    /// Opening a title's page: a film asks for its streams now; a series waits
    /// for the page to pick an episode.
    pub(super) fn watch_open_title(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        if crate::fork::watch::sources::kind(game) == "series" {
            return;
        }
        self.watch_ensure_streams(game, None, cx);
    }

    /// A on an episode: it becomes the picked one, its streams are asked for and
    /// the best starts when they arrive.
    pub(super) fn watch_play_episode(&mut self, game: &CollectionGame, video: &str, cx: &mut Context<Self>) {
        self.watch_play_picked(game, Some(video), cx);
    }

    /// The Play button (and X): the best stream of the picked episode, or of the
    /// film, started as soon as the list is known. While the title plays it
    /// stops it; while it is on its way it calls it off, as it does for a game.
    pub(super) fn watch_play_picked(&mut self, game: &CollectionGame, video: Option<&str>, cx: &mut Context<Self>) {
        if self.watch_is_loading(&game.key) {
            self.watch_cancel_loading();
            cx.notify();
            return;
        }
        self.watch.playback.unattended = 0;
        self.watch_start_picked(game, video, cx);
    }

    /// Whether another episode of `key` may start by itself after this one.
    fn watch_may_go_on(&self, key: &str) -> bool {
        self.watch.playback.page.as_deref() == Some(key)
            && self.watch.playback.unattended < UNATTENDED
            && self.watch_autoplay()
            && self.watch_details(key).is_some_and(|details| details.episodes.len() > 1)
    }

    /// Whether the next episode starts by itself (Settings → Watch, and the
    /// switch on a series' page).
    pub(super) fn watch_autoplay(&self) -> bool {
        heronite_watch::settings::kept(&self.app_paths).autoplay_next
    }

    pub(super) fn watch_set_autoplay(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Err(error) = heronite_watch::settings::update(&self.app_paths, |settings| settings.autoplay_next = on) {
            log::warn!("watch settings: {error:#}");
            self.watch_notify(format!("{error:#}"), true, cx);
        }
        cx.notify();
    }

    /// Counts down to `video`, called `label`, on the launch screen, then plays
    /// it. Whatever calls a play off there (B, Cancel, leaving the page, another
    /// press) calls this off too. `false` when the person has to press Play: the
    /// switch is off, the page was left, or enough started by themselves.
    pub(super) fn watch_count_down_to(&mut self, game: &CollectionGame, video: &str, label: &str, cx: &mut Context<Self>) -> bool {
        if !self.watch_may_go_on(&game.key) {
            return false;
        }
        let next = UpNext { key: game.key.clone(), video: video.to_owned() };
        // Before the sources: an answer that is there already would find no play held,
        // and take the launch screen away.
        self.watch.playback.up_next = Some(next.clone());
        // Found while it counts, so the episode starts when it ends.
        self.watch_ensure_streams(game, Some(video), cx);
        let (game, label) = (game.clone(), label.to_owned());
        cx.spawn(async move |this, cx| {
            for left in (1..=UP_NEXT_SECONDS).rev() {
                let counting = this
                    .update(cx, |this, cx| {
                        let counting = this.watch.playback.up_next.as_ref() == Some(&next);
                        if counting {
                            let step = tr!("Next: {title} · {seconds} s", title = label.as_str(), seconds = left).to_string();
                            this.watch_loading_step(&game, &step, cx);
                        }
                        counting
                    })
                    .unwrap_or(false);
                if !counting {
                    return;
                }
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            }
            this.update(cx, |this, cx| {
                if this.watch.playback.up_next.take_if(|counting| *counting == next).is_some() {
                    this.watch.playback.unattended += 1;
                    this.watch_start_picked(&game, Some(&next.video), cx);
                }
            })
            .ok();
        })
        .detach();
        true
    }

    /// Whether the next episode counts down to start.
    pub(super) fn watch_counts_down(&self) -> bool {
        self.watch.playback.up_next.is_some()
    }

    /// A during the countdown: the next episode starts now. `false` when none
    /// counts down.
    pub(super) fn watch_skip_countdown(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(next) = self.watch.playback.up_next.clone() else { return false };
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(&next.key)).cloned() else { return false };
        self.watch.playback.up_next = None;
        // Somebody is there.
        self.watch.playback.unattended = 0;
        self.watch_start_picked(&game, Some(&next.video), cx);
        true
    }

    /// Looks for the sources of the episode after `video`, which is about to end,
    /// when that one may start by itself. Nothing on screen changes: they are there
    /// when the countdown asks for them.
    fn watch_look_ahead(&mut self, key: &str, video: &str, cx: &mut Context<Self>) {
        if !self.watch_may_go_on(key) {
            return;
        }
        let Some(details) = self.watch_details(key) else { return };
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else { return };
        let title_id = crate::fork::watch::sources::id(&game).to_owned();
        let progress = heronite_watch::progress::local(&self.app_paths, &game.runner, &title_id);
        let Some(next) = heronite_watch::continuing::follows(progress.as_ref(), &details, video) else { return };
        let (app, provider, id) = (self.app_paths.clone(), game.runner.clone(), next.clone());
        let next = UpNext { key: key.to_owned(), video: next };
        cx.spawn(async move |this, cx| {
            let search = cx
                .background_spawn(async move { heronite_watch::playback::streams(&app, &provider, "series", &id, &title_id, &mut |_| {}) });
            // A failure is not kept: the countdown asks again.
            let Ok(streams) = search.await else { return };
            if !streams.is_empty() {
                let ahead = Ahead { next, streams, at: std::time::Instant::now() };
                this.update(cx, |this, _| this.watch.playback.ahead = Some(ahead)).ok();
            }
        })
        .detach();
    }

    /// Reads where the series was left, for the launch screen to say to a person
    /// who comes back to it. The play does not wait for it.
    fn watch_remind(&mut self, game: &CollectionGame, video: &str, cx: &mut Context<Self>) {
        let (app, provider) = (self.app_paths.clone(), game.runner.clone());
        let (key, id, video) = (game.key.clone(), crate::fork::watch::sources::id(game).to_owned(), video.to_owned());
        cx.spawn(async move |this, cx| {
            let last = cx.background_spawn(async move { heronite_watch::ending::last_time(&app, &provider, &id, Some(&video)) }).await;
            this.update(cx, |this, cx| {
                // Its picture may be up already.
                if this.watch_is_loading(&key) {
                    this.watch_reminds(&key, last);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// [`Self::watch_play_picked`] without its second-press meaning: what an
    /// answer that a press waited for calls.
    fn watch_start_picked(&mut self, game: &CollectionGame, video: Option<&str>, cx: &mut Context<Self>) {
        if crate::fork::watch::sources::imported(game) {
            self.watch_notify(tr!("Not currently present in any available stream source."), true, cx);
            return;
        }
        if self.watch.playback.running.as_ref().is_some_and(|running| running.key == game.key) {
            self.watch_stop(cx);
            return;
        }
        // The latest press wins over whatever an earlier one still waits for.
        self.watch_drop_held_plays();
        // A series with no episode yet would ask for the show's own streams,
        // which there are none of.
        if video.is_none() && crate::fork::watch::sources::kind(game) == "series" {
            self.watch_play_series(game, cx);
            return;
        }
        if let Some(video) = video {
            self.watch_remind(game, video, cx);
        }
        let same = self.watch.playback.item.as_deref() == Some(game.key.as_str()) && self.watch.playback.video.as_deref() == video;
        match (same, &self.watch.playback.state) {
            (true, StreamsState::Ready(streams)) if !streams.is_empty() => {
                self.watch_play_best(game, cx);
                return;
            }
            (true, StreamsState::Ready(_)) => {
                self.watch_loading_failed(tr!("No streams found for this title."), cx);
                return;
            }
            (true, StreamsState::Loading) => {
                self.watch.playback.pending = Some(video.map(str::to_owned));
                self.watch_loading_step(game, tr!("Finding streams\u{2026}"), cx);
                return;
            }
            _ => {}
        }
        // Idle, failed or another title/episode: ask again and play the best.
        self.watch.playback.item = Some(game.key.clone());
        self.watch.playback.video = video.map(str::to_owned);
        self.watch.playback.state = StreamsState::Idle;
        self.watch.playback.streams_nav.reset();
        self.watch.playback.pending = Some(video.map(str::to_owned));
        self.watch_loading_step(game, tr!("Finding streams\u{2026}"), cx);
        self.watch_ensure_streams(game, video, cx);
    }

    /// Play on a series with no episode picked: the one the picker would open
    /// on, once the episode list is in.
    fn watch_play_series(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        let info = &self.watch.playback.info;
        match episodes_of_title(info.item.as_deref(), &game.key, &info.state) {
            Episodes::Listed => {
                if let Some(video) = self.watch_picked_video(game) {
                    self.watch_start_picked(game, Some(&video), cx);
                }
            }
            Episodes::NoneListed => self.watch_loading_failed(tr!("No streams found for this title."), cx),
            answer => {
                if answer == Episodes::Unavailable {
                    self.watch.playback.info.state = TitleState::Idle;
                }
                self.watch_ensure_details(game, cx);
                self.watch.playback.series_pending = Some(game.key.clone());
                self.watch_loading_step(game, tr!("Finding streams\u{2026}"), cx);
            }
        }
    }

    /// Which card the page shows beside the list.
    pub(super) fn watch_tab(&self) -> DetailTab {
        self.watch.playback.tab
    }

    /// The card the page draws for a title with `images` stills: the tab it
    /// remembers, or the details when that is the gallery and it has no picture.
    pub(super) fn watch_tab_for(&self, images: usize) -> DetailTab {
        DetailTab::tabs(images).into_iter().find(|tab| *tab == self.watch.playback.tab).unwrap_or(DetailTab::Details)
    }

    /// LB / RB: the card beside this one, with the pad where that card expects
    /// it. RB walks the tab bar forwards, LB back, and either end wraps.
    pub(super) fn watch_switch_tab(&mut self, forward: bool, images: usize, cx: &mut Context<Self>) -> DetailTab {
        self.watch.playback.tab = self.watch_tab_for(images).next(forward, images);
        self.watch.playback.pane = tab_pane(self.watch.playback.tab);
        // A rail opens on its first card, whichever card the page came from, and
        // its titles join the library the first time it is shown.
        self.watch.playback.rail = 0;
        if self.watch.playback.tab.is_rail() {
            self.watch_ensure_rails(cx);
        }
        self.watch.playback.tab
    }

    /// LB / RB in Tabs: make the Streams tab (and its list) the one shown.
    pub(super) fn watch_show_streams(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        self.watch.playback.tab = DetailTab::Streams;
        self.watch.playback.pane = Pane::List;
        let video = self.watch_picked_video(game);
        self.watch_ensure_streams(game, video.as_deref(), cx);
        cx.notify();
    }

    /// The card of the rail the pad is on (clamped to `len`).
    pub(super) fn watch_rail_focus(&self, len: usize) -> usize {
        self.watch.playback.rail_focus(len)
    }

    /// The card of a rail's grid the pad is on.
    pub(super) fn watch_set_rail(&mut self, index: usize) {
        self.watch.playback.rail = index;
    }

    /// The still open over the window.
    pub(super) fn watch_viewer(&self) -> Option<usize> {
        self.watch.playback.viewer
    }

    /// Opens a still over the window, or closes the one that is.
    pub(super) fn watch_view_image(&mut self, index: Option<usize>) {
        self.watch.playback.viewer = index;
    }

    /// A rail's card was pressed: the page turns to that title once the library
    /// has it (`watch_take_opening`). The press adds it and reloads.
    pub(super) fn watch_open_soon(&mut self, id: &str) {
        self.watch.playback.opening = Some(id.to_owned());
    }

    /// Whether a title is still on its way to its page.
    pub(super) fn watch_is_opening(&self) -> bool {
        self.watch.playback.opening.is_some()
    }

    /// The title a rail's card opened, once: the page takes it and turns.
    pub(super) fn watch_take_opening(&mut self) -> Option<String> {
        self.watch.playback.opening.take()
    }

    /// L3 (the click of the left stick), when the title has a trailer: it plays
    /// in **mpv**, like a title does, and leaves nothing behind — no progress,
    /// no session, no tracker event. Pressing it again while it plays stops it,
    /// and one player at a time still holds: a stream playing has to stop first.
    ///
    /// A cover on the list never opened the page, so the details may not be in
    /// hand yet: the press asks for them and the trailer starts with the answer.
    pub(super) fn watch_play_trailer(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        if let Some(running) = &self.watch.playback.running {
            if running.key == game.key {
                running.stop.store(true, Ordering::Relaxed);
            } else {
                self.watch_notify(tr!("Another title is playing. Stop it first."), true, cx);
            }
            cx.notify();
            return;
        }
        self.watch_drop_held_plays();
        let url = match self.watch_trailer(&game.key) {
            Trailer::Found(url) => url,
            Trailer::NotFound => {
                self.watch_loading_failed(tr!("No trailer for this title."), cx);
                return;
            }
            Trailer::Unavailable => {
                // The sources could not be asked: the press asks again, and
                // the trailer plays (or the answer is said) with the new one.
                self.watch.playback.info.state = TitleState::Idle;
                self.watch.playback.trailer_pending = Some(game.key.clone());
                self.watch_loading_step(game, tr!("Opening the trailer…"), cx);
                self.watch_ensure_details(game, cx);
                return;
            }
            Trailer::Unasked => {
                self.watch.playback.trailer_pending = Some(game.key.clone());
                self.watch_loading_step(game, tr!("Opening the trailer…"), cx);
                self.watch_ensure_details(game, cx);
                return;
            }
        };
        let title = format!("{} \u{2014} {}", game.title, self.watch_title(game));
        let stop = Arc::new(AtomicBool::new(false));
        self.watch.playback.running = Some(Running { key: game.key.clone(), stop: stop.clone() });
        // mpv resolves the page through yt-dlp before it shows a frame, which
        // takes a moment: say it is opening, or the press looks like it missed.
        self.watch_loading_step(game, tr!("Opening the trailer…"), cx);
        let (shown_tx, shown_rx) = futures::channel::oneshot::channel();
        let (tx, rx) = futures::channel::oneshot::channel();
        let job = crate::fork::watch::quit::running(stop.clone());
        std::thread::Builder::new()
            .name("watch-trailer".into())
            .spawn(move || {
                let _job = job;
                let _ = tx.send(heronite_watch::playback::play_trailer(&url, Some(&title), &stop, &mut once(shown_tx)));
            })
            .ok();
        let key = game.key.clone();
        cx.spawn(async move |this, cx| {
            if shown_rx.await.is_ok() {
                this.update(cx, |this, cx| this.watch_showing(&key, false, cx)).ok();
            }
            let result = rx.await;
            this.update(cx, |this, cx| this.watch_trailer_finished(&key, result, cx)).ok();
        })
        .detach();
    }

    /// The trailer's mpv exited (or never started): the player is free again,
    /// and a failure is said out loud — `mpv` resolves a YouTube page through
    /// yt-dlp, which the bootstrap installs.
    fn watch_trailer_finished(
        &mut self,
        key: &str,
        result: Result<Result<(), anyhow::Error>, futures::channel::oneshot::Canceled>,
        cx: &mut Context<Self>,
    ) {
        if self.watch.playback.running.as_ref().is_some_and(|running| running.key == key) {
            self.watch.playback.running = None;
        }
        // A service left unwanted while the trailer ran stops now.
        self.watch_service_finished(cx);
        if let Ok(Err(error)) = result {
            log::warn!("watch trailer: {error:#}");
            self.watch_loading_failed(tr!("Could not play the trailer: {error}", error = format!("{error:#}")), cx);
        }
        self.watch_loading_settle();
        cx.notify();
    }

    /// Which side the pad drives (◀ ▶ move between them).
    pub(super) fn watch_pane(&self) -> Pane {
        self.watch.playback.pane
    }

    /// The page was left: the next open starts on its own style, not on the
    /// last "Full page" or More sheet. A play still waiting is called off, so
    /// mpv does not open over wherever the person went; a running one goes on.
    pub(super) fn watch_close_page(&mut self) {
        self.watch_drop_held_plays();
        self.watch_loading_settle();
        self.watch.playback.page = None;
        self.watch.playback.viewer = None;
        self.watch.playback.full = false;
        self.watch.playback.more = false;
    }

    /// "Full page" from Hero or Sheet: the Stage page until this page closes.
    pub(super) fn watch_full(&self) -> bool {
        self.watch.playback.full
    }

    pub(super) fn watch_set_full(&mut self, full: bool) {
        self.watch.playback.full = full;
        if full {
            self.watch.playback.more = false;
            self.watch.playback.pane = Pane::List;
        }
    }

    /// Hero's More sheet.
    pub(super) fn watch_more(&self) -> bool {
        self.watch.playback.more
    }

    pub(super) fn watch_set_more(&mut self, more: bool) {
        self.watch.playback.more = more;
        self.watch.playback.pane = if more { Pane::List } else { Pane::Marks };
        if more {
            self.watch.playback.sheet_nav = ListNav::default();
        }
    }

    /// The sheet's rows, for rendering and for its presses.
    pub(super) fn watch_sheet_nav(&mut self) -> &mut ListNav {
        &mut self.watch.playback.sheet_nav
    }

    pub(super) fn watch_focus_pane(&mut self, pane: Pane) {
        self.watch.playback.pane = pane;
    }

    /// The card's stream list, to render it and to route its presses.
    pub(super) fn watch_streams_nav(&mut self) -> &mut ListNav {
        &mut self.watch.playback.streams_nav
    }

    /// Opens the page of `key`: a title the page was not on starts with the list
    /// in hand and the first mark focused, so no focus crosses from one page to
    /// the next (a shorter row would otherwise open with the pad outside it).
    ///
    /// Whether it turned to another season of the show it was on, which keeps
    /// the pad on the season row: the list's focus is the console's to set.
    pub(super) fn watch_open_page(&mut self, key: &str) -> bool {
        if self.watch.playback.page.as_deref() == Some(key) {
            return false;
        }
        self.watch.playback.page = Some(key.to_owned());
        // Another title opens on the list's first row, at the first card of any
        // rail, with the details card showing.
        self.watch.playback.rail = 0;
        self.watch.playback.viewer = None;
        self.watch.playback.pane = Pane::List;
        self.watch.playback.mark = 0;
        // Until this title is drawn, the row's shape is the previous title's.
        self.watch.playback.drawn = None;
        // "Full page" and Hero's More last for one page, not one title's file.
        self.watch.playback.full = false;
        self.watch.playback.more = false;
        self.watch.playback.sheet_nav = ListNav::default();
        let style = crate::console::themes::read_for(&self.app_paths, super::Space::Watch, |prefs| {
            crate::fork::watch::page_config::read(prefs).style
        });
        // Every arrangement opens on the details; only where the pad goes depends
        // on it (`watch_opening`). A page used to open on Streams in Tabs.
        let (tab, pane) = watch_opening(style);
        self.watch.playback.tab = tab;
        self.watch.playback.pane = pane;
        // A change of season keeps the page as it stood, the pad on its row.
        if let Some(turning) = self.watch.playback.turning.take() {
            let here = self.lib.as_ref().and_then(|lib| lib.get(key)).map(|game| crate::fork::watch::sources::id(game).to_owned());
            if here.as_deref() == Some(turning.id.as_str()) {
                self.watch.playback.tab = turning.tab;
                self.watch.playback.pane = turning.pane;
                self.watch.playback.full = turning.full;
                return true;
            }
        }
        false
    }

    /// The page is about to turn to another season of its show (`id`).
    pub(super) fn watch_turn_in_place(&mut self, id: &str) {
        let playback = &mut self.watch.playback;
        playback.turning = Some(Turning { id: id.to_owned(), tab: playback.tab, pane: playback.pane, full: playback.full });
    }

    /// The seasons of the show `id` is one of, itself included, when each is a
    /// title of its own; empty otherwise. The last answer stands while the
    /// season just turned to has none yet.
    pub(super) fn watch_show_entries(&mut self, id: &str, details: Option<&TitleDetails>) -> Vec<SeasonEntry> {
        if let Some(details) = details.filter(|details| !details.entries.is_empty()) {
            if self.watch.playback.show != details.entries {
                self.watch.playback.show = details.entries.clone();
            }
        }
        let show = &self.watch.playback.show;
        if show.iter().any(|entry| entry.card.id == id) {
            show.clone()
        } else {
            Vec::new()
        }
    }

    /// The watched mark the page last drew (`None` when the row has none), which
    /// is how the pad knows the row's shape without asking the record again.
    pub(super) fn watch_drawn(&self) -> Option<bool> {
        self.watch.playback.drawn
    }

    /// Records the row the render drew: the pad reads it back (`watch_drawn`), so
    /// the two cannot disagree about which icon a press is on.
    pub(super) fn watch_set_drawn(&mut self, drawn: Option<bool>) {
        self.watch.playback.drawn = drawn;
    }

    /// The mark of the icon row the pad is on (clamped to `len`).
    pub(super) fn watch_mark_focus(&self, len: usize) -> usize {
        self.watch.playback.mark.min(len.saturating_sub(1))
    }

    /// A click on the icon row: the pad's focus goes to that mark.
    pub(super) fn watch_focus_mark(&mut self, index: usize) {
        self.watch.playback.pane = Pane::Marks;
        self.watch.playback.mark = index;
    }

    /// ◀ ▶ on the icon row: the mark beside it, around the ends.
    pub(super) fn watch_move_mark(&mut self, right: bool, len: usize) {
        if len == 0 {
            self.watch.playback.mark = 0;
            return;
        }
        let at = self.watch_mark_focus(len);
        self.watch.playback.mark = if right { (at + 1) % len } else { (at + len - 1) % len };
    }

    /// The episode the picker shows, when the title is a series with episodes.
    pub(super) fn watch_picked_video(&mut self, game: &CollectionGame) -> Option<String> {
        let details = self.watch_details(&game.key)?;
        if details.episodes.is_empty() {
            return None;
        }
        let selection = self.watch_ensure_selection(&game.key, &details);
        picked_episode(&details, selection).map(|episode| episode.id.clone())
    }

    /// The picked episode's id, season and number: what a mark and a tracker
    /// event name, without parsing the provider's own id.
    pub(super) fn watch_picked_episode_ref(&mut self, game: &CollectionGame) -> Option<(String, u32, u32)> {
        let details = self.watch_details(&game.key)?;
        if details.episodes.is_empty() {
            return None;
        }
        let selection = self.watch_ensure_selection(&game.key, &details);
        picked_episode(&details, selection).map(|episode| (episode.id.clone(), episode.season, episode.number))
    }

    /// A on the watched mark: the film, or the picked episode, flips between
    /// watched and not. The local record is written first; the trackers get it
    /// from the outbox, on their own thread.
    pub(super) fn watch_toggle_watched(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        use heronite_watch::progress::{Mark, MarkTarget};
        let provider = game.runner.clone();
        let id = crate::fork::watch::sources::id(game).to_owned();
        let kind = crate::fork::watch::sources::kind(game).to_owned();
        let name = game.title.clone();
        let year = crate::fork::watch::sources::year(game).map(str::to_owned);
        let imdb = id.starts_with("tt").then(|| id.clone());
        let episode = self.watch_picked_episode_ref(game);
        let progress = heronite_watch::progress::local(&self.app_paths, &provider, &id);
        let (target, watched) = match &episode {
            Some((video_id, season, number)) => {
                // The same lookup the page draws the mark from: by the video id,
                // then by season and number, so a record an import keyed the
                // second way is un-marked by the press that showed it watched.
                let watched = progress
                    .as_ref()
                    .and_then(|progress| progress.episode(video_id, *season, *number))
                    .is_some_and(|record| record.finished);
                (MarkTarget::Episode { video_id, season: *season, number: *number }, !watched)
            }
            None => {
                let watched = progress.as_ref().is_some_and(|progress| progress.finished);
                (MarkTarget::Movie, !watched)
            }
        };
        let mark = Mark { provider: &provider, id: &id, imdb: imdb.as_deref(), kind: &kind, name: &name, year: year.as_deref(), target };
        match heronite_watch::progress::set_watched(&self.app_paths, &mark, watched) {
            Ok(()) => {
                // Say it happened: the row's label flips, but a mark a person is
                // only "pretty sure" about gets pressed again.
                let message = if watched { tr!("Marked as watched") } else { tr!("Marked as not watched") };
                self.watch_notify(message, false, cx);
                self.watch_learn_resume(&game.key);
                // Continue watching follows the mark.
                self.watch_reload_soon(cx);
                self.watch_drain_trackers(cx);
            }
            Err(error) => {
                log::warn!("marking {id} watched={watched}: {error:#}");
                self.watch_notify(format!("{error:#}"), true, cx);
            }
        }
        cx.notify();
    }

    /// Asks the pull to catch up after a session: the cursor's own schedule decides
    /// whether it runs, so this is one request at most, and never on the UI thread.
    pub(super) fn watch_tick_imports(&mut self, cx: &mut Context<Self>) {
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let ran = cx
                .background_spawn(async move {
                    // Read off the UI thread: this can run from a render, and a file
                    // read there is a frame spent on a disk.
                    if heronite_watch::import::enabled(&app).is_empty() {
                        return Vec::new();
                    }
                    heronite_watch::import::tick(&app)
                })
                .await;
            this.update(cx, |_, cx| {
                if let Some((provider, Err(error))) = ran.first() {
                    log::warn!("import {provider}: {error:#}");
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Hands the tracker outbox to the trackers, off the UI thread: the mark is
    /// saved here and sent when the network lets it.
    pub(super) fn watch_drain_trackers(&self, cx: &mut Context<Self>) {
        let app = self.app_paths.clone();
        cx.spawn(async move |_, cx| {
            let drained = cx.background_spawn(async move { heronite_watch::trackers::drain(&app) }).await;
            match drained {
                Ok(report) if report.pending > 0 => log::info!("trackers: {} still waiting for {}", report.pending, "the outbox"),
                Ok(_) => {}
                Err(error) => log::warn!("trackers: {error:#}"),
            }
        })
        .detach();
    }

    /// The timer's send: a mark a tracker could not take gets another try without
    /// waiting for the next mark.
    pub(super) fn watch_send_due(&self, cx: &mut Context<Self>) {
        let app = self.app_paths.clone();
        cx.background_spawn(async move {
            if let Err(error) = heronite_watch::trackers::drain_due(&app) {
                log::warn!("trackers: {error:#}");
            }
        })
        .detach();
    }

    /// The picker's selection for `key`: the episode the stored progress points
    /// at, else the first episode of the first season.
    pub(super) fn watch_ensure_selection(&mut self, key: &str, details: &TitleDetails) -> Selection {
        let selection = match self.watch.playback.pick.item.as_deref() {
            Some(item) if item == key => self.watch.playback.pick.selection,
            _ => default_selection(details, self.watch_resume()),
        };
        let selection = clamp_selection(details, selection);
        if self.watch.playback.pick.item.as_deref() != Some(key) || self.watch.playback.pick.selection != selection {
            self.watch.playback.pick = Pick { item: Some(key.to_owned()), selection };
        }
        selection
    }

    /// ◀ ▶ on the season row: the new season's first episode.
    pub(super) fn watch_pick_season(&mut self, key: &str, details: &TitleDetails, season: usize) -> Selection {
        let season = season.min(details.season_count().saturating_sub(1));
        let selection = clamp_selection(details, Selection { season, episode: 0 });
        self.watch.playback.pick = Pick { item: Some(key.to_owned()), selection };
        selection
    }

    /// The episode the focus settled on: what A would play.
    pub(super) fn watch_pick_episode(&mut self, key: &str, selection: Selection) -> Selection {
        self.watch.playback.pick = Pick { item: Some(key.to_owned()), selection };
        selection
    }

    /// The page goes on to `video`, the episode after the one that just ended.
    pub(super) fn watch_go_on_to(&mut self, key: &str, details: &TitleDetails, video: String) {
        let selection = default_selection(details, Some(&video));
        self.watch.playback.pick = Pick { item: Some(key.to_owned()), selection };
        self.watch.playback.info.resume = Some(GoesOn { video, again: false });
    }

    /// The episode the series goes on with: the picker says so on its row.
    pub(super) fn watch_resume(&self) -> Option<&str> {
        self.watch.playback.info.resume.as_ref().map(|goes_on| goes_on.video.as_str())
    }

    /// Reads again where the series goes on: something of it was just played or
    /// marked.
    fn watch_learn_resume(&mut self, key: &str) {
        let Some(details) = self.watch_details(key).filter(|details| !details.episodes.is_empty()) else { return };
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else { return };
        let progress = heronite_watch::progress::local(&self.app_paths, &game.runner, crate::fork::watch::sources::id(&game));
        let seen = heronite_watch::library::title_of_game(&game).watched;
        self.watch.playback.info.resume = heronite_watch::continuing::goes_on(progress.as_ref(), seen.as_ref(), &details);
    }

    /// The episode Play starts, and whether that is going on with the series
    /// (`false`: its first one, or one already seen). `None` for a film, and while
    /// the episodes are not known.
    pub(super) fn watch_up_next(&self, key: &str) -> Option<(Episode, bool)> {
        let details = self.watch_details(key).filter(|details| !details.episodes.is_empty())?;
        let resume = self.watch.playback.info.resume.as_ref();
        let episode = picked_episode(&details, default_selection(&details, self.watch_resume()))?.clone();
        let on = resume.is_some_and(|goes_on| goes_on.video == episode.id && !goes_on.again);
        Some((episode, on))
    }

    /// Forgets the loaded streams: another season's episodes come next.
    pub(super) fn watch_forget_streams(&mut self) {
        self.watch.playback.item = None;
        self.watch.playback.video = None;
        self.watch.playback.pending = None;
        self.watch.playback.state = StreamsState::Idle;
    }

    /// Play / Stop for a title: a film's own best stream, or the episode the
    /// series goes on with, whichever one the list is on (A on an episode plays
    /// that one). Also what the desktop card and the shell's Play call.
    pub(super) fn watch_primary(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        let running = self.watch.playback.running.as_ref().is_some_and(|running| running.key == game.key);
        // A press that stops or calls off a play leaves the list where it is.
        if !running && !self.watch_is_loading(&game.key) {
            self.watch_pick_up_next(&game.key);
        }
        let video = self.watch_picked_video(game);
        self.watch_play_picked(game, video.as_deref(), cx);
    }

    /// The page turns to the episode Play starts, with the pad on Play: on another
    /// episode's row the next draw would pick that one again.
    fn watch_pick_up_next(&mut self, key: &str) {
        let Some(details) = self.watch_details(key).filter(|details| !details.episodes.is_empty()) else { return };
        let selection = default_selection(&details, self.watch_resume());
        if self.watch_ensure_selection(key, &details) != selection {
            self.watch_pick_episode(key, selection);
            self.watch_focus_play();
        }
    }

    /// A on a stream's row: that one, and no other.
    pub(super) fn watch_play_stream(&mut self, game: &CollectionGame, index: usize, cx: &mut Context<Self>) {
        if let Some(video) = self.watch.playback.video.clone() {
            self.watch_remind(game, &video, cx);
        }
        self.watch_play_source(game, index, None, cx);
    }

    /// Play: the first of the list, then the ones after it while they do not open.
    fn watch_play_best(&mut self, game: &CollectionGame, cx: &mut Context<Self>) {
        self.watch_play_source(game, 0, Some(1), cx);
    }

    /// The source Play chose did not open: starts the one after it. `false` when
    /// the person picked it, called the play off, or there is no other to try.
    fn watch_play_next_source(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let playback = &self.watch.playback;
        let Some(tried) = playback.source.filter(|tried| *tried < SOURCES_PER_PLAY) else { return false };
        let next = playback.selected + 1;
        let listed = matches!(&playback.state, StreamsState::Ready(streams) if next < streams.len());
        if !listed || playback.item.as_deref() != Some(key) || !self.watch_is_loading(key) {
            return false;
        }
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned() else { return false };
        self.watch_play_source(&game, next, Some(tried + 1), cx);
        true
    }

    /// Starts `streams[index]` through the Stremio service and mpv.
    fn watch_play_source(&mut self, game: &CollectionGame, index: usize, source: Option<u32>, cx: &mut Context<Self>) {
        if self.watch.playback.item.as_deref() != Some(game.key.as_str()) {
            return;
        }
        let StreamsState::Ready(streams) = &self.watch.playback.state else { return };
        let Some(stream) = streams.get(index).cloned() else { return };
        if let Some(running) = &self.watch.playback.running {
            if running.key != game.key {
                self.watch_notify(tr!("Another title is playing. Stop it first."), true, cx);
            }
            return;
        }
        // The latest press wins here too: a press on a stream row.
        self.watch_drop_held_plays();
        self.watch.playback.source = source;
        // A torrent needs the local service: it is checked, and started when it
        // is down, before the play (`watch_service.rs`).
        if stream.info_hash.is_some() {
            let video = self.watch.playback.video.clone();
            self.watch_service_play(Wanted { key: game.key.clone(), video, index, stream }, cx);
            return;
        }
        self.watch_start_mpv(game, index, stream, cx);
    }

    /// The service answered a waiting play: it starts if the page still shows
    /// that title and episode.
    pub(super) fn watch_play_waiting(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let playback = &self.watch.playback;
        let item = playback.item.clone();
        let video = playback.video.clone();
        let details = self.watch_details(&wanted.key).filter(|details| !details.episodes.is_empty());
        let picked = details
            .filter(|_| self.watch.playback.pick.item.as_deref() == Some(wanted.key.as_str()))
            .and_then(|details| picked_episode(&details, self.watch.playback.pick.selection).map(|episode| episode.id.clone()));
        if !wanted.still_shown(item.as_deref(), video.as_deref(), picked.as_deref()) {
            return;
        }
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(wanted.key.as_str())).cloned() else { return };
        if let Some(running) = &self.watch.playback.running {
            if running.key != game.key {
                self.watch_notify(tr!("Another title is playing. Stop it first."), true, cx);
            }
            return;
        }
        self.watch_start_mpv(&game, wanted.index, wanted.stream, cx);
    }

    /// Hands `stream` to mpv on its own thread.
    fn watch_start_mpv(&mut self, game: &CollectionGame, index: usize, stream: StreamChoice, cx: &mut Context<Self>) {
        self.watch.playback.selected = index;
        let stop = Arc::new(AtomicBool::new(false));
        self.watch.playback.running = Some(Running { key: game.key.clone(), stop: stop.clone() });
        self.playing.insert(game.app_name.clone(), true);
        self.refresh_focus();
        let step = match self.watch.playback.source {
            Some(2..) => tr!("That source did not open. Trying the next one\u{2026}"),
            _ => tr!("Starting..."),
        };
        self.watch_loading_step(game, step, cx);

        let app = self.app_paths.clone();
        // The episode of this stream, not the one the list moved to meanwhile.
        let details = self.watch_details(&game.key);
        let episode = details.as_deref().zip(self.watch.playback.video.as_deref()).and_then(|(details, video)| {
            let episode = details.episode_with_id(video)?;
            Some((episode.season, episode.number))
        });
        let request = heronite_watch::playback::PlaybackRequest {
            provider: game.runner.clone(),
            // The id Watch resolves titles by is an IMDb id (`tt…`): kept with
            // the record so it survives a provider renaming its own.
            imdb: Some(crate::fork::watch::sources::id(game).to_owned()).filter(|id| id.starts_with("tt")),
            id: crate::fork::watch::sources::id(game).to_owned(),
            kind: crate::fork::watch::sources::kind(game).to_owned(),
            video_id: self.watch.playback.video.clone(),
            season: episode.map(|(season, _)| season),
            number: episode.map(|(_, number)| number),
            // What mpv's window and the desktop panels call it: the episode,
            // when the page picked one.
            title: self.watch_title(game),
            // What a tracker records: the film or the show, not the episode label.
            name: game.title.clone(),
            year: crate::fork::watch::sources::year(game).map(str::to_owned),
            stream,
        };
        let (key, app_name, title) = (game.key.clone(), game.app_name.clone(), request.title.clone());
        let playing = request.video_id.clone();
        let (tx, mut rx) = unbounded();
        // Listed, so a quit stops mpv and waits for the position to be saved.
        let job = crate::fork::watch::quit::running(stop.clone());
        std::thread::Builder::new()
            .name("watch-playback".into())
            .spawn(move || {
                let _job = job;
                let played = heronite_watch::playback::play(&app, &request, &stop, &mut |moment| {
                    let heard = match moment {
                        Moment::Showing => Heard::Showing,
                        Moment::NearlyOver => Heard::NearlyOver,
                        Moment::Saved(outcome) => {
                            let ending = heronite_watch::ending::of(&app, &request, &outcome);
                            Heard::Ended(Ok((outcome, ending)))
                        }
                    };
                    let _ = tx.unbounded_send(heard);
                });
                if let Err(error) = played {
                    let _ = tx.unbounded_send(Heard::Ended(Err(error)));
                }
            })
            .ok();

        cx.spawn(async move |this, cx| {
            // The thread goes on after the end, with the account's copy: the end is
            // heard, not the thread's own.
            let mut result = Err(futures::channel::oneshot::Canceled);
            while let Some(heard) = rx.next().await {
                match heard {
                    Heard::Showing => {
                        this.update(cx, |this, cx| this.watch_showing(&key, true, cx)).ok();
                    }
                    Heard::NearlyOver => {
                        if let Some(video) = &playing {
                            this.update(cx, |this, cx| this.watch_look_ahead(&key, video, cx)).ok();
                        }
                    }
                    Heard::Ended(ended) => {
                        result = Ok(ended);
                        break;
                    }
                }
            }
            this.update(cx, |this, cx| this.watch_finished(&key, &app_name, title, result, cx)).ok();
        })
        .detach();
    }

    /// mpv shows its first frame: the launch screen makes way for it. When another
    /// episode may start by itself after this one it only waits behind the picture,
    /// so the page is not seen between the two. (`title`: not a trailer.)
    fn watch_showing(&mut self, key: &str, title: bool, cx: &mut Context<Self>) {
        self.watch_end_card_done();
        self.watch_remember_source(key, cx);
        if self.watch_is_loading(key) {
            if title && self.watch_may_go_on(key) {
                self.watch_loading_parked();
            } else {
                self.watch_loading_done();
            }
            cx.notify();
        }
    }

    /// Keeps what is playing as the title's source: its next play starts there.
    fn watch_remember_source(&self, key: &str, cx: &mut Context<Self>) {
        let playback = &self.watch.playback;
        let StreamsState::Ready(streams) = &playback.state else { return };
        let Some(stream) = streams.get(playback.selected).filter(|_| playback.item.as_deref() == Some(key)) else { return };
        let Some(game) = self.lib.as_ref().and_then(|lib| lib.get(key)) else { return };
        let source = heronite_watch::streams::Trait::of(stream);
        let (app, provider) = (self.app_paths.clone(), game.runner.clone());
        let (kind, id) = (crate::fork::watch::sources::kind(game).to_owned(), crate::fork::watch::sources::id(game).to_owned());
        cx.background_spawn(async move {
            if let Err(error) = heronite_watch::streams::note_chosen(&app, &provider, &kind, &id, source) {
                log::warn!("remembering the source of {provider}:{id}: {error:#}");
            }
        })
        .detach();
    }

    /// Asks the running mpv to quit; the session ends and clears `playing`.
    fn watch_stop(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = &self.watch.playback.running {
            running.stop.store(true, Ordering::Relaxed);
        }
        cx.notify();
    }

    fn watch_finished(
        &mut self,
        key: &str,
        app_name: &str,
        title: String,
        result: Result<Result<Played, anyhow::Error>, futures::channel::oneshot::Canceled>,
        cx: &mut Context<Self>,
    ) {
        self.playing.remove(app_name);
        // Stopped from here, or by a quit: nothing may start after it.
        let mut stopped = false;
        if let Some(running) = self.watch.playback.running.take_if(|running| running.key == key) {
            stopped = running.stop.load(Ordering::Relaxed);
        }
        // Before the service is stopped: the next source may need it too.
        if let (Ok(Err(error)), false) = (&result, stopped) {
            if self.watch_play_next_source(key, cx) {
                log::info!("watch playback: {error:#}; trying the next source");
                return;
            }
        }
        // The service we started was for this session.
        self.watch_service_finished(cx);
        self.refresh_focus();
        match result {
            // What the session left in the tracker outbox goes out now.
            Ok(Ok((outcome, ending))) => {
                self.watch_learn_resume(key);
                let mut next = None;
                if heronite_watch::continuing::ended(outcome.position_ms, outcome.duration_ms) {
                    next = self.watch_after_the_end(key, !stopped, cx);
                }
                let said = next.as_ref().map(|next| next.text.clone());
                let carded =
                    ending.is_some_and(|ending| self.watch_end_card(app_name, Story { key: key.to_owned(), title, ending, next: said }));
                if let Some(next) = next.filter(|next| !carded && !next.counting) {
                    self.watch_notify(next.text, false, cx);
                }
                // The library takes in what was played: a finished title leaves
                // Continue watching now, not at the next refresh.
                self.watch_reload_soon(cx);
                self.watch_drain_trackers(cx);
                self.watch_tick_imports(cx);
            }
            Ok(Err(error)) => {
                log::warn!("watch playback: {error:#}");
                self.watch_loading_failed(tr!("Could not play: {error}", error = format!("{error:#}")), cx);
            }
            Err(_) => {}
        }
        self.watch_loading_settle();
        cx.notify();
    }

    /// The title as a playing session names it: the episode's code and name when
    /// the page picked one, else the title.
    fn watch_title(&self, game: &CollectionGame) -> String {
        let Some(video) = self.watch.playback.video.as_deref() else { return game.title.clone() };
        let Some(details) = self.watch_details(&game.key) else { return game.title.clone() };
        let Some(episode) = details.episode_with_id(video) else { return game.title.clone() };
        match episode.name.trim() {
            "" => format!("{} · {}", game.title, episode.code()),
            name => format!("{} · {} {name}", game.title, episode.code()),
        }
    }

    /// The rows the console page adds under Play for a film: one per stream.
    pub(super) fn watch_console_rows(&self, game: &CollectionGame) -> Vec<Row> {
        self.watch_stream_rows(game, None)
    }

    /// The rows of one episode's streams (`None`: the title's own, for a film).
    pub(super) fn watch_stream_rows(&self, game: &CollectionGame, video: Option<&str>) -> Vec<Row> {
        if self.watch.playback.item.as_deref() != Some(game.key.as_str()) || self.watch.playback.video.as_deref() != video {
            return vec![Row::text("watch:loading", tr!("Streams"), tr!("Finding streams\u{2026}")).icon(Icon::Downloading)];
        }
        match &self.watch.playback.state {
            StreamsState::Idle | StreamsState::Loading => {
                vec![Row::text("watch:loading", tr!("Streams"), tr!("Finding streams\u{2026}")).icon(Icon::Downloading)]
            }
            StreamsState::Error(error) => {
                vec![Row::text("watch:error", tr!("Streams"), error.clone()).icon(Icon::Warning)]
            }
            StreamsState::Ready(streams) if streams.is_empty() => {
                vec![Row::text("watch:empty", tr!("Streams"), tr!("No streams found for this title.")).icon(Icon::Warning)]
            }
            StreamsState::Ready(streams) => {
                let mut rows = vec![Row::header(tr!("Streams"))];
                rows.extend(streams.iter().enumerate().map(|(index, stream)| {
                    let label = stream_label(stream);
                    Row::action(format!("stream:{index}"), label.clone()).icon(Icon::PlayArrow).desc(stream_detail(stream, &label))
                }));
                rows
            }
        }
    }

    /// The desktop detail panel's "Streams" section. Asks for the streams
    /// the first time the film's detail is drawn and returns `None` while the
    /// title is not a film.
    pub(super) fn watch_detail_section(&mut self, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.space != super::Space::Watch {
            return None;
        }
        let game = self.lib.as_ref().and_then(|lib| lib.get(key)).cloned()?;
        // A series' streams belong to an episode, and only the console page
        // picks one; the desktop panel lists them for films.
        if crate::fork::watch::sources::kind(&game) == "series" {
            return None;
        }
        self.watch_ensure_streams(&game, None, cx);
        self.watch_streams_section(key, cx)
    }

    fn watch_streams_section(&mut self, key: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.watch.playback.item.as_deref() != Some(key) {
            return None;
        }
        let streams = match &self.watch.playback.state {
            StreamsState::Idle => return None,
            StreamsState::Loading => {
                return Some(notice(tr!("Finding streams\u{2026}")));
            }
            StreamsState::Error(error) => return Some(notice(error.clone())),
            StreamsState::Ready(streams) => streams.clone(),
        };

        let heading = div()
            .mb(px(8.8))
            .font_family(theme::font_heading())
            .text_size(px(16.8))
            .line_height(px(20.))
            .font_weight(theme::W_BOLD)
            .text_color(theme::text_bright())
            .child(tr!("Streams"));
        let mut list = div().flex().flex_col().gap(px(6.));
        if streams.is_empty() {
            list = list.child(notice(tr!("No streams found for this title.")));
        }
        for (index, stream) in streams.iter().enumerate() {
            let label = stream_label(stream);
            let detail = stream_detail(stream, &label);
            let play_key = SharedString::from(key.to_owned());
            list = list.child(
                div()
                    .id(SharedString::from(format!("watch-stream-{index}")))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(14.))
                    .py(px(10.))
                    .rounded(px(10.))
                    .bg(theme::focus_card_fill(false))
                    .cursor_pointer()
                    .hover(|style| style.bg(theme::ink_a(0.12)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(game) = this.lib.as_ref().and_then(|lib| lib.get(&play_key)).cloned() else { return };
                        this.watch_play_stream(&game, index, cx);
                    }))
                    .child(icon(Icon::PlayArrow, px(18.), theme::text_muted()))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().truncate().text_size(px(14.)).font_weight(theme::W_BOLD).child(label))
                            .child(div().truncate().text_size(px(12.5)).text_color(theme::text_muted()).child(detail)),
                    ),
            );
        }
        Some(div().flex().flex_col().child(heading).child(list).into_any_element())
    }
}

/// A callback that says one thing, once: the player's first frame.
fn once(tx: futures::channel::oneshot::Sender<()>) -> impl FnMut() {
    let mut tx = Some(tx);
    move || {
        if let Some(tx) = tx.take() {
            let _ = tx.send(());
        }
    }
}

/// The picker's first selection: the episode the series goes on with, else the
/// first episode of the first season (the specials, season 0, are not it).
fn default_selection(details: &TitleDetails, resume: Option<&str>) -> Selection {
    let seasons = details.seasons();
    let first = Selection { season: seasons.iter().position(|season| *season > 0).unwrap_or(0), episode: 0 };
    let Some(resume) = resume else { return first };
    let Some(episode) = details.episode_with_id(resume) else { return first };
    let season = seasons.iter().position(|season| *season == episode.season).unwrap_or(0);
    let listed = seasons.get(season).copied().unwrap_or(episode.season);
    let episode = details.episodes_of(listed).position(|listed| listed.id == resume).unwrap_or(0);
    Selection { season, episode }
}

/// Where the pad goes when the card switches to `tab`: the stream list and the
/// two rails take it, while the details open on the episode list (◀ ▶ reaches the
/// card to scroll it).
fn tab_pane(tab: DetailTab) -> Pane {
    match tab {
        DetailTab::Details => Pane::List,
        DetailTab::Streams | DetailTab::Images | DetailTab::Community | DetailTab::Similar => Pane::Card,
    }
}

/// What is known about a title, and what came with it.
struct Answered {
    details: Option<TitleDetails>,
    /// The episode the series goes on with.
    resume: Option<GoesOn>,
    /// The library took a picture from it.
    art: bool,
}

/// Puts the answer's pictures where the card reads them, and says whether that
/// changed the library.
///
/// A catalogue can list a title with no poster (TMDB has none yet for an unreleased
/// show), and the card then draws the addon host's id-derived guess, a 404 for an id
/// it does not know. The answer just kept usually has the picture. The write happens
/// once per title, because the record carries the art after that.
fn adopt_art(app: &AppPaths, title: &TitleRef, drawn: &(Option<String>, Option<String>), details: &TitleDetails) -> bool {
    let offered = |current: &Option<String>, from_answer: &Option<String>| {
        from_answer.as_deref().is_some_and(|url| !url.trim().is_empty()) && current.as_deref() != from_answer.as_deref()
    };
    if !offered(&drawn.0, &details.poster) && !offered(&drawn.1, &details.background) {
        return false;
    }
    heronite_watch::library::adopt_cached_art(app, title).unwrap_or_else(|error| {
        log::warn!("watch art: {}:{}: {error:#}", title.provider, title.id);
        false
    })
}

/// Where a page opens, by its arrangement: **the details**, with the pad where
/// that arrangement puts its content — the list beside the card (Stage, Stage
/// Wide, Sheet), the card itself in Tabs (it is the only pane), or the marks in
/// Hero. A title is read before its streams.
fn watch_opening(style: crate::fork::watch::page_config::PageStyle) -> (DetailTab, Pane) {
    use crate::fork::watch::page_config::PageStyle;
    match style {
        PageStyle::Hero => (DetailTab::Details, Pane::Marks),
        PageStyle::Tabs => (DetailTab::Details, Pane::Card),
        PageStyle::Stage | PageStyle::StageWide | PageStyle::Sheet => (DetailTab::Details, Pane::List),
    }
}

/// The episode the picker shows: the chosen one of the chosen season.
pub(super) fn picked_episode(details: &TitleDetails, selection: Selection) -> Option<&Episode> {
    let season = details.seasons().get(selection.season).copied()?;
    details.episodes_of(season).nth(selection.episode)
}

/// The same episode in newer details: a list that grew or lost a season moves its
/// place, and the person picked the episode, not the place.
fn follow_selection(old: &TitleDetails, new: &TitleDetails, selection: Selection) -> Selection {
    let found = picked_episode(old, selection).and_then(|picked| {
        let episode = new.episodes.iter().find(|episode| episode.id == picked.id)?;
        Some(Selection {
            season: new.seasons().iter().position(|season| *season == episode.season)?,
            episode: new.episodes_of(episode.season).position(|other| other.id == picked.id)?,
        })
    });
    found.unwrap_or_else(|| clamp_selection(new, selection))
}

/// Keeps a selection inside the seasons and episodes the source lists.
fn clamp_selection(details: &TitleDetails, selection: Selection) -> Selection {
    let seasons = details.seasons();
    let season = selection.season.min(seasons.len().saturating_sub(1));
    let episodes = seasons.get(season).map(|season| details.episodes_of(*season).count()).unwrap_or(0);
    Selection { season, episode: selection.episode.min(episodes.saturating_sub(1)) }
}

fn notice(text: impl Into<SharedString>) -> AnyElement {
    div()
        .px(px(14.))
        .py(px(12.))
        .rounded(px(10.))
        .bg(theme::focus_card_fill(false))
        .text_size(px(13.))
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

/// A quality line if the addon gave one, else its name, else the addon.
fn stream_label(stream: &StreamChoice) -> String {
    if let Some(line) = stream.description.as_deref().and_then(|text| text.lines().map(str::trim).find(|line| is_quality(line))) {
        return line.to_owned();
    }
    if let Some(name) = stream.name.as_deref().and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty())) {
        return name.to_owned();
    }
    if !stream.addon.is_empty() {
        return stream.addon.clone();
    }
    tr!("Stream").to_string()
}

fn is_quality(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    ["2160p", "1440p", "1080p", "720p", "480p", "4k", "hdr"].iter().any(|quality| line.contains(quality))
}

/// The line under a stream's name: source, size, peers and what is left of
/// the addon's description.
fn stream_detail(stream: &StreamChoice, label: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !stream.addon.is_empty() {
        parts.push(stream.addon.clone());
    }
    if let Some(size) = stream.size_bytes {
        parts.push(heronite_epic::util::file_size_local(size as f64));
    }
    if let Some(seeders) = stream.seeders {
        parts.push(trn!(seeders, "{n} seeder", "{n} seeders"));
    }
    if let Some(description) = &stream.description {
        for line in description.lines().map(str::trim).filter(|line| !line.is_empty()) {
            if line == label || line.starts_with('\u{1f464}') || line.starts_with('\u{1f4be}') {
                continue;
            }
            if !parts.iter().any(|part| part == line) {
                parts.push(line.to_owned());
            }
        }
    }
    parts.join(" \u{b7} ")
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` brings gpui's `test` macro into scope.
    use core::prelude::v1::test;

    /// The view cannot be built in a unit test, so this reads the source: the
    /// desktop branch once called `watch_notify` itself and never returned.
    #[test]
    fn a_notice_ends_in_a_toast_or_a_console_card() {
        let source = include_str!("watch_playback.rs");
        let body = source.split("fn watch_notify(").nth(1).and_then(|rest| rest.split("\n    }\n").next()).unwrap();
        assert!(body.contains("self.console_notify(") && body.contains("self.show_toast("), "{body}");
        assert!(!body.contains("self.watch_notify("), "it must not call itself: {body}");
    }

    #[test]
    fn a_page_opens_on_its_details_and_the_pad_goes_where_the_style_puts_the_content() {
        use crate::fork::watch::page_config::PageStyle;
        for style in PageStyle::ALL.iter().copied() {
            assert_eq!(watch_opening(style).0, DetailTab::Details, "{style:?} opens on the details, never the streams");
        }
        assert_eq!(watch_opening(PageStyle::Tabs).1, Pane::Card, "Tabs' only pane is the card");
        assert_eq!(watch_opening(PageStyle::Stage).1, Pane::List, "the list holds the pad beside the card");
        assert_eq!(watch_opening(PageStyle::Sheet).1, Pane::List);
        assert_eq!(watch_opening(PageStyle::Hero).1, Pane::Marks, "Hero opens on its marks");
    }

    fn stream(name: &str, description: &str, seeders: u32, size: u64) -> StreamChoice {
        StreamChoice {
            addon: "Example Streams".into(),
            name: Some(name.into()),
            description: Some(description.into()),
            info_hash: Some("dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c".into()),
            seeders: Some(seeders),
            size_bytes: Some(size),
            ..StreamChoice::default()
        }
    }

    #[test]
    fn a_quality_line_names_the_stream() {
        let s = stream("Example Streams", "1080p\n\u{1f464} 123 \u{1f4be} 1.5 GB", 123, 1_500_000_000);
        assert_eq!(stream_label(&s), "1080p");
    }

    #[test]
    fn without_a_quality_the_addon_name_is_used() {
        let s = stream("Example Streams", "Direct\nA film", 0, 0);
        assert_eq!(stream_label(&s), "Example Streams");
    }

    #[test]
    fn the_detail_keeps_source_size_and_peers_once() {
        let s = stream("Example Streams", "1080p\n\u{1f464} 123 \u{1f4be} 1.5 GB", 123, 1_500_000_000);
        let detail = stream_detail(&s, "1080p");
        assert!(detail.contains("Example Streams"), "{detail}");
        assert!(detail.contains("123"), "{detail}");
        assert!(detail.contains(&heronite_epic::util::file_size_local(1_500_000_000.0)), "{detail}");
        assert!(!detail.contains("\u{1f464}"), "{detail}");
        assert!(!detail.contains("\u{1f4be}"), "{detail}");
    }

    fn episode(season: u32, number: u32) -> Episode {
        Episode { id: format!("tt1:{season}:{number}"), season, number, name: format!("S{season}E{number}"), ..Episode::default() }
    }

    fn series() -> TitleDetails {
        TitleDetails {
            kind: "series".into(),
            id: "tt1".into(),
            name: "A Series".into(),
            episodes: vec![episode(1, 1), episode(1, 2), episode(2, 1), episode(2, 2), episode(2, 3)],
            ..TitleDetails::default()
        }
    }

    #[test]
    fn the_picker_opens_on_the_stored_episode() {
        let details = series();
        assert_eq!(default_selection(&details, Some("tt1:2:2")), Selection { season: 1, episode: 1 });
        assert_eq!(default_selection(&details, None), Selection::default(), "no progress: the first episode");
        assert_eq!(default_selection(&details, Some("tt9:1:1")), Selection::default(), "an episode this title does not list");
    }

    #[test]
    fn the_card_takes_the_pad_for_the_streams_and_the_rails_and_the_list_for_the_details() {
        assert_eq!(tab_pane(DetailTab::Details), Pane::List);
        assert_eq!(tab_pane(DetailTab::Streams), Pane::Card);
        assert_eq!(tab_pane(DetailTab::Images), Pane::Card);
        assert_eq!(tab_pane(DetailTab::Community), Pane::Card);
        assert_eq!(tab_pane(DetailTab::Similar), Pane::Card);
        assert_eq!(Pane::default(), Pane::List);
        assert!(DetailTab::Community.is_rail() && DetailTab::Similar.is_rail());
        assert!(!DetailTab::Details.is_rail() && !DetailTab::Streams.is_rail() && !DetailTab::Images.is_rail());
    }

    #[test]
    fn the_tab_bar_walks_the_cards_a_title_has_and_wraps() {
        // No picture, no Images card.
        assert_eq!(DetailTab::tabs(0), [DetailTab::Details, DetailTab::Streams, DetailTab::Community, DetailTab::Similar]);
        assert_eq!(
            DetailTab::tabs(1),
            [DetailTab::Details, DetailTab::Streams, DetailTab::Images, DetailTab::Community, DetailTab::Similar]
        );
        assert_eq!(DETAIL_TABS, [DetailTab::Details, DetailTab::Streams, DetailTab::Images, DetailTab::Community, DetailTab::Similar]);

        let mut tab = DetailTab::Details;
        let mut order = Vec::new();
        for _ in 0..DetailTab::tabs(4).len() {
            tab = tab.next(true, 4);
            order.push(tab);
        }
        assert_eq!(order, [DetailTab::Streams, DetailTab::Images, DetailTab::Community, DetailTab::Similar, DetailTab::Details]);
        assert_eq!(DetailTab::Details.next(false, 4), DetailTab::Similar, "LB walks back from the first card");

        // Without a picture, the Images card is skipped entirely.
        assert_eq!(DetailTab::Streams.next(true, 0), DetailTab::Community);
        assert_eq!(DetailTab::Details.next(false, 0), DetailTab::Similar);
    }

    #[test]
    fn a_rail_is_a_grid_walked_by_the_pad() {
        // Seven cards, three to a row: 0 1 2 / 3 4 5 / 6.
        assert_eq!(rail_step(0, 3, 7, Pad::Right), Some(1));
        assert_eq!(rail_step(2, 3, 7, Pad::Right), Some(3), "past the row's end is the next row");
        assert_eq!(rail_step(6, 3, 7, Pad::Right), Some(6), "the last card is the end");
        assert_eq!(rail_step(4, 3, 7, Pad::Left), Some(3));
        assert_eq!(rail_step(0, 3, 7, Pad::Left), None, "the first card's ◀ leaves for the list");
        assert_eq!(rail_step(4, 3, 7, Pad::Up), Some(1), "a row above");
        assert_eq!(rail_step(1, 3, 7, Pad::Up), None, "the top row's ▲ leaves for the list");
        assert_eq!(rail_step(1, 3, 7, Pad::Down), Some(4));
        assert_eq!(rail_step(6, 3, 7, Pad::Down), Some(6), "the short last row stays put");
        assert_eq!(rail_step(4, 3, 7, Pad::A), None, "A is the caller's: it opens the card");
        assert_eq!(rail_step(0, 3, 0, Pad::Right), None, "an empty rail holds nothing");
        assert_eq!(rail_step(9, 3, 7, Pad::Left), Some(5), "a stale focus is clamped to the list");
    }

    #[test]
    fn a_selection_stays_inside_the_seasons_the_source_lists() {
        let details = series();
        assert_eq!(clamp_selection(&details, Selection { season: 9, episode: 9 }), Selection { season: 1, episode: 2 });
        assert_eq!(clamp_selection(&details, Selection { season: 0, episode: 9 }), Selection { season: 0, episode: 1 });
        assert_eq!(clamp_selection(&TitleDetails::default(), Selection { season: 3, episode: 3 }), Selection::default());
    }

    #[test]
    fn a_series_play_waits_for_episodes_it_does_not_have_yet() {
        let listed = TitleState::Ready(Arc::new(series()));
        assert_eq!(episodes_of_title(Some("show"), "show", &listed), Episodes::Listed);
        assert_eq!(episodes_of_title(Some("other"), "show", &listed), Episodes::Unasked);
        assert_eq!(episodes_of_title(None, "show", &TitleState::Idle), Episodes::Unasked);
        assert_eq!(episodes_of_title(Some("show"), "show", &TitleState::Loading), Episodes::Unasked);
        assert_eq!(episodes_of_title(Some("show"), "show", &TitleState::Missing), Episodes::NoneListed);
        assert_eq!(episodes_of_title(Some("show"), "show", &TitleState::Failed), Episodes::Unavailable);
        let mut empty = series();
        empty.episodes.clear();
        assert_eq!(episodes_of_title(Some("show"), "show", &TitleState::Ready(Arc::new(empty))), Episodes::NoneListed);
    }

    #[test]
    fn held_plays_are_dropped_and_a_running_one_is_not() {
        let stop = Arc::new(AtomicBool::new(false));
        let mut playback = WatchPlayback {
            pending: Some(None),
            series_pending: Some("show".into()),
            trailer_pending: Some("film".into()),
            running: Some(Running { key: "playing".into(), stop: stop.clone() }),
            ..Default::default()
        };
        playback.drop_held_for_other("show");
        assert_eq!(playback.series_pending.as_deref(), Some("show"), "its own details");
        assert_eq!(playback.trailer_pending, None, "another title took the page");
        playback.drop_held();
        assert_eq!((playback.pending.clone(), playback.series_pending.clone()), (None, None));
        assert!(playback.running.is_some() && !stop.load(Ordering::Relaxed));
    }

    fn ready_with(trailer: Option<&str>) -> TitleState {
        let trailers = trailer.map(|url| heronite_watch::metadata::Trailer { url: url.into(), ..Default::default() }).into_iter().collect();
        TitleState::Ready(Arc::new(TitleDetails { trailers, ..TitleDetails::default() }))
    }

    #[test]
    fn a_trailer_is_known_only_when_the_details_describe_the_title() {
        let ready = ready_with(Some("https://youtu.be/x"));
        assert!(matches!(trailer_of(Some("a"), "a", &ready), Trailer::Found(url) if url == "https://youtu.be/x"));
        assert!(matches!(trailer_of(Some("a"), "b", &ready), Trailer::Unasked), "the details describe another title");
        assert!(matches!(trailer_of(None, "a", &ready), Trailer::Unasked), "a cover never opened the page");
        assert!(matches!(trailer_of(Some("a"), "a", &ready_with(None)), Trailer::NotFound), "a title with no trailer");
        assert!(matches!(trailer_of(Some("a"), "a", &TitleState::Missing), Trailer::NotFound));
        assert!(matches!(trailer_of(Some("a"), "a", &TitleState::Failed), Trailer::Unavailable));
        assert!(matches!(trailer_of(Some("a"), "a", &TitleState::Loading), Trailer::Unasked));
    }
}

/// The rails state machine, without a window: both dead ends an independent
/// review found lived here, and neither was covered by a test.
#[cfg(test)]
mod rails_tests {
    use super::*;
    use core::prelude::v1::test;
    use std::collections::HashSet;

    #[test]
    fn a_page_that_cannot_be_kept_gives_up_instead_of_retrying_for_ever() {
        let mut rails = Rails::default();
        assert!(rails.enter("tt1", HashSet::new));
        for _ in 0..RAILS_TRIES {
            assert_eq!(rails.step(2), RailStep::Keep { missing: 2 });
            rails.began();
            assert_eq!(rails.step(2), RailStep::Wait, "a keep in flight is not asked for again");
            rails.kept();
            assert_eq!(rails.step(2), RailStep::Wait, "the load it asked for is still on its way");
            rails.reloaded();
        }
        assert_eq!(rails.step(2), RailStep::Failed { missing: 2 }, "the bound is reachable");
        assert!(!rails.enter("tt1", HashSet::new), "the same page is not a new one");
        assert_eq!(rails.step(2), RailStep::Failed { missing: 2 }, "and the failure stands");
        assert!(rails.enter("tt2", HashSet::new), "another page starts its own count");
        assert_eq!(rails.step(2), RailStep::Keep { missing: 2 });
    }

    #[test]
    fn a_failed_keep_is_recorded_so_the_count_does_not_restart() {
        // The blocker: a failed keep never recorded its page, so the next render
        // looked like a new one and the attempt count went back to zero.
        let mut rails = Rails::default();
        rails.enter("tt1", HashSet::new);
        rails.began();
        rails.keep_failed();
        assert!(rails.failed());
        assert!(!rails.enter("tt1", HashSet::new), "the failure is not wiped by the next render");
        assert!(rails.failed());
        assert_eq!(rails.step(1), RailStep::Keep { missing: 1 }, "one more attempt is still allowed");
    }

    #[test]
    fn a_lost_reload_lets_the_page_ask_again() {
        // The other blocker: a failed load left the wait set for ever.
        let mut rails = Rails::default();
        rails.enter("tt1", HashSet::new);
        rails.began();
        rails.kept();
        assert!(rails.was_waiting());
        assert_eq!(rails.step(1), RailStep::Wait);
        rails.reload_lost();
        assert!(!rails.was_waiting(), "the page asks again instead of waiting for ever");
        assert_eq!(rails.step(1), RailStep::Keep { missing: 1 });
    }

    #[test]
    fn a_page_with_every_title_kept_is_done() {
        let mut rails = Rails::default();
        assert!(rails.enter("tt1", || ["tt2".to_owned()].into_iter().collect()));
        assert!(rails.held().contains("tt2"), "the page reads what the projection held");
        assert_eq!(rails.step(0), RailStep::Done);
        assert!(!rails.enter("tt1", HashSet::new), "and asking again does not re-read it");
    }

    #[test]
    fn a_wait_is_said_once() {
        let mut rails = Rails::default();
        rails.enter("tt1", HashSet::new);
        rails.began();
        assert!(rails.speak(), "the first render says it");
        assert!(!rails.speak(), "the next one does not");
        rails.say();
        assert!(rails.spoke());
    }

    #[test]
    fn a_series_starts_at_its_first_season_and_goes_on_where_it_was_left() {
        let episode = |season: u32, number: u32| Episode { id: format!("tt1:{season}:{number}"), season, number, ..Default::default() };
        let details = TitleDetails { episodes: vec![episode(0, 1), episode(1, 1), episode(1, 2)], ..Default::default() };
        let opens = |resume| picked_episode(&details, default_selection(&details, resume)).map(Episode::code);
        assert_eq!(opens(None).as_deref(), Some("S1E1"), "not on the specials");
        assert_eq!(opens(Some("tt1:1:2")).as_deref(), Some("S1E2"));
        assert_eq!(opens(Some("tt1:9:9")).as_deref(), Some("S1E1"), "an episode the source does not list");
    }

    #[test]
    fn the_picked_episode_stays_picked_when_the_list_is_refreshed() {
        let episode = |season: u32, number: u32| Episode { id: format!("tt1:{season}:{number}"), season, number, ..Default::default() };
        let old = TitleDetails { episodes: vec![episode(2, 1), episode(2, 2)], ..Default::default() };
        let new = TitleDetails { episodes: vec![episode(1, 1), episode(2, 1), episode(2, 2)], ..Default::default() };
        let moved = follow_selection(&old, &new, Selection { season: 0, episode: 1 });
        assert_eq!(picked_episode(&new, moved).map(|episode| episode.id.as_str()), Some("tt1:2:2"));
    }
}
