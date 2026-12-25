//! mpv command construction and supervision.
//!
//! Only http(s) streams are accepted. The IPC socket and the stream's address live
//! in a private `0700` directory: the address may carry the person's token, and any
//! program can read a command line. mpv itself keeps the screen
//! awake (`--stop-screensaver` defaults to yes).

use std::path::Path;

use anyhow::{bail, Result};
use heronite_watch_core::provider::StreamOrigin;
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayRequest {
    pub url: Url,
    /// Where the URL points; the scheme and host it may use follow from it.
    pub origin: StreamOrigin,
    pub start_ms: Option<u64>,
    pub title: Option<String>,
    /// How much picture to resolve: the title's best, or a trailer's ceiling.
    pub quality: Quality,
}

/// The picture a resolved stream may have. A film is worth the best the
/// provider offers; a trailer is not — its page (YouTube today) will happily
/// hand over 4K for thirty seconds, and the player would decode it at a cost
/// nobody asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// Whatever the source offers, best first: the player's own choice.
    #[default]
    Best,
    /// The best picture no taller than this many lines, with its best audio;
    /// a source with nothing that fits gets its best anyway.
    AtMost(u32),
}

/// The `--ytdl-format` that caps a yt-dlp-resolved page at `lines`. A page mpv
/// opens directly (a debrid file) never reads it.
///
/// H.264 first: it is the one 1080p codec nearly every GPU decodes in hardware,
/// while the page's default pick for that height is VP9 or AV1, which a machine
/// without those decoders plays in software and stutters on. A page without an
/// H.264 rendition falls back to its best at that height, then to anything.
fn ytdl_format(lines: u32) -> String {
    format!(
        "--ytdl-format=bestvideo[height<={lines}][vcodec^=avc1]+bestaudio/bestvideo[height<={lines}]+bestaudio/best[height<={lines}]/best"
    )
}

/// Where a session ended, in milliseconds. Target-independent, so a build
/// without a Unix player can still name its result type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlaybackOutcome {
    pub position_ms: u64,
    pub duration_ms: u64,
    /// Time the picture was actually moving: not the distance covered, so a skip
    /// ahead adds nothing, a pause adds nothing and a rewatch adds all of it.
    pub played_ms: u64,
}

/// How often a running session reports where it is: what a crash can cost.
pub const REPORT_EVERY: std::time::Duration = std::time::Duration::from_secs(20);

/// Counts the time a playback moves, from the positions the player reports.
#[cfg(any(unix, test))]
#[derive(Debug, Default)]
struct PlayClock {
    last: Option<(std::time::Instant, u64)>,
    played: std::time::Duration,
}

#[cfg(any(unix, test))]
impl PlayClock {
    /// Longer than this between two answers is a player that stopped answering,
    /// not time anyone watched.
    const LONGEST_GAP: std::time::Duration = std::time::Duration::from_secs(5);

    fn tick(&mut self, now: std::time::Instant, position_ms: u64) {
        if let Some((then, position)) = self.last {
            if position != position_ms {
                self.played += now.saturating_duration_since(then).min(Self::LONGEST_GAP);
            }
        }
        self.last = Some((now, position_ms));
    }

    fn played_ms(&self) -> u64 {
        self.played.as_millis() as u64
    }
}

/// What a run that ended amounts to. A stream that never showed a position is not
/// a playback: the start position is only what mpv was *asked* for, and reporting
/// it would save a dead link as if it had been watched. mpv says a file could not
/// be played with a failing status; one the person closed while it was loading is
/// an empty outcome, which nothing records.
#[cfg(any(unix, test))]
fn settle(observed: bool, success: bool, stopped: bool, outcome: PlaybackOutcome) -> Result<PlaybackOutcome> {
    if observed {
        return Ok(outcome);
    }
    if success || stopped {
        return Ok(PlaybackOutcome::default());
    }
    bail!("the player could not open this stream. Try another one.")
}

/// The playlist mpv opens the stream from. The URL must fit its origin (https
/// remotely, a loopback service locally); a parsed URL holds no line break, so it is
/// one entry.
pub fn playlist(request: &PlayRequest) -> Result<String> {
    if !request.origin.allows(&request.url) {
        let expected = match request.origin {
            StreamOrigin::Remote => "an https URL",
            StreamOrigin::LocalService => "a loopback service URL",
        };
        bail!("refusing a stream that is not {expected}: {}://{}", request.url.scheme(), request.url.host_str().unwrap_or("?"));
    }
    Ok(format!("#EXTM3U\n{}\n", request.url))
}

/// mpv's options. The address is never among them: it is in `playlist`.
pub fn mpv_arguments(request: &PlayRequest, ipc_socket: &Path, playlist: &Path) -> Vec<String> {
    // mpv's own default is `--hwdec=no`, so every stream was decoded on the CPU.
    // `auto-safe` asks for a hardware decoder where the machine has one and
    // falls back to software where it has none; on mpv 0.38+ it is mpv's plain
    // `auto`, and on older builds it leaves out the decoders known to be broken.
    let mut args = vec![
        "--fullscreen".to_owned(),
        "--force-window=yes".to_owned(),
        "--hwdec=auto-safe".to_owned(),
        format!("--input-ipc-server={}", ipc_socket.display()),
    ];
    if let Quality::AtMost(lines) = request.quality {
        args.push(ytdl_format(lines));
    }
    if let Some(ms) = request.start_ms {
        args.push(format!("--start={:.3}", ms as f64 / 1000.0));
    }
    if let Some(title) = &request.title {
        args.push(format!("--title={title}"));
    }
    args.push(format!("--playlist={}", playlist.display()));
    args
}

#[cfg(unix)]
mod unix {
    use std::io::{self, BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use serde_json::Value;

    use super::{mpv_arguments, playlist, settle, PlayClock, PlayRequest, PlaybackOutcome, REPORT_EVERY};

    /// `mpv` on `PATH`.
    pub fn find_mpv() -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|dir| dir.join("mpv")).find(|candidate| candidate.is_file())
    }

    /// Whether this mpv was built with SDL gamepad support (`--input-gamepad`).
    pub fn gamepad_supported(mpv: &Path) -> bool {
        static SUPPORTED: OnceLock<bool> = OnceLock::new();
        *SUPPORTED.get_or_init(|| {
            Command::new(mpv)
                .arg("--list-options")
                .output()
                .map(|output| String::from_utf8_lossy(&output.stdout).contains("input-gamepad"))
                .unwrap_or(false)
        })
    }

    /// One mpv run. Dropping it stops the player and removes the IPC folder.
    pub struct MpvSession {
        child: Child,
        ipc: Option<MpvIpc>,
        /// Held for its drop: a `TempDir` removes the folder with the socket and the
        /// address.
        _dir: tempfile::TempDir,
        position_ms: u64,
        duration_ms: u64,
        /// mpv reported a position: something really played.
        observed: bool,
        clock: PlayClock,
    }

    impl MpvSession {
        pub fn start(mpv: &Path, request: &PlayRequest, gamepad: bool) -> Result<Self> {
            // `TempDir` creates the folder `0700` atomically under a random
            // name, so a same-user process cannot pre-plant it as a symlink.
            let dir = tempfile::Builder::new().prefix("hearthdeck-mpv-").tempdir()?;
            let socket = dir.path().join("mpv.sock");
            let list = dir.path().join("stream.m3u");
            std::fs::write(&list, playlist(request)?)?;
            let mut args = mpv_arguments(request, &socket, &list);
            if gamepad {
                args.push("--input-gamepad=yes".to_owned());
            }
            let mut cmd = Command::new(mpv);
            cmd.args(&args);
            heronite_data::proc::guard(&mut cmd);
            let child = heronite_data::proc::spawn(&mut cmd).with_context(|| format!("starting {}", mpv.display()))?;
            let ipc = MpvIpc::connect_retry(&socket).ok();
            Ok(Self {
                child,
                ipc,
                _dir: dir,
                position_ms: request.start_ms.unwrap_or(0),
                duration_ms: 0,
                observed: false,
                clock: PlayClock::default(),
            })
        }

        /// Waits for mpv to exit, keeping the last position and duration.
        pub fn wait(&mut self) -> Result<PlaybackOutcome> {
            self.wait_until(&std::sync::atomic::AtomicBool::new(false), &mut |_| {})
        }

        fn outcome(&self) -> PlaybackOutcome {
            PlaybackOutcome { position_ms: self.position_ms, duration_ms: self.duration_ms, played_ms: self.clock.played_ms() }
        }

        /// [`wait`](Self::wait), quitting mpv once `stop` is set. `report` hears
        /// where the playback is, on this thread: at once when the picture starts,
        /// then every [`REPORT_EVERY`].
        pub fn wait_until(
            &mut self,
            stop: &std::sync::atomic::AtomicBool,
            report: &mut dyn FnMut(&PlaybackOutcome),
        ) -> Result<PlaybackOutcome> {
            use std::sync::atomic::Ordering;
            let mut stop_sent = None;
            let mut reported: Option<Instant> = None;
            let status = loop {
                if stop.load(Ordering::Relaxed) && stop_sent.is_none() {
                    self.stop();
                    stop_sent = Some(Instant::now());
                }
                if let Some(status) = self.child.try_wait()? {
                    break status;
                }
                // A player that ignored the IPC quit still ends within a wait.
                if stop_sent.is_some_and(|since| since.elapsed() > Duration::from_secs(5)) {
                    let _ = self.child.kill();
                }
                if let Some(ipc) = &mut self.ipc {
                    if let Some(position) = ipc.property("time-pos") {
                        self.position_ms = (position.max(0.) * 1000.) as u64;
                        self.observed = true;
                        self.clock.tick(Instant::now(), self.position_ms);
                    }
                    if let Some(duration) = ipc.property("duration") {
                        self.duration_ms = (duration.max(0.) * 1000.) as u64;
                    }
                }
                if self.observed && reported.is_none_or(|at| at.elapsed() >= REPORT_EVERY) {
                    reported = Some(Instant::now());
                    report(&self.outcome());
                }
                // Asked for its position now and then, but its end is seen at once: what
                // comes next is waiting for it.
                for _ in 0..7 {
                    std::thread::sleep(Duration::from_millis(100));
                    if self.child.try_wait()?.is_some() {
                        break;
                    }
                }
            };
            settle(self.observed, status.success(), stop_sent.is_some(), self.outcome())
        }

        pub fn stop(&mut self) {
            if let Some(ipc) = &mut self.ipc {
                let _ = ipc.command(&serde_json::json!({"command": ["quit"]}));
            }
        }
    }

    impl Drop for MpvSession {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            // `_dir` (a `TempDir`) removes the IPC folder here.
        }
    }

    struct MpvIpc {
        reader: BufReader<UnixStream>,
        writer: UnixStream,
        next_id: u64,
    }

    impl MpvIpc {
        fn connect(path: &Path) -> io::Result<Self> {
            let stream = UnixStream::connect(path)?;
            stream.set_read_timeout(Some(Duration::from_millis(250)))?;
            Ok(Self { reader: BufReader::new(stream.try_clone()?), writer: stream, next_id: 1 })
        }

        fn connect_retry(path: &Path) -> io::Result<Self> {
            let start = Instant::now();
            loop {
                match Self::connect(path) {
                    Ok(ipc) => return Ok(ipc),
                    Err(_) if start.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(100)),
                    Err(error) => return Err(error),
                }
            }
        }

        fn command(&mut self, command: &Value) -> io::Result<()> {
            let mut line = serde_json::to_string(command).map_err(io::Error::other)?;
            line.push('\n');
            self.writer.write_all(line.as_bytes())
        }

        fn property(&mut self, name: &str) -> Option<f64> {
            let id = self.next_id;
            self.next_id += 1;
            let command = serde_json::json!({"command": ["get_property", name], "request_id": id});
            if self.command(&command).is_err() {
                return None;
            }
            let deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < deadline {
                let mut line = String::new();
                match self.reader.read_line(&mut line) {
                    Ok(0) => return None,
                    Ok(_) => {
                        let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
                        if value.get("request_id").and_then(Value::as_u64) != Some(id) {
                            continue;
                        }
                        return value
                            .get("data")
                            .and_then(|data| data.as_f64().or_else(|| data.as_str().and_then(|text| text.parse().ok())));
                    }
                    Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                    Err(_) => return None,
                }
            }
            None
        }
    }

    /// Keeps the import used on a build that turns out to have no Unix path.
    #[allow(dead_code)]
    fn _assert_path(_: &Path) {}
}

#[cfg(unix)]
pub use unix::{find_mpv, gamepad_supported, MpvSession};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stream_that_never_played_is_an_error_not_a_position() {
        // A resumed title starts from what was asked for, forty minutes in.
        let asked = PlaybackOutcome { position_ms: 2_400_000, ..Default::default() };
        assert!(settle(false, false, false, asked.clone()).is_err(), "a dead link is said, not recorded");
        assert_eq!(settle(false, true, false, asked.clone()).unwrap(), PlaybackOutcome::default(), "closed while loading");
        assert_eq!(settle(false, false, true, asked).unwrap(), PlaybackOutcome::default(), "stopped from the app while loading");
        let played = PlaybackOutcome { position_ms: 2_460_000, duration_ms: 6_000_000, played_ms: 60_000 };
        assert_eq!(settle(true, false, false, played.clone()).unwrap(), played, "a link that died midway still played");
    }

    #[test]
    fn only_a_moving_picture_counts_as_watching() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut clock = PlayClock::default();
        clock.tick(at(0), 0);
        clock.tick(at(1), 1_000);
        assert_eq!(clock.played_ms(), 1_000);
        clock.tick(at(2), 3_600_000);
        assert_eq!(clock.played_ms(), 2_000, "skipping an hour ahead is one second of watching");
        clock.tick(at(3), 3_600_000);
        clock.tick(at(4), 3_600_000);
        assert_eq!(clock.played_ms(), 2_000, "a pause is none");
        clock.tick(at(5), 500);
        assert_eq!(clock.played_ms(), 3_000, "seeking back keeps what was watched");
        clock.tick(at(500), 9_000);
        assert_eq!(clock.played_ms(), 8_000, "a player that stopped answering is not eight minutes");
    }

    #[test]
    fn the_address_is_in_the_private_playlist_and_not_in_the_options() {
        let request = PlayRequest {
            url: Url::parse("http://127.0.0.1:11470/hash/0?token=secret").unwrap(),
            origin: StreamOrigin::LocalService,
            start_ms: Some(65_500),
            title: Some("A Film".into()),
            quality: Quality::Best,
        };
        let args = mpv_arguments(&request, Path::new("/tmp/ipc"), Path::new("/tmp/list"));
        assert!(args.iter().all(|arg| !arg.contains("secret")), "anyone can read a command line: {args:?}");
        assert!(args.contains(&"--playlist=/tmp/list".to_owned()));
        assert_eq!(
            playlist(&request).unwrap(),
            "#EXTM3U
http://127.0.0.1:11470/hash/0?token=secret
"
        );
        assert!(args.contains(&"--start=65.500".to_owned()));
    }

    #[test]
    fn a_trailers_picture_is_capped_and_a_films_is_not() {
        let request = |quality| PlayRequest {
            url: Url::parse("https://www.youtube.com/watch?v=x").unwrap(),
            origin: StreamOrigin::Remote,
            start_ms: None,
            title: None,
            quality,
        };
        let capped = mpv_arguments(&request(Quality::AtMost(1080)), Path::new("/tmp/ipc"), Path::new("/tmp/list"));
        let format = capped.iter().find(|arg| arg.starts_with("--ytdl-format=")).expect("a capped stream asks yt-dlp for a format");
        assert!(format.contains("[height<=1080]"), "full HD at most: {format}");
        assert!(
            format.contains("bestvideo[height<=1080][vcodec^=avc1]"),
            "H.264 first, which nearly every GPU decodes in hardware: {format}"
        );
        let best = mpv_arguments(&request(Quality::Best), Path::new("/tmp/ipc"), Path::new("/tmp/list"));
        assert!(best.iter().all(|arg| !arg.starts_with("--ytdl-format")), "a film is not capped: {best:?}");
    }

    #[test]
    fn every_stream_asks_for_hardware_decoding() {
        let request = PlayRequest {
            url: Url::parse("https://debrid.example/film").unwrap(),
            origin: StreamOrigin::Remote,
            start_ms: None,
            title: None,
            quality: Quality::Best,
        };
        let args = mpv_arguments(&request, Path::new("/tmp/ipc"), Path::new("/tmp/list"));
        assert!(args.contains(&"--hwdec=auto-safe".to_owned()), "software decoding is what stutters: {args:?}");
        assert!(args.contains(&"--fullscreen".to_owned()));
    }

    #[test]
    fn a_non_http_stream_is_refused() {
        let request = PlayRequest {
            url: Url::parse("file:///etc/passwd").unwrap(),
            origin: StreamOrigin::Remote,
            start_ms: None,
            title: None,
            quality: Quality::Best,
        };
        assert!(playlist(&request).is_err());
    }

    #[test]
    fn a_remote_stream_must_be_https() {
        let args = |url: &str| {
            let request = PlayRequest {
                url: Url::parse(url).unwrap(),
                origin: StreamOrigin::Remote,
                start_ms: None,
                title: None,
                quality: Quality::Best,
            };
            playlist(&request)
        };
        assert!(args("https://debrid.example/film").is_ok());
        assert!(args("http://debrid.example/film").is_err());
    }

    #[test]
    fn the_local_service_must_stay_on_loopback() {
        let args = |url: &str| {
            let request = PlayRequest {
                url: Url::parse(url).unwrap(),
                origin: StreamOrigin::LocalService,
                start_ms: None,
                title: None,
                quality: Quality::Best,
            };
            playlist(&request)
        };
        assert!(args("http://127.0.0.1:11470/hash/0").is_ok());
        assert!(args("http://localhost:11470/hash/0").is_ok());
        assert!(args("http://192.0.2.10:11470/hash/0").is_err());
    }
}
