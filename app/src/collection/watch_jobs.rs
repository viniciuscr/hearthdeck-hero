//! The Watch space's background jobs: the rails refresh and the trackers'
//! import pull.
//!
//! Fork-owned, like `watch_playback.rs`. Network work runs here and only here,
//! never inside a library load: the load reads the projection
//! (`heronite_watch::library::library`), and a job that wrote to it asks for the
//! reload that shows what it wrote. Both jobs are asked from one hook
//! (`watch_jobs_tick`, on each render of the Watch space), cost nothing until
//! they are due, and run off the UI thread one at a time.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;

use super::{CollectionView, Space};

/// How often the rails job asks whether a refresh is due. The asking is a
/// settings read; the refresh itself waits for its own window
/// (`heronite_watch::library`'s two minutes) or a rail turned on or off.
const RAILS_CHECK: Duration = Duration::from_secs(5);

/// How often the import pull is asked to catch up while Watch is on screen.
const IMPORT_EVERY: Duration = Duration::from_secs(15 * 60);

/// When each job last ran, and whether the rails job is running now.
#[derive(Default)]
pub(super) struct WatchJobs {
    rails_checked_at: Option<Instant>,
    rails_running: bool,
    import_at: Option<Instant>,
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
}

impl CollectionView {
    /// Starts whichever Watch job is due. Cheap when none is: two clock reads.
    pub(super) fn watch_jobs_tick(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.space, Space::Watch) {
            return;
        }
        if self.watch_jobs.rails_wanted() {
            self.watch_refresh_rails(cx);
        }
        if self.watch_jobs.import_wanted() {
            self.watch_jobs.import_at = Some(Instant::now());
            self.watch_tick_imports(cx);
        }
    }

    /// Asks the sources for the rails when they are due, and reloads the library
    /// when the projection changed. A failure keeps the last good library.
    fn watch_refresh_rails(&mut self, cx: &mut Context<Self>) {
        self.watch_jobs.rails_running = true;
        self.watch_jobs.rails_checked_at = Some(Instant::now());
        let app = self.app_paths.clone();
        cx.spawn(async move |this, cx| {
            let wrote = cx.background_spawn(async move { heronite_watch::library::refresh_if_due(&app) }).await;
            this.update(cx, |this, cx| {
                this.watch_jobs.rails_running = false;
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
}
