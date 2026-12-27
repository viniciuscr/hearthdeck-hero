//! The Watch space's state on the Collection view, and its background jobs.
//!
//! Fork-owned, like `watch_playback.rs`. `CollectionView` carries the whole
//! space as one field (`watch`), so upstream's struct and constructor gain one
//! line for it however the space grows.
//!
//! The jobs are the rails refresh and the trackers' import pull. Network work
//! runs here and only here,
//! never inside a library load: the load reads the projection
//! (`heronite_watch::library::library`), and a job that wrote to it asks for the
//! reload that shows what it wrote. Both jobs are asked from one hook
//! (`watch_jobs_tick`, on each render of the Watch space), cost nothing until
//! they are due, and run off the UI thread one at a time.

use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use heronite_data::Library;
use heronite_i18n::tr;

use super::{watch_catalog, watch_loading, watch_playback, watch_service, CollectionView, Space};

/// Everything the Watch space keeps on the Collection view.
#[derive(Default)]
pub(super) struct WatchSpace {
    /// The focused film's streams and its mpv session (`watch_playback.rs`).
    pub(super) playback: watch_playback::WatchPlayback,
    /// The play on its way to its first frame (`watch_loading.rs`).
    pub(super) loading: watch_loading::WatchLoading,
    /// The Stremio service this app started, if any (`watch_service.rs`).
    pub(super) service: watch_service::WatchService,
    /// The person's watchlist and favourites (`watch_personal.rs`).
    pub(super) personal: heronite_watch::personal::PersonalLibrary,
    /// Whether the shelf has been read from its file yet.
    pub(super) personal_ready: bool,
    /// The catalog feeds of the Movies and Series tabs (`watch_catalog.rs`).
    pub(super) catalog: watch_catalog::WatchCatalog,
    /// The collection rails the person has on, in the order they are drawn: read
    /// with the library (`load.rs`), because declaring one builds a transport and
    /// the home's rails are drawn on a render path.
    pub(super) collections: Vec<(String, heronite_watch::collections::CollectionDescriptor)>,
    /// The rails refresh and the import pull (below).
    pub(super) jobs: WatchJobs,
}

/// How often the rails job asks whether a refresh is due. The asking is a
/// settings read; the refresh itself waits for its own window
/// (`heronite_watch::library`'s two minutes) or a rail turned on or off.
const RAILS_CHECK: Duration = Duration::from_secs(5);

/// How often the import pull is asked to catch up while Watch is on screen.
const IMPORT_EVERY: Duration = Duration::from_secs(15 * 60);

/// How often what the trackers are still owed is tried again. Costs a file read
/// when nothing waits, and a retry keeps its own schedule.
const SEND_EVERY: Duration = Duration::from_secs(60);

/// When each job last ran, and whether the rails job is running now.
#[derive(Default)]
pub(super) struct WatchJobs {
    rails_checked_at: Option<Instant>,
    rails_running: bool,
    import_at: Option<Instant>,
    send_at: Option<Instant>,
    /// The library the games' fill was last kept clear of titles for.
    fill_checked: Option<Weak<Library>>,
}

impl WatchJobs {
    /// Whether the rails job should be asked now.
    fn rails_wanted(&self) -> bool {
        !self.rails_running && self.rails_checked_at.is_none_or(|at| at.elapsed() >= RAILS_CHECK)
    }

    /// Whether the import pull should be asked now.
    fn import_wanted(&self) -> bool {
        self.import_at.is_none_or(|at| at.elapsed() >= IMPORT_EVERY)
    }

    /// Whether the outbox should be tried now.
    fn send_wanted(&self) -> bool {
        self.send_at.is_none_or(|at| at.elapsed() >= SEND_EVERY)
    }

    /// Whether `lib` is a load not seen yet; it is from now on.
    fn new_load(&mut self, lib: &Arc<Library>) -> bool {
        let seen = self.fill_checked.as_ref().is_some_and(|last| std::ptr::eq(last.as_ptr(), Arc::as_ptr(lib)));
        if !seen {
            self.fill_checked = Some(Arc::downgrade(lib));
        }
        !seen
    }
}

impl CollectionView {
    /// Starts whichever Watch job is due. Cheap when none is: two clock reads.
    pub(super) fn watch_jobs_tick(&mut self, cx: &mut Context<Self>) {
        // In either space: the games' fill also runs while Games is on screen.
        if self.lib.as_ref().is_some_and(|lib| self.watch.jobs.new_load(lib)) {
            self.watch_leave_games_fill(cx);
        }
        // Home shows what was watched too: the services are heard from there, and the
        // sources' rails wait for the space that draws them.
        if self.space == Space::Youtube {
            self.youtube_tick(cx);
            return;
        }
        if !matches!(self.space, Space::Watch) && !self.on_home() {
            return;
        }
        if matches!(self.space, Space::Watch) && self.watch.jobs.rails_wanted() {
            self.watch_refresh_rails(cx);
        }
        if self.watch.jobs.import_wanted() {
            self.watch.jobs.import_at = Some(Instant::now());
            self.watch_tick_imports(cx);
        }
        if self.watch.jobs.send_wanted() {
            self.watch.jobs.send_at = Some(Instant::now());
            self.watch_send_due(cx);
        }
    }

    /// Keeps the titles a status was set on out of the games' automatic metadata
    /// fill (`heronite_watch::games_library`). After every load: the first one
    /// comes before the idle fill, and setting a status reloads.
    fn watch_leave_games_fill(&self, cx: &mut Context<Self>) {
        let games = self.data_paths.clone();
        cx.background_spawn(async move {
            match heronite_watch::games_library::leave_titles_out_of_the_fill(&games) {
                Ok(0) => {}
                Ok(n) => log::info!("watch: {n} title(s) kept out of the games' metadata fill"),
                Err(error) => log::warn!("watch: titles in the games' library: {error:#}"),
            }
        })
        .detach();
    }

    /// Whether "Update metadata" is refused because Watch is on screen; says
    /// where a title's details come from instead.
    pub(super) fn watch_refuses_game_metadata(&mut self, cx: &mut Context<Self>) -> bool {
        let refused = self.space.watches();
        if refused {
            self.show_toast(
                tr!("Films, series and videos get their details from Settings → Watch → Sources, not from the game sources."),
                false,
                cx,
            );
        }
        refused
    }

    /// Asks the sources for the rails when they are due, and reloads the library
    /// when the projection changed. A failure keeps the last good library.
    fn watch_refresh_rails(&mut self, cx: &mut Context<Self>) {
        self.watch.jobs.rails_running = true;
        self.watch.jobs.rails_checked_at = Some(Instant::now());
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let wrote = cx
                .background_spawn(async move {
                    let refreshed = heronite_watch::library::refresh_if_due(&app);
                    // An anime season watched to its end: the next one joins the
                    // library, for Continue watching to list.
                    let brought = heronite_watch::continuing::bring_next_seasons_if_due(&app).unwrap_or_else(|error| {
                        log::warn!("watch continuing: {error:#}");
                        false
                    });
                    refreshed.map(|wrote| wrote || brought)
                })
                .await;
            this.update(cx, |this, cx| {
                this.watch.jobs.rails_running = false;
                match wrote {
                    // A refresh that lands after the person left Watch is read by
                    // the next Watch load; the games' library is not reloaded for it.
                    Ok(true) if matches!(this.space, Space::Watch) => this.reload(cx),
                    Ok(_) => {}
                    Err(error) => log::warn!("movies provider: {error:#}; keeping the last library"),
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rails_job_is_asked_at_once_then_not_while_it_runs_or_inside_its_window() {
        let mut jobs = WatchJobs::default();
        assert!(jobs.rails_wanted(), "the first render in Watch asks");
        jobs.rails_running = true;
        jobs.rails_checked_at = Some(Instant::now());
        assert!(!jobs.rails_wanted(), "one refresh at a time");
        jobs.rails_running = false;
        assert!(!jobs.rails_wanted(), "and not again inside the window");
        jobs.rails_checked_at = Some(Instant::now() - RAILS_CHECK);
        assert!(jobs.rails_wanted(), "the window passed");
    }

    #[test]
    fn the_import_pull_is_asked_at_once_then_every_quarter_hour() {
        let mut jobs = WatchJobs::default();
        assert!(jobs.import_wanted());
        jobs.import_at = Some(Instant::now());
        assert!(!jobs.import_wanted());
        jobs.import_at = Some(Instant::now() - IMPORT_EVERY);
        assert!(jobs.import_wanted());
    }

    #[test]
    fn what_the_trackers_are_owed_is_tried_again_every_minute() {
        let mut jobs = WatchJobs::default();
        assert!(jobs.send_wanted(), "what a previous run left waiting");
        jobs.send_at = Some(Instant::now());
        assert!(!jobs.send_wanted());
        jobs.send_at = Some(Instant::now() - SEND_EVERY);
        assert!(jobs.send_wanted());
    }
}
