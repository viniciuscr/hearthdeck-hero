//! The Stremio service in the Collection: started when a torrent play needs it,
//! stopped again when the session ends if it is ours.
//!
//! Fork-owned, like `watch_playback.rs`. The app owns the process — it may use
//! `heronite_data::proc` and `heronite_platform::process` — while the protocol
//! crates never spawn anything. A service that was already running belongs to
//! the person (their desktop session usually starts it), so it is never
//! stopped here; only one this app started is, and only when
//! `heronite_watch::settings` says so.

use std::io::BufRead;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context as _, Result};
use gpui_kit::prelude::*;
use heronite_i18n::tr;
use heronite_watch::types::StreamChoice;

use super::CollectionView;
use crate::fork::watch::quit;
use crate::fork::watch::quit::stop_process as stop;

/// Where the service stands, as far as the view knows. The process this app
/// started is kept in `fork::watch::quit`, where a quit can reach it.
#[derive(Debug, Default, PartialEq)]
pub(super) enum WatchService {
    /// Not asked yet, or stopped.
    #[default]
    Down,
    /// A check, and a start when it needs one, is in flight. `wanted` is the
    /// play that waits for it; `None` once it was called off.
    Starting { wanted: Option<Box<Wanted>> },
    /// It answered last time: ours, or the person's. It may have died since,
    /// so a play still checks, only without saying it is starting.
    Up,
}

/// The play that waits for the service: exactly this stream, of this title and
/// episode.
#[derive(Debug, PartialEq)]
pub(super) struct Wanted {
    /// The Collection key.
    pub key: String,
    /// The episode, for a series.
    pub video: Option<String>,
    /// The stream's place in the list, for the page's selection.
    pub index: usize,
    pub stream: StreamChoice,
}

impl Wanted {
    /// Whether the page still shows what was asked for: `item` and `video` name
    /// the loaded stream list, `picked` the picker's episode when it has one.
    pub(super) fn still_shown(&self, item: Option<&str>, video: Option<&str>, picked: Option<&str>) -> bool {
        item == Some(self.key.as_str()) && video == self.video.as_deref() && picked.is_none_or(|picked| video == Some(picked))
    }
}

/// The check a play has to begin.
#[derive(Debug, PartialEq)]
pub(super) struct Begin {
    /// The service was not known to be up, so the person is told it starts.
    pub announce: bool,
}

impl WatchService {
    /// A torrent play asks for the service. The latest press wins; `None` when
    /// a check is already in flight, which will answer this one.
    pub(super) fn want(&mut self, next: Wanted) -> Option<Begin> {
        let begin = match self {
            Self::Starting { .. } => None,
            Self::Down => Some(Begin { announce: true }),
            Self::Up => Some(Begin { announce: false }),
        };
        *self = Self::Starting { wanted: Some(Box::new(next)) };
        begin
    }

    /// Calls off the waiting play; a start in flight goes on.
    pub(super) fn cancel(&mut self) {
        if let Self::Starting { wanted } = self {
            *wanted = None;
        }
    }

    /// The check came back: what still waits for it.
    pub(super) fn answered(&mut self, up: bool) -> Option<Wanted> {
        let before = std::mem::replace(self, if up { Self::Up } else { Self::Down });
        match before {
            Self::Starting { wanted } => wanted.map(|wanted| *wanted),
            _ => None,
        }
    }

    /// Whether a play waits for the answer.
    pub(super) fn waited_for(&self) -> bool {
        matches!(self, Self::Starting { wanted: Some(_) })
    }

    pub(super) fn starting(&self) -> bool {
        matches!(self, Self::Starting { .. })
    }
}

impl CollectionView {
    /// A torrent play: makes sure the service answers (starting it off the UI
    /// thread when it is down), then plays `wanted` if the page still shows it.
    pub(super) fn watch_service_play(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let game = self.lib.as_ref().and_then(|lib| lib.get(wanted.key.as_str())).cloned();
        let begin = self.watch.service.want(wanted);
        // A press while it starts takes its place, and waits for the same start.
        if let Some(game) = game.filter(|_| begin.as_ref().is_none_or(|begin| begin.announce)) {
            self.watch_loading_step(&game, tr!("Starting the Stremio service…"), cx);
        }
        if begin.is_none() {
            return;
        }
        cx.notify();
        let endpoints = heronite_watch::Endpoints::default();
        let app = self.app_paths.clone();
        // Listed, so a quit ends the start instead of leaving the process behind.
        let quitting = Arc::new(AtomicBool::new(false));
        let job = quit::running(quitting.clone());
        cx.spawn(async move |this, cx| {
            let owner = app.clone();
            let result = cx
                .background_spawn(async move {
                    let _job = job;
                    // `None`: it was already running, so it is not ours to stop.
                    start(&endpoints, &quitting).map(|child| {
                        if let Some(child) = child {
                            quit::own_service(quit::Owned { child, app: owner });
                        }
                    })
                })
                .await;
            let seen = this.update(cx, |this, cx| {
                let wanted = this.watch.service.answered(result.is_ok());
                match result {
                    Ok(()) => {
                        if let Some(wanted) = wanted {
                            this.watch_play_waiting(wanted, cx);
                        }
                    }
                    Err(error) => {
                        log::warn!("watch service: {error:#}");
                        if wanted.is_some() {
                            this.watch_loading_failed(
                                tr!("Could not start the Stremio service: {error}", error = format!("{error:#}")),
                                cx,
                            );
                        }
                    }
                }
                // Started for a play that did not happen: the same rule as the
                // end of a session.
                this.watch_service_finished(cx);
                this.watch_loading_settle();
                cx.notify();
            });
            // The view is gone, and with it whoever wanted the service.
            if seen.is_err() {
                quit::stop_service_if_done(&app);
            }
        })
        .detach();
    }

    /// The session ended: stop the service this app started, unless the person
    /// asked to keep it warm, or a play is waiting for it or running.
    pub(super) fn watch_service_finished(&mut self, cx: &mut Context<Self>) {
        if self.watch.service.starting() || self.watch_is_playing() {
            return;
        }
        if quit::stop_service_if_done(&self.app_paths) {
            self.watch.service = WatchService::Down;
            cx.notify();
        }
    }
}

/// Makes the local service answer: `Ok(None)` when it already did, `Ok(Some)`
/// with the process this app started otherwise. `quitting` ends the wait, and
/// the process with it.
pub(super) fn start(endpoints: &heronite_watch::Endpoints, quitting: &AtomicBool) -> Result<Option<Child>> {
    endpoints.validate()?;
    let base = &endpoints.streaming_server;
    if heronite_watch::service::is_up(base) {
        return Ok(None);
    }
    let launches = heronite_watch::service::launches();
    if launches.is_empty() {
        bail!(
            "Stremio Service is not installed. Install the stremio-service package, or set {} to its launcher or runtime.",
            heronite_watch::service::LAUNCHER_ENV
        );
    }
    // The headless runtime comes first; the launcher (which wants a tray icon)
    // only if that fails. Each failure is kept for the report.
    let mut failures: Vec<String> = Vec::new();
    for launch in launches {
        if quitting.load(Ordering::Relaxed) {
            bail!("the app is quitting");
        }
        let mut command = launch.command();
        heronite_platform::process::new_group(&mut command);
        let mut child = match heronite_data::proc::spawn(&mut command).with_context(|| format!("starting {}", launch.name())) {
            Ok(child) => child,
            Err(error) => {
                failures.push(format!("{}: {error:#}", launch.name()));
                continue;
            }
        };
        log::info!("watch service: started {}", launch.name());
        let errors = Tail::follow(&mut child);
        let deadline = Instant::now() + heronite_watch::service::ATTEMPT;
        loop {
            if quitting.load(Ordering::Relaxed) {
                stop(&mut child);
                bail!("the app is quitting");
            }
            if heronite_watch::service::is_up(base) {
                return Ok(Some(child));
            }
            if let Some(status) = child.try_wait().context("asking the service")? {
                failures.push(format!("{}: stopped at once ({status}){}", launch.name(), errors.last()));
                break;
            }
            if Instant::now() >= deadline {
                stop(&mut child);
                failures.push(format!(
                    "{}: no answer within {} s{}",
                    launch.name(),
                    heronite_watch::service::ATTEMPT.as_secs(),
                    errors.last()
                ));
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    bail!("the Stremio service did not start ({})", failures.join("; "))
}

/// The service's last error lines, kept for a failure report (a broken service
/// that exits at once should say why).
struct Tail(Arc<Mutex<String>>);

impl Tail {
    fn follow(child: &mut Child) -> Self {
        let tail = Arc::new(Mutex::new(String::new()));
        let Some(stderr) = child.stderr.take() else { return Self(tail) };
        let sink = tail.clone();
        std::thread::Builder::new()
            .name("watch-service-stderr".into())
            .spawn(move || {
                let mut reader = std::io::BufReader::new(stderr);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = line.trim_end();
                            if text.is_empty() {
                                continue;
                            }
                            log::debug!("watch service: {text}");
                            let mut kept = sink.lock().unwrap_or_else(|poison| poison.into_inner());
                            kept.push_str(text);
                            kept.push('\n');
                            if kept.len() > 4096 {
                                let mut cut = kept.len() - 4096;
                                while !kept.is_char_boundary(cut) {
                                    cut += 1;
                                }
                                kept.drain(..cut);
                            }
                        }
                    }
                }
            })
            .ok();
        Self(tail)
    }

    /// ` — the last lines`, or nothing when the service said nothing. The
    /// launcher prints "Error: …", "Caused by:" and the reason, so the reason
    /// comes with what failed.
    fn last(&self) -> String {
        let kept = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
        let lines: Vec<&str> = kept.lines().map(str::trim).filter(|line| !line.is_empty() && *line != "Caused by:").collect();
        if lines.is_empty() {
            return String::new();
        }
        format!(" — {}", lines[lines.len().saturating_sub(2)..].join(" — "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // `gpui_kit::*` brings gpui's `test` macro into scope.
    use core::prelude::v1::test;

    fn wanted(key: &str, video: Option<&str>, index: usize) -> Wanted {
        let stream = StreamChoice {
            addon: String::new(),
            name: None,
            description: None,
            url: None,
            info_hash: None,
            file_idx: None,
            behavior_hints: Default::default(),
            size_bytes: None,
            seeders: None,
        };
        Wanted { key: key.into(), video: video.map(str::to_owned), index, stream }
    }

    #[test]
    fn one_start_serves_the_latest_press() {
        let mut service = WatchService::Down;
        assert_eq!(service.want(wanted("show", Some("1:1"), 0)), Some(Begin { announce: true }));
        assert_eq!(service.want(wanted("show", Some("1:2"), 3)), None, "no second service");
        assert_eq!(service.answered(true), Some(wanted("show", Some("1:2"), 3)));
        assert_eq!(service, WatchService::Up);
        assert_eq!(service.want(wanted("film", None, 0)), Some(Begin { announce: false }), "checked again, quietly");
    }

    #[test]
    fn a_called_off_play_leaves_the_start_going() {
        let mut service = WatchService::Down;
        service.want(wanted("film", None, 0));
        service.cancel();
        assert!(service.starting());
        assert_eq!(service.answered(true), None);
        service.want(wanted("film", None, 0));
        assert!(service.answered(false).is_some(), "the failure is said to whoever waited");
        assert_eq!(service, WatchService::Down);
    }

    #[test]
    fn a_waiting_play_needs_the_same_title_and_episode() {
        let play = wanted("show", Some("1:1"), 0);
        assert!(play.still_shown(Some("show"), Some("1:1"), Some("1:1")));
        assert!(play.still_shown(Some("show"), Some("1:1"), None));
        assert!(!play.still_shown(Some("other"), Some("1:1"), None));
        assert!(!play.still_shown(Some("show"), Some("1:2"), None));
        assert!(!play.still_shown(Some("show"), Some("1:1"), Some("1:2")), "the picker moved on");
        assert!(!play.still_shown(None, None, None));
    }

    #[test]
    fn a_silent_service_says_nothing_in_the_report() {
        let tail = Tail(Arc::new(Mutex::new(String::new())));
        assert_eq!(tail.last(), "");
    }

    #[test]
    fn the_report_keeps_what_failed_and_why() {
        let tail = Tail(Arc::new(Mutex::new(
            "noise\nError: Failed to build tray icon\n\nCaused by:\n    Read-only file system (os error 30)\n".into(),
        )));
        assert_eq!(tail.last(), " — Error: Failed to build tray icon — Read-only file system (os error 30)");
    }

    /// The real service on this machine, opt-in: it starts the headless runtime,
    /// waits for `/settings`, and stops it again.
    #[test]
    #[ignore = "starts the installed Stremio service"]
    fn the_installed_service_starts_and_answers() {
        let endpoints = heronite_watch::Endpoints::default();
        let started = start(&endpoints, &AtomicBool::new(false)).expect("the service starts");
        let Some(mut child) = started else {
            // It was already running: nothing of ours to stop.
            assert!(heronite_watch::service::is_up(&endpoints.streaming_server));
            return;
        };
        assert!(heronite_watch::service::is_up(&endpoints.streaming_server), "the service answers");
        stop(&mut child);
        assert!(!heronite_watch::service::is_up(&endpoints.streaming_server), "it stops again");
    }

    #[cfg(unix)]
    #[test]
    fn stopping_takes_the_whole_process_group_down() {
        use heronite_platform::process::{group_alive, new_group};
        let mut command = std::process::Command::new("sleep");
        command.arg("30");
        new_group(&mut command);
        let mut child = command.spawn().unwrap();
        let pid = child.id();
        assert!(group_alive(pid), "the child leads its own group");
        stop(&mut child);
        assert!(!group_alive(pid), "the group is gone");
    }
}
