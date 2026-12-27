//! YouTube's part of the console: its space (`Space::Youtube`) is drawn by the screens
//! Games and Watch have, and this is what they ask it — what a press does, what an empty
//! one says, when the channels are asked again — and what plays a video, which Home uses
//! too. What a tab or a shelf holds is `fork::watch::videos`'; the list, the sign-in and
//! what was watched are `heronite_watch::youtube`'s.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_watch::youtube::{self, Video};

use super::sources::keys;
use crate::collection::{CollectionView, Space};
use crate::console::kit;
use crate::console::{hint, Btn, Hint, Pad};
use crate::fork::watch::videos;
use crate::icons::Icon;
use crate::pages::Page;

/// How often the space looks whether the list is old, or was changed by Home; and
/// whether someone signed in, while nobody is.
const LOOK: Duration = Duration::from_secs(60);
const LOOK_FOR_ACCOUNT: Duration = Duration::from_secs(5);

mod search;

#[derive(Default)]
pub(super) struct YoutubeUi {
    search: search::SearchUi,
    /// The menu has it: this machine can sign in, or someone did.
    there: bool,
    signed_in: bool,
    playing: Option<Playing>,
    looked: Option<Instant>,
    asking: bool,
    /// The list on the disk when the library was last read from it.
    shown: youtube::Version,
    /// Why the channels could not be asked, for an empty space to say.
    problem: Option<String>,
}

struct Playing {
    stop: Arc<AtomicBool>,
    /// The video's name until its picture is up: finding it takes seconds.
    opening: Option<SharedString>,
}

impl CollectionView {
    pub(in crate::collection) fn is_youtube(&self) -> bool {
        self.space == Space::Youtube
    }

    /// Looked at when the menu opens, not at every draw: it reads two files.
    pub(super) fn youtube_look(&mut self) {
        self.console.youtube.signed_in = youtube::signed_in(&self.app_paths);
        self.console.youtube.there =
            heronite_watch::available() && (self.console.youtube.signed_in || youtube::configured(&self.app_paths));
    }

    pub(super) fn youtube_there(&self) -> bool {
        self.console.youtube.there
    }

    /// The space was just opened: the channels are asked at the next draw, if it is time.
    pub(in crate::collection) fn youtube_opened(&mut self) {
        self.youtube_look();
        self.console.youtube.looked = None;
        self.console.youtube.problem = None;
        self.console.youtube.shown = youtube::version(&self.app_paths);
        self.video_search_opened();
    }

    /// Asked at each draw of the space: a clock read, but once a minute. Not while a
    /// video plays, which writes where it is as it goes.
    pub(in crate::collection) fn youtube_tick(&mut self, cx: &mut Context<Self>) {
        self.video_search_tick(cx);
        let ui = &self.console.youtube;
        let every = if ui.signed_in { LOOK } else { LOOK_FOR_ACCOUNT };
        if ui.asking || ui.playing.is_some() || ui.looked.is_some_and(|at| at.elapsed() < every) {
            return;
        }
        self.youtube_ask(false, cx);
    }

    /// Asks the channels when the list is old, or `now`, which answers the person.
    fn youtube_ask(&mut self, now: bool, cx: &mut Context<Self>) {
        if self.console.youtube.asking {
            return;
        }
        self.console.youtube.asking = true;
        self.console.youtube.looked = Some(Instant::now());
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let asked = cx
                .background_spawn(async move {
                    let known: HashSet<String> = youtube::kept(&app).videos.into_iter().map(|video| video.id).collect();
                    let asked = youtube::refresh(&app, now);
                    asked.map(|feed| feed.map_or(0, |feed| feed.videos.iter().filter(|video| !known.contains(&video.id)).count()))
                })
                .await;
            this.update(cx, |this, cx| {
                this.console.youtube.asking = false;
                this.youtube_look();
                this.youtube_changed(cx);
                match asked {
                    Ok(new) => {
                        this.console.youtube.problem = None;
                        if now {
                            let said = if new > 0 { trn!(new, "{n} new video", "{n} new videos") } else { tr!("No new videos").to_owned() };
                            this.watch_notify(said, false, cx);
                        }
                    }
                    Err(error) => {
                        log::warn!("youtube: {error:#}");
                        this.console.youtube.problem = Some(format!("{error:#}"));
                        if now {
                            this.watch_notify(format!("{error:#}"), true, cx);
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the library again when the list, or what was watched, is another one than it
    /// was read from.
    fn youtube_changed(&mut self, cx: &mut Context<Self>) {
        let version = youtube::version(&self.app_paths);
        if self.is_youtube() && self.console.youtube.shown != version {
            self.console.youtube.shown = version;
            self.video_search_read();
            self.reload(cx);
        }
    }

    /// The videos of `source`, the newest first; or only the ones left part-way, the last
    /// one first.
    pub(super) fn video_keys(&self, source: &str, started: bool) -> Vec<SharedString> {
        let games = self.console_games(source);
        let games: Vec<_> = games.iter().map(|game| game.as_ref()).collect();
        let started = started.then(|| videos::of_shelf(&games, "recent")).flatten();
        keys(started.unwrap_or(games))
    }

    /// The last tile of a shelf: the grid, on the shelf's videos. `false` in another space.
    pub(super) fn open_video_shelf(&mut self, kind: &str) -> bool {
        if !self.is_youtube() {
            return false;
        }
        let (target, _) = self.filters_target();
        self.console.search.clear();
        let (state, channel) = videos::filters_of(kind);
        let filters = &mut self.tab_nav(target).grid.filters;
        *filters = super::layouts::Filters { sort: 0, kind: state, genre: channel, ..Default::default() };
        self.console_show_filtered();
        true
    }

    fn video_of(&self, key: &str) -> Option<Video> {
        let game = self.lib.as_ref()?.get(key)?;
        youtube::video(&self.app_paths, crate::fork::watch::sources::id(game))
    }

    pub(in crate::collection) fn youtube_play_key(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(video) = self.video_of(key) {
            self.youtube_play(video, cx);
        }
    }

    /// A and X on a video: play it, and say that it was watched or was not.
    pub(super) fn youtube_press(&mut self, key: &str, pad: Pad, cx: &mut Context<Self>) {
        if pad != Pad::X {
            return self.youtube_play_key(key, cx);
        }
        let Some(video) = self.video_of(key) else { return };
        let watched = !self.console_watched(key);
        match youtube::mark(&self.app_paths, &video, watched) {
            Ok(()) => self.youtube_changed(cx),
            Err(error) => self.watch_notify(format!("{error:#}"), true, cx),
        }
        cx.notify();
    }

    /// The presses that are not about a video. `false`: the layout's.
    pub(super) fn youtube_takes(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.on_video_search() {
            match pad {
                Pad::L3 => self.video_search_again(),
                Pad::A if self.video_search_waits() => self.console_search(window, cx),
                _ => return false,
            }
            return true;
        }
        match pad {
            Pad::L3 => self.youtube_ask(true, cx),
            Pad::A if self.youtube_is_empty() && !self.console.youtube.signed_in => self.navigate(Page::Settings, window, cx),
            // There is nothing for a layout to move over.
            _ if self.youtube_is_empty() => return !matches!(pad, Pad::B | Pad::LB | Pad::RB),
            _ => return false,
        }
        true
    }

    pub(super) fn youtube_hints(&self) -> Vec<Hint> {
        let mut hints = Vec::new();
        if let Some(key) = &self.selected {
            hints.push(hint(Btn::A, tr!("Play")));
            hints.push(hint(Btn::X, if self.console_watched(key) { tr!("Mark as not watched") } else { tr!("Mark as watched") }));
        } else if self.on_video_search() {
            hints.push(hint(Btn::A, tr!("Type")));
        }
        hints.push(hint(Btn::Y, tr!("Search")));
        hints.push(hint(Btn::L3, if self.on_video_search() { tr!("Search again") } else { tr!("Look for new videos") }));
        hints.extend(self.console_tab_hints());
        hints
    }

    /// Whether the space has no video at all: every screen but the search says the same then.
    pub(super) fn youtube_is_empty(&self) -> bool {
        self.is_youtube() && !self.on_video_search() && self.lib.is_some() && self.console_games("all").is_empty()
    }

    pub(super) fn youtube_empty_hints(&self) -> Vec<Hint> {
        let mut hints = vec![if self.console.youtube.signed_in {
            hint(Btn::L3, tr!("Look for new videos"))
        } else {
            hint(Btn::A, tr!("Open Settings"))
        }];
        hints.push(hint(Btn::Start, tr!("Menu")));
        hints
    }

    pub(super) fn render_youtube_empty(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.watch_clear_art(cx);
        let ui = &self.console.youtube;
        let (title, about) = if ui.signed_in && ui.asking {
            (tr!("Asking your channels\u{2026}").into(), SharedString::default())
        } else {
            videos::nothing_here(ui.signed_in, ui.problem.as_deref())
        };
        kit::empty(Icon::BrandYouTube, title, about).into_any_element()
    }

    /// Plays a video over whatever is on screen. One at a time.
    pub(super) fn youtube_play(&mut self, video: Video, cx: &mut Context<Self>) {
        if self.console.youtube.playing.is_some() || self.watch_is_playing() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        self.console.youtube.playing = Some(Playing { stop: stop.clone(), opening: Some(video.title.clone().into()) });
        let (shown_tx, shown_rx) = futures::channel::oneshot::channel();
        let (ended_tx, ended_rx) = futures::channel::oneshot::channel();
        // Listed, so a quit stops mpv and waits for the position to be saved.
        let job = crate::fork::watch::quit::running(stop.clone());
        let app = self.app_paths.clone();
        let started = std::thread::Builder::new().name("youtube-playback".into()).spawn(move || {
            let _job = job;
            let mut shown = Some(shown_tx);
            let played = youtube::play(&app, &video, &stop, &mut || {
                if let Some(shown) = shown.take() {
                    let _ = shown.send(());
                }
            });
            // One called off before its picture has nothing to say.
            let called_off = shown.is_some() && stop.load(Ordering::Relaxed);
            let _ = ended_tx.send(if called_off { Ok(()) } else { played });
        });
        if let Err(error) = started {
            log::warn!("youtube: no thread to play on: {error}");
        }
        cx.spawn(async move |this, cx| {
            if shown_rx.await.is_ok() {
                this.update(cx, |this, cx| {
                    if let Some(playing) = &mut this.console.youtube.playing {
                        playing.opening = None;
                    }
                    cx.notify();
                })
                .ok();
            }
            let ended = ended_rx.await;
            this.update(cx, |this, cx| {
                this.console.youtube.playing = None;
                if let Ok(Err(error)) = ended {
                    log::warn!("youtube: {error:#}");
                    this.watch_notify(tr!("Could not play the video: {error}", error = format!("{error:#}")), true, cx);
                }
                this.youtube_changed(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// While a video opens the pad is only for calling it off.
    pub(super) fn youtube_opening_takes(&mut self, pad: Pad) -> bool {
        let Some(playing) = self.console.youtube.playing.as_mut().filter(|playing| playing.opening.is_some()) else { return false };
        if pad == Pad::B {
            playing.stop.store(true, Ordering::Relaxed);
            playing.opening = None;
        }
        true
    }

    pub(super) fn render_youtube_opening(&self, window: &Window) -> Option<AnyElement> {
        let name = self.console.youtube.playing.as_ref()?.opening.clone()?;
        let body = div()
            .flex()
            .flex_col()
            .gap(kit::u(16.))
            .child(kit::body_text(name))
            .child(crate::services::widgets::busy_bar("youtube-opening", 4.));
        Some(kit::window_layer(window, kit::modal(tr!("Opening the video\u{2026}"), 560., body)))
    }
}
