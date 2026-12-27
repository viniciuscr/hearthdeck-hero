//! Home: the screen the app starts on, over both spaces. What it shows and how it is
//! drawn is [`view`]'s; this is where it meets the console — the way in, the presses,
//! and what opens from it. The rules are in `heronite-home`; see `docs/HOME.md`.

mod data;
mod options;
mod view;

use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::console_theme::AButton;
use heronite_i18n::tr;
use heronite_watch::types::Title;

use super::sidebar::Item;
use super::Screen;
use crate::collection::{CollectionView, Space};
use crate::console::kit::u;
use crate::console::osk::{Osk, OskEvent};
use crate::console::{hint, look, Btn, Hint, Pad};
use crate::pages::Page;
use data::What;
use view::{HomeEvent, HomeView};

/// How many of the last played games Home is given.
const GAMES: usize = 12;

#[derive(Default)]
pub(super) struct HomeUi {
    view: Option<Entity<HomeView>>,
    events: Option<Subscription>,
    /// The page on screen was opened from Home: B goes back there.
    back: bool,
}

impl CollectionView {
    /// Whether Home is what the console shows.
    pub(in crate::collection) fn on_home(&self) -> bool {
        self.page == Page::Collection && self.console.screen == Screen::Home
    }

    /// Console mode just started: on Home, unless the person or a debug run says
    /// otherwise. A window that was on Watch stays there.
    pub(super) fn start_on_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.youtube_look();
        let theme_run = ["HERONITE_DEBUG_CONSOLE_PRESET", "HERONITE_DEBUG_CONSOLE_LAYOUT"];
        if self.space == Space::Games
            && !theme_run.iter().any(|name| crate::env::value(name).is_some())
            && heronite_home::settings::read(&self.app_paths).start
        {
            self.open_home(window, cx);
        }
    }

    pub(super) fn open_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_space(Space::Games, cx);
        if self.console.home.view.is_none() {
            let (data, app) = (self.data_paths.clone(), self.app_paths.clone());
            let view = cx.new(|cx| HomeView::new(data, app, cx));
            self.console.home.events =
                Some(cx.subscribe_in(&view, window, |this, _, event: &HomeEvent, window, cx| this.home_event(event, window, cx)));
            self.console.home.view = Some(view);
        }
        self.console.home.back = false;
        self.console.results = false;
        self.console.screen = Screen::Home;
        cx.notify();
    }

    pub(super) fn came_from_home(&self) -> bool {
        self.console.home.back
    }

    /// The page opened from Home was left.
    pub(super) fn back_to_home(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.console.home.back {
            self.open_home(window, cx);
        }
    }

    /// The menu went to a space itself: B there no longer leads to Home.
    pub(super) fn forget_way_home(&mut self, to: &Item) {
        if matches!(to, Item::Home | Item::Space(_) | Item::Go(Page::Collection)) {
            self.console.home.back = false;
        }
        // Its statistics can be open over Home: the space is then the one already on.
        if matches!(to, Item::Space(_)) && self.console.screen == Screen::Home {
            self.console.screen = Screen::Tabs;
        }
    }

    pub(super) fn open_home_options(&mut self, cx: &mut Context<Self>) {
        if let Some(view) = &self.console.home.view {
            view.update(cx, |view, cx| view.open_options(cx));
        }
    }

    /// Whether Home wants `pad` before the menu has it.
    pub(super) fn home_takes(&self, pad: Pad, cx: &App) -> bool {
        pad == Pad::Start && self.on_home() && self.console.home.view.as_ref().is_some_and(|view| view.read(cx).options_open())
    }

    pub(super) fn home_pad(&mut self, pad: Pad, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.console.home.view.clone() else { return false };
        view.update(cx, |view, cx| view.pad(pad, cx))
    }

    pub(super) fn home_hints(&self, cx: &App) -> Vec<Hint> {
        let Some(view) = &self.console.home.view else { return Vec::new() };
        let view = view.read(cx);
        if let Some(hints) = view.options_hints() {
            return hints;
        }
        let mut hints = match view.focused_card() {
            Some(_) if view.on_pick() => vec![hint(Btn::A, tr!("Open")), hint(Btn::R3, tr!("Pick another"))],
            Some(card) if matches!(card.what, What::Game) => {
                let play = self.primary_hint(&card.key).filter(|_| self.space == Space::Games);
                let details_first = look::theme().nav.a_button == AButton::Details;
                let (play_on, details_on) = if details_first { (Btn::X, Btn::A) } else { (Btn::A, Btn::X) };
                let mut hints: Vec<Hint> = play.map(|play| hint(play_on, play)).into_iter().collect();
                hints.insert(if details_first { 0 } else { hints.len() }, hint(details_on, tr!("Details")));
                hints
            }
            Some(card) if matches!(card.what, What::Video(_)) => {
                vec![hint(Btn::A, tr!("Play")), hint(Btn::R3, tr!("Mark as watched"))]
            }
            Some(_) => vec![hint(Btn::A, tr!("Open")), hint(Btn::R3, tr!("Remove from Continue watching"))],
            None => vec![hint(Btn::A, tr!("Open"))],
        };
        hints.push(hint(Btn::Y, tr!("Home options")));
        hints.push(hint(Btn::Start, tr!("Menu")));
        hints
    }

    pub(super) fn render_home(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(view) = self.console.home.view.clone() else { return div().into_any_element() };
        if self.space == Space::Games {
            if let Some(lib) = self.lib.clone() {
                let new = view.read(cx).library().is_none_or(|kept| !Arc::ptr_eq(kept, &lib));
                if new {
                    let mut games = self.console_games("recent");
                    games.sort_by(|a, b| b.last_played.cmp(&a.last_played));
                    games.truncate(GAMES);
                    view.update(cx, |view, cx| view.give(lib, games, cx));
                }
            }
        } else if !self.watch_is_opening() {
            // The title asked for never came: Home is over the games again.
            cx.defer_in(window, |this, window, cx| {
                if this.on_home() && this.space == Space::Watch {
                    this.open_home(window, cx);
                }
            });
        }
        div().relative().size_full().child(view).child(self.console_bar_over(view::TOP, view::SIDE)).into_any_element()
    }

    /// The running work and the status icons, at the right of a page that has its own top.
    pub(super) fn console_bar_over(&self, height: f32, side: f32) -> Div {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(u(height))
            .px(u(side))
            .flex()
            .items_center()
            .gap(u(22.))
            .child(div().flex_1())
            .children(self.activity_in_bar())
            .children(self.console_status_icons())
    }

    fn home_event(&mut self, event: &HomeEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            HomeEvent::Game(key, pad) => {
                // Its library is on its way back from a visit to Watch.
                if self.space != Space::Games || self.lib.is_none() {
                    return self.open_home(window, cx);
                }
                self.console.home.back = true;
                self.console_activate(key.clone(), *pad, window, cx);
            }
            HomeEvent::Title(id) => {
                if self.space == Space::Watch {
                    self.reload(cx);
                } else {
                    self.set_space(Space::Watch, cx);
                }
                self.watch_open_soon(id);
                // Home stays on screen until the title's page takes its place.
                self.console.screen = Screen::Home;
                self.console.home.back = true;
            }
            HomeEvent::Video(video) => self.youtube_play((**video).clone(), cx),
            HomeEvent::Remove(title) => self.home_remove(title, cx),
            HomeEvent::Space(space) => {
                self.set_space(*space, cx);
                self.console.screen = Screen::Tabs;
            }
            HomeEvent::Youtube => {
                self.set_space(Space::Youtube, cx);
                self.console.screen = Screen::Tabs;
                self.console.home.back = true;
            }
            HomeEvent::Statistics(space) => {
                // Each space has its own; leaving them comes back here.
                self.set_space(*space, cx);
                self.console.screen = Screen::Home;
                self.navigate(Page::Statistics, window, cx);
            }
            HomeEvent::AskPlace(current) => self.home_ask_place(current, cx),
        }
        cx.notify();
    }

    /// As R3 does in Watch (`watch_remove_from_continue`).
    fn home_remove(&mut self, title: &Title, cx: &mut Context<Self>) {
        match heronite_watch::continuing::remove(&self.app_paths, title) {
            Ok(()) => {
                self.watch_notify(tr!("{title} left Continue watching. Play it to bring it back.", title = title.name), false, cx);
                self.watch_drain_trackers(cx);
            }
            Err(error) => {
                log::warn!("taking a title off Continue watching: {error:#}");
                self.watch_notify(tr!("Could not save that: {error}", error = format!("{error:#}")), true, cx);
            }
        }
        if let Some(view) = &self.console.home.view {
            view.update(cx, |view, cx| view.look_again(cx));
        }
    }

    fn home_ask_place(&mut self, current: &str, cx: &mut Context<Self>) {
        let osk = cx.new(|_| Osk::new(tr!("Your city"), current));
        let sub = cx.subscribe(&osk, |this, _, event: &OskEvent, cx| {
            if let (OskEvent::Done(text), Some(view)) = (event, &this.console.home.view) {
                view.update(cx, |view, cx| view.find_place(text.trim().to_owned(), cx));
            }
            this.close_console_overlay(cx);
        });
        self.open_console_overlay(&osk, sub, cx);
    }
}
