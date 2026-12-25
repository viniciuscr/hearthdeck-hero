//! What the person sees between pressing Play on a title and its picture: the
//! same surfaces a starting game has. In console mode that is the launch screen
//! (the title's art and logo with the current step under it), on the desktop the
//! step, its bar and Cancel in Play's place.
//!
//! Fork-owned. The surfaces are upstream's (`console/launch_screen.rs`,
//! `launch_progress.rs`) and read the step from `preparing`; this only says which
//! step a play is at, and when it is over.

use std::sync::atomic::Ordering;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::CollectionGame;
use heronite_i18n::tr;

use super::CollectionView;

/// The play on its way: which title, from the press to the first frame.
#[derive(Debug, Default)]
pub(super) struct WatchLoading(Option<Title>);

#[derive(Debug, PartialEq)]
struct Title {
    /// The Collection key.
    key: String,
    /// What the launch surfaces know it by.
    app_name: String,
}

/// What a new step means for the screen.
#[derive(Debug, PartialEq)]
enum Begin {
    /// The play already on screen moved on.
    Same,
    /// A press on a title. `replaces` is the one it took over from.
    New { replaces: Option<String> },
}

impl WatchLoading {
    fn begin(&mut self, key: &str, app_name: &str) -> Begin {
        if self.is(key) {
            return Begin::Same;
        }
        let before = self.0.replace(Title { key: key.to_owned(), app_name: app_name.to_owned() });
        Begin::New { replaces: before.map(|title| title.app_name) }
    }

    fn is(&self, key: &str) -> bool {
        self.0.as_ref().is_some_and(|title| title.key == key)
    }

    fn end(&mut self) -> Option<String> {
        self.0.take().map(|title| title.app_name)
    }
}

impl CollectionView {
    /// The play of `game` is at `step`. The first one brings the launch screen up.
    pub(super) fn watch_loading_step(&mut self, game: &CollectionGame, step: &str, cx: &mut Context<Self>) {
        if let Begin::New { replaces } = self.watch.loading.begin(&game.key, &game.app_name) {
            if let Some(app) = replaces {
                self.preparing.remove(&app);
            }
            self.cover_watch(game, cx);
        }
        self.set_launch_step(game.app_name.clone(), step.to_owned(), true);
        self.refresh_groups();
        cx.notify();
    }

    /// Whether a play of this title is on its way.
    pub(super) fn watch_is_loading(&self, key: &str) -> bool {
        self.watch.loading.is(key)
    }

    /// The picture is up, or nothing waits any more: the launch screen leaves.
    pub(super) fn watch_loading_done(&mut self) {
        let Some(app) = self.watch.loading.end() else { return };
        self.preparing.remove(&app);
        self.uncover_watch(&app);
        self.refresh_groups();
    }

    /// The picture is up and another episode may follow it: nothing loads any more,
    /// but the launch screen stays behind the player for the next one.
    pub(super) fn watch_loading_parked(&mut self) {
        let Some(app) = self.watch.loading.end() else { return };
        self.preparing.remove(&app);
        self.park_watch(&app, tr!("Saving where you stopped\u{2026}").into());
        self.refresh_groups();
    }

    /// The play could not start. The launch screen says why when it is up, as it
    /// does for a game; otherwise it is a notice.
    pub(super) fn watch_loading_failed(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        let message = message.into();
        let app = self.watch.loading.end();
        if let Some(app) = &app {
            self.preparing.remove(app);
            self.refresh_groups();
        }
        if !app.is_some_and(|app| self.fail_watch_cover(&app, message.clone())) {
            self.watch_notify(message, true, cx);
        }
        cx.notify();
    }

    /// Ends a loading nothing is behind any more: a play that was called off, or
    /// an answer that came for a page nobody is on.
    pub(super) fn watch_loading_settle(&mut self) {
        let playback = &self.watch.playback;
        if !playback.holds_a_play() && !self.watch_is_playing() && !self.watch.service.waited_for() {
            self.watch_loading_done();
            self.unpark_watch();
        }
    }

    /// B on the launch screen, or Cancel: the play is called off. `false` when no
    /// title was loading.
    pub(super) fn watch_cancel_loading(&mut self) -> bool {
        if self.watch.loading.0.is_none() {
            return false;
        }
        self.watch_drop_held_plays();
        if let Some(stop) = self.watch.playback.running_stop() {
            stop.store(true, Ordering::Relaxed);
        }
        self.watch_loading_done();
        true
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::{Begin, WatchLoading};

    #[test]
    fn one_press_is_one_screen_however_many_steps_it_takes() {
        let mut loading = WatchLoading::default();
        assert_eq!(loading.begin("a", "app-a"), Begin::New { replaces: None });
        assert_eq!(loading.begin("a", "app-a"), Begin::Same, "the next step keeps the screen");
        assert!(loading.is("a") && !loading.is("b"));
        assert_eq!(loading.begin("b", "app-b"), Begin::New { replaces: Some("app-a".into()) });
        assert_eq!(loading.end().as_deref(), Some("app-b"));
        assert_eq!(loading.end(), None, "ending twice is harmless");
    }
}
