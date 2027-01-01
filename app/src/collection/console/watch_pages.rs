//! The Customize panel's Watch side: the page behind it, the home's rows, and
//! what the screen does when they change (`fork::watch::pages` holds the rules).

use gpui_kit::*;
use heronite_data::console_theme::{BackgroundSource, Layout};
use heronite_data::organize::release_year;
use heronite_data::CollectionGame;
use heronite_i18n::tr;

use super::super::CollectionView;
use super::hero::played_time;
use super::layouts::Filters;
use crate::collection::data::played_ago;
use crate::collection::watch_personal::Flag;
use crate::collection::Space;
use crate::console::list::Outcome;
use crate::console::look;
use crate::console::theme_rows::{self, Arg, Command, Host};
use crate::fork::watch::my_list;
use crate::fork::watch::pages::{self, Panel, Rails};

impl CollectionView {
    /// What the panel edits: the page on screen, and the home's rows with every
    /// one the sources offer.
    pub(super) fn watch_page_panel(&self) -> Panel {
        let offered = heronite_watch::collections::descriptors(&self.app_paths).into_iter().map(|(source, rail)| {
            let title = crate::fork::watch::rails::title(&rail);
            (rail.id, format!("{title} · {}", heronite_watch::collections::source_name(&source)))
        });
        let ids = heronite_watch::settings::read(&self.app_paths).home_rails;
        Panel { page: self.console_tab_spec().1.source, rails: Rails::new(&ids, offered.collect()) }
    }

    /// The home on screen has no row to show: A opens what it can.
    pub(super) fn watch_home_empty(&self) -> bool {
        let (_, spec) = self.console_tab_spec();
        self.space == Space::Watch
            && self.console.results.is_none()
            && spec.source == pages::HOME
            && matches!(spec.layout, Layout::Shelves | Layout::Cinema)
            && self.lib.is_some()
            && self.console_shelves(self.console.tab, &spec.source).is_empty()
    }

    /// An empty home shows no title's art: the last one would stay behind the
    /// words, and it can be a game's. The person's own picture stays.
    pub(super) fn watch_clear_empty_home(&mut self, cx: &mut Context<Self>) {
        let (_, spec) = self.console_tab_spec();
        let rows = !matches!(spec.layout, Layout::Grid | Layout::Wheel | Layout::Carousel);
        let empty_page = rows
            && self.space == Space::Watch
            && self.console.results.is_none()
            && spec.source.starts_with("type:")
            && self.lib.is_some()
            && self.console_shelves(self.console.tab, &spec.source).is_empty();
        if self.watch_home_empty() || empty_page {
            self.watch_clear_art(cx);
        }
    }

    /// Nothing is in focus: takes the last title's art from behind the page.
    pub(super) fn watch_clear_art(&mut self, cx: &mut Context<Self>) {
        if look::theme().background.source != BackgroundSource::Image {
            self.console_focus_game(None, cx);
            self.console.art_key = None;
            self.console.art_cur = None;
            self.console.art_layers = Default::default();
        }
    }

    /// A title's facts under its name, without the games' words and without the
    /// ones there is nothing to say about.
    pub(super) fn watch_fact_list(&self, g: &CollectionGame) -> Vec<(&'static str, String)> {
        if self.is_youtube() {
            return crate::fork::watch::videos::named_facts(g);
        }
        let last = self.console_last_played(g).as_deref().and_then(played_ago).map(|ago| (tr!("Last watched"), ago));
        let watched = played_time(g).map(|time| (tr!("Watched"), time));
        let year = release_year(g).map(|year| (tr!("Released"), year.to_string()));
        [last, watched, year].into_iter().flatten().collect()
    }

    /// What a layout's way into the whole library is in Watch, and how many it
    /// holds: My list, or everything when that page is off. `None` in Games.
    pub(super) fn watch_library_tile(&self) -> Option<(&'static str, String)> {
        if self.is_youtube() {
            let count = self.lib.as_ref().map_or(0, |lib| lib.games.len());
            return Some((tr!("All videos"), crate::fork::watch::videos::count(count)));
        }
        if self.space != Space::Watch {
            return None;
        }
        if self.on_catalogue_page() {
            return Some((tr!("All titles"), tr!("The whole catalogue, with its filters").to_owned()));
        }
        let list = self.watch_lists().first().copied().filter(|_| look::theme().tabs.iter().any(|tab| tab.source == my_list::SOURCE));
        Some(match list {
            Some(list) => (tr!("My list"), my_list::count(self.console_games(list.source()).len())),
            None => (tr!("All titles"), my_list::count(self.lib.as_ref().map_or(0, |lib| lib.games.len()))),
        })
    }

    /// Whether the page on screen browses a catalogue.
    fn on_catalogue_page(&self) -> bool {
        self.space == Space::Watch && crate::collection::watch_catalog::feed_kind(&self.console_tab_spec().1.source).is_some()
    }

    /// Opens the grid of the catalogue page on screen; `false` when it is not one.
    pub(super) fn watch_open_catalogue(&mut self) -> bool {
        let catalogue = self.on_catalogue_page();
        if catalogue {
            self.console.search.clear();
            let (target, _) = self.filters_target();
            self.tab_nav(target).grid.filters = Filters { sort: 0, ..Filters::default() };
            self.console_show_filtered();
        }
        catalogue
    }

    /// Opens what [`Self::watch_library_tile`] names; whether it was one of ours.
    pub(super) fn watch_open_library(&mut self) -> bool {
        if self.watch_open_catalogue() {
            return true;
        }
        self.space == Space::Watch && self.watch_lists().first().copied().is_some_and(|list| self.open_my_list(list.source()))
    }

    /// Applies a command of the panel; whether anything changed.
    pub(super) fn customize_change(&mut self, cmd: &Command, cx: &mut Context<Self>) -> bool {
        if self.space != Space::Watch {
            return theme_rows::change(self, cmd, cx);
        }
        if pages::is_rail(&cmd.id) {
            let changed = self.theme_state().is_some_and(|state| state.data.watch.rails.run(cmd));
            if changed {
                self.keep_home_rails(cx);
            }
            return changed;
        }
        if cmd.id == pages::RESET && self.console_tab_spec().1.source == pages::HOME {
            if let Some(state) = self.theme_state() {
                state.data.watch.rails.reset();
            }
            self.keep_home_rails(cx);
        }
        let changed = theme_rows::change(self, cmd, cx);
        if changed && ["page", "list.", "theme."].iter().any(|start| cmd.id.starts_with(start)) {
            self.follow_watch_page();
        }
        changed
    }

    /// A value changed or a row pressed on the panel; `false` when it is one of
    /// the theme's.
    pub(super) fn watch_page_outcome(&mut self, outcome: &Outcome, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.space != Space::Watch {
            return false;
        }
        match outcome {
            Outcome::Activate(id) if pages::is_add_rail(id) => {
                let Some(rows) = self.theme_state().map(|state| pages::rail_picks(&state.data.watch.rails)) else { return true };
                let add = id.to_string();
                self.open_sheet(tr!("Add a row"), None, rows, window, cx, move |view, picked, _, cx| {
                    view.customize_change(&Command::new(add.clone(), Arg::Pick(picked.to_owned())), cx);
                });
            }
            Outcome::Activate(id) if id.as_ref() == pages::RESET => {
                self.customize_change(&Command::new(pages::RESET, Arg::Press), cx);
            }
            // The start options wake the controller's watcher: the panel's own way.
            Outcome::Changed(id, value) if !id.starts_with("startup.") => {
                self.customize_change(&Command::changed(id, value.clone()), cx);
            }
            _ => return false,
        }
        true
    }

    /// The focused title of My list with the list it is shown in, when it is one a
    /// title can be taken off: what was watched is no list of its own.
    fn watch_list_to_leave(&self) -> Option<(std::sync::Arc<CollectionGame>, Flag)> {
        let (tab, spec) = self.console_shown_tab();
        if !self.is_my_list(&spec) {
            return None;
        }
        let game = self.lib.as_ref()?.get(self.selected.as_ref()?).cloned()?;
        let item = crate::fork::watch::sources::personal_item(&game);
        let on = |flag: Flag| flag.is_on(&self.watch.personal, &item);
        let flag = if matches!(spec.layout, Layout::Grid | Layout::Wheel | Layout::Carousel) {
            match self.watch_list_of(tab) {
                my_list::List::Watchlist => Some(Flag::Watchlist),
                my_list::List::Favourites => Some(Flag::Favourite),
                my_list::List::Watched => None,
            }
            .filter(|flag| on(*flag))
        } else {
            // Rows show every list at once.
            Flag::ALL.into_iter().find(|flag| on(*flag))
        };
        Some((game, flag?))
    }

    /// What R3 does on My list, for its hint.
    pub(super) fn watch_leave_label(&self) -> Option<&'static str> {
        self.watch_list_to_leave().map(|(_, flag)| match flag {
            Flag::Watchlist => tr!("Remove from watchlist"),
            Flag::Favourite => tr!("Remove from favourites"),
        })
    }

    /// Takes the focused title off the list My list shows it in. `false` elsewhere.
    pub(super) fn watch_remove_from_list(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((game, flag)) = self.watch_list_to_leave() else { return false };
        self.watch_toggle_personal(&game, flag, cx);
        // A failure was said; the title is then still on the list.
        if !flag.is_on(&self.watch.personal, &crate::fork::watch::sources::personal_item(&game)) {
            let title = game.title.clone();
            let said = match flag {
                Flag::Watchlist => tr!("{title} left your watchlist.", title = title),
                Flag::Favourite => tr!("{title} left your favourites.", title = title),
            };
            self.watch_notify(said, false, cx);
        }
        true
    }

    /// Takes the focused title off Continue watching. `false` when it is not there,
    /// so the press is still anybody's.
    pub(super) fn watch_remove_from_continue(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(game) = self.selected.as_ref().filter(|key| self.in_continue_watching(key)).and_then(|key| self.lib.as_ref()?.get(key))
        else {
            return false;
        };
        let title = game.title.clone();
        let removed = heronite_watch::continuing::remove(&self.app_paths, &heronite_watch::library::title_of_game(game));
        match removed {
            Ok(()) => {
                self.forget_watch_shelves();
                self.watch_notify(tr!("{title} left Continue watching. Play it to bring it back.", title = title), false, cx);
                // The account and the trackers hear of it, off this thread.
                self.watch_drain_trackers(cx);
            }
            Err(error) => {
                log::warn!("taking a title off Continue watching: {error:#}");
                self.watch_notify(tr!("Could not save that: {error}", error = format!("{error:#}")), true, cx);
            }
        }
        cx.notify();
        true
    }

    /// Writes the home's rows and draws them: what is here at once, what a
    /// source has to answer when the library's refresh brings it.
    fn keep_home_rails(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.theme_state().map(|state| state.data.watch.rails.ids()) else { return };
        if let Err(error) = heronite_watch::settings::update(&self.app_paths, |settings| settings.home_rails = ids) {
            log::warn!("saving the home's rows: {error:#}");
            if let Some(state) = self.theme_state() {
                state.set_error(error);
            }
        }
        self.forget_watch_shelves();
        self.reload(cx);
        cx.notify();
    }

    /// The pages may have moved: the screen stays on the one it showed, or goes
    /// home when that one was turned off.
    fn follow_watch_page(&mut self) {
        let Some(page) = self.theme_state().map(|state| state.data.watch.page.clone()) else { return };
        let tab = look::theme().tabs.iter().position(|tab| tab.source == page).unwrap_or(0);
        self.console.tab_navs.clear();
        self.console.tab = tab;
        crate::console::themes::remember_tab(&self.app_paths, tab);
        self.forget_watch_shelves();
    }
}
