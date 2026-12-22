//! What the Watch space has running outside the view, so a quit can end it in
//! order: the playback threads (mpv), a Stremio service start in flight and the
//! service this app started.
//!
//! The view cannot hold these: the quit has no handle on it, and switching space
//! or closing the window to the tray drops its state while mpv still ends.

use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use heronite_data::AppPaths;
use heronite_platform::process::{group_alive, signal_group, Signal};

/// How long a quit waits for the playback threads: mpv is killed 5 s after a
/// quit it ignores, and the whole-quit watchdog has other steps to pay for.
const WAIT: Duration = Duration::from_secs(7);

/// The service this app started, with where its "stop when done" setting lives.
pub struct Owned {
    pub child: Child,
    pub app: AppPaths,
}

/// The running work and the owned service. Generic so a test needs no process.
pub struct Registry<S> {
    inner: Mutex<Inner<S>>,
    ended: Condvar,
}

struct Inner<S> {
    quitting: bool,
    next: u64,
    jobs: Vec<(u64, Arc<AtomicBool>)>,
    service: Option<S>,
}

/// One running piece of work, listed until this is dropped.
pub struct Job<'a, S = Owned> {
    registry: &'a Registry<S>,
    id: u64,
}

impl<S> Drop for Job<'_, S> {
    fn drop(&mut self) {
        self.registry.lock().jobs.retain(|(id, _)| *id != self.id);
        self.registry.ended.notify_all();
    }
}

impl<S> Registry<S> {
    pub const fn new() -> Self {
        Self { inner: Mutex::new(Inner { quitting: false, next: 0, jobs: Vec::new(), service: None }), ended: Condvar::new() }
    }

    fn lock(&self) -> MutexGuard<'_, Inner<S>> {
        self.inner.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// Lists a piece of work that ends when `stop` is set. One that begins
    /// during a quit is told to stop at once.
    pub fn register(&self, stop: Arc<AtomicBool>) -> Job<'_, S> {
        let mut inner = self.lock();
        if inner.quitting {
            stop.store(true, Ordering::Relaxed);
        }
        inner.next += 1;
        let id = inner.next;
        inner.jobs.push((id, stop));
        Job { registry: self, id }
    }

    /// Keeps the service this app started; the one it replaces is handed back.
    pub fn own(&self, service: S) -> Option<S> {
        self.lock().service.replace(service)
    }

    /// Takes the service to stop it between sessions. `None` during a quit: the
    /// quit stops it itself, and waits while it does.
    pub fn release(&self) -> Option<S> {
        let mut inner = self.lock();
        if inner.quitting {
            return None;
        }
        inner.service.take()
    }

    /// The quit: asks everything to stop, waits up to `limit` for it, and hands
    /// over the service. Blocks, so never on the UI thread.
    pub fn finish(&self, limit: Duration) -> Option<S> {
        let mut inner = self.lock();
        inner.quitting = true;
        for (_, stop) in &inner.jobs {
            stop.store(true, Ordering::Relaxed);
        }
        let deadline = Instant::now() + limit;
        while !inner.jobs.is_empty() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                log::warn!("watch: {} still running after {limit:?}: quitting anyway", inner.jobs.len());
                break;
            }
            inner = self.ended.wait_timeout(inner, left).unwrap_or_else(|poison| poison.into_inner()).0;
        }
        inner.service.take()
    }
}

static REGISTRY: Registry<Owned> = Registry::new();

/// Lists a playback (or service) thread; move the guard into it.
pub fn running(stop: Arc<AtomicBool>) -> Job<'static> {
    REGISTRY.register(stop)
}

/// Keeps the service this app just started.
pub fn own_service(service: Owned) {
    if let Some(mut old) = REGISTRY.own(service) {
        stop_process(&mut old.child);
    }
}

/// Nobody needs the service any more: stops the one this app started, unless
/// the person asked to keep it warm. `true` when one is being stopped.
pub fn stop_service_if_done(app: &AppPaths) -> bool {
    if !heronite_watch::settings::read(app).stop_service_when_done {
        log::debug!("watch service: left running (Settings → Watch)");
        return false;
    }
    let Some(mut owned) = REGISTRY.release() else { return false };
    // Listed, so a quit that comes now waits for the grace period too.
    let job = running(Arc::default());
    // Signalling and waiting a grace period must not hold the UI thread.
    std::thread::Builder::new()
        .name("watch-service-stop".into())
        .spawn(move || {
            let _job = job;
            stop_process(&mut owned.child);
        })
        .ok();
    true
}

/// Ends the Watch space's work for a quit. Blocks, so never on the UI thread.
pub fn finish() {
    let Some(mut owned) = REGISTRY.finish(WAIT) else { return };
    if heronite_watch::settings::read(&owned.app).stop_service_when_done {
        stop_process(&mut owned.child);
    }
}

/// Ends a service this app started: its whole process group (the launcher
/// starts the runtime as a child of its own), asked first and killed after a
/// grace period.
pub fn stop_process(child: &mut Child) {
    let pid = child.id();
    if pid <= 1 {
        return;
    }
    signal_group(pid, Signal::Term);
    for _ in 0..30 {
        if !group_alive(pid) {
            let _ = child.wait();
            log::debug!("watch service: stopped");
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    signal_group(pid, Signal::Kill);
    let _ = child.wait();
    log::debug!("watch service: killed after the grace period");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::Registry;

    #[test]
    fn a_quit_asks_running_work_to_stop_and_waits_for_it() {
        let registry: &'static Registry<&str> = Box::leak(Box::new(Registry::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let job = registry.register(stop.clone());
        registry.own("service");
        let ended = Arc::new(AtomicBool::new(false));
        let (seen, done) = (stop.clone(), ended.clone());
        let player = std::thread::spawn(move || {
            let _job = job;
            while !seen.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
            // The save after mpv quit.
            std::thread::sleep(Duration::from_millis(50));
            done.store(true, Ordering::Relaxed);
        });
        assert_eq!(registry.finish(Duration::from_secs(5)), Some("service"));
        assert!(ended.load(Ordering::Relaxed), "the quit waited for the thread");
        player.join().unwrap();
    }

    #[test]
    fn a_stuck_thread_does_not_hold_the_quit_past_the_limit() {
        let registry: Registry<()> = Registry::new();
        let _job = registry.register(Arc::default());
        let start = Instant::now();
        assert_eq!(registry.finish(Duration::from_millis(50)), None);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn during_a_quit_new_work_stops_at_once_and_the_service_stays_with_the_quit() {
        let registry: Registry<u32> = Registry::new();
        assert_eq!(registry.own(1), None);
        assert_eq!(registry.own(2), Some(1), "the replaced one is handed back");
        assert_eq!(registry.release(), Some(2), "between sessions the view may stop it");
        registry.own(3);
        assert_eq!(registry.finish(Duration::ZERO), Some(3));
        let stop = Arc::new(AtomicBool::new(false));
        let _job = registry.register(stop.clone());
        assert!(stop.load(Ordering::Relaxed));
        registry.own(4);
        assert_eq!(registry.release(), None);
    }
}
