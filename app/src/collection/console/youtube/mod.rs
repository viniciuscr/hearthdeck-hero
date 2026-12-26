//! YouTube: the newest videos of the channels the account follows. The page is
//! [`view`]'s; this is where it meets the console, and what plays a video, which Home
//! uses too. The list, the sign-in and what was watched are `heronite_watch::youtube`'s.

mod view;

pub(super) use view::picture;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_watch::youtube::{self, Video};

use super::Screen;
use crate::collection::{CollectionView, Space};
use crate::console::kit;
use crate::console::{hint, Btn, Hint, Pad};
use crate::icons::Icon;
use crate::pages::Page;
use view::{YoutubeEvent, YoutubeView};

#[derive(Default)]
pub(super) struct YoutubeUi {
    view: Option<Entity<YoutubeView>>,
    events: Option<Subscription>,
    /// The menu has it: this machine can sign in, or someone did.
    there: bool,
    playing: Option<Playing>,
}

struct Playing {
    stop: Arc<AtomicBool>,
    /// The video's name until its picture is up: finding it takes seconds.
    opening: Option<SharedString>,
}

impl CollectionView {
    /// Looked at when the menu opens, not at every draw: it reads two files.
    pub(super) fn youtube_look(&mut self) {
        self.console.youtube.there =
            heronite_watch::available() && (youtube::signed_in(&self.app_paths) || youtube::configured(&self.app_paths));
    }

    pub(super) fn youtube_there(&self) -> bool {
        self.console.youtube.there
    }

    pub(super) fn open_youtube(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_space(Space::Games, cx);
        if self.console.youtube.view.is_none() {
            let (data, app) = (self.data_paths.clone(), self.app_paths.clone());
            let view = cx.new(|cx| YoutubeView::new(data, app, cx));
            self.console.youtube.events = Some(cx.subscribe_in(&view, window, |this, _, event: &YoutubeEvent, window, cx| match event {
                YoutubeEvent::Play(video) => this.youtube_play(video.clone(), cx),
                YoutubeEvent::Accounts => this.navigate(Page::Settings, window, cx),
                YoutubeEvent::Failed(error) => this.watch_notify(error.clone(), true, cx),
            }));
            self.console.youtube.view = Some(view);
        }
        self.console.results = false;
        self.console.screen = Screen::Youtube;
        cx.notify();
    }

    /// `false`: the menu's.
    pub(super) fn youtube_pad(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.console.youtube.view.clone() else { return false };
        view.update(cx, |view, cx| view.pad(pad, cx))
    }

    pub(super) fn youtube_hints(&self, cx: &App) -> Vec<Hint> {
        let mut hints = self.console.youtube.view.as_ref().map(|view| view.read(cx).hints()).unwrap_or_default();
        hints.push(hint(Btn::Start, tr!("Menu")));
        hints
    }

    pub(super) fn render_youtube(&mut self) -> AnyElement {
        let Some(view) = self.console.youtube.view.clone() else { return div().into_any_element() };
        div().relative().size_full().child(view).child(self.console_bar_over(view::TOP, view::SIDE)).into_any_element()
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
                if let Some(view) = &this.console.youtube.view {
                    view.update(cx, |_, cx| cx.notify());
                }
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

    /// What the menu calls it by.
    pub(super) fn youtube_icon() -> Icon {
        Icon::BrandYouTube
    }
}
