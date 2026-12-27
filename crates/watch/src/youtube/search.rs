//! Searching all of YouTube, through yt-dlp, which plays the videos already: it needs
//! no account and none of the Google client's daily limit, where one search over the
//! Data API costs as much as a hundred of the other questions.

use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use base64::prelude::{Engine, BASE64_STANDARD};
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use serde::{Deserialize, Serialize};
use url::Url;

use super::{kept, seen, Video};

const PAGE: &str = "https://www.youtube.com/results";
/// How many videos a search brings.
const MOST: usize = 60;
/// How many searches are remembered.
const REMEMBERED: usize = 10;
/// A Short is left out, as it is everywhere here: a search does not say which is one,
/// but nothing else is this short.
const SHORT: f64 = 60.;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Which come first. YouTube takes no order by day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Order {
    #[default]
    Relevance,
    Views,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Length {
    #[default]
    Any,
    /// Under four minutes.
    Short,
    /// Up to twenty.
    Medium,
    Long,
}

/// How long ago a video came out, at the most.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Uploaded {
    #[default]
    Any,
    Today,
    Week,
    Month,
    Year,
}

impl Order {
    pub const ALL: [Order; 2] = [Order::Relevance, Order::Views];
}

impl Length {
    pub const ALL: [Length; 4] = [Length::Any, Length::Short, Length::Medium, Length::Long];
}

impl Uploaded {
    pub const ALL: [Uploaded; 5] = [Uploaded::Any, Uploaded::Today, Uploaded::Week, Uploaded::Month, Uploaded::Year];
}

/// What is asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    pub text: String,
    pub order: Order,
    pub length: Length,
    pub uploaded: Uploaded,
}

impl Query {
    fn page(&self) -> Result<Url> {
        Ok(Url::parse_with_params(PAGE, [("search_query", self.text.trim()), ("sp", &self.filters())])?)
    }

    /// The page's `sp`: the numbers its own filters send, as a small protobuf message.
    /// Videos only, without channels and playlists.
    fn filters(&self) -> String {
        let mut within = Vec::new();
        let day = match self.uploaded {
            Uploaded::Any => None,
            Uploaded::Today => Some(2),
            Uploaded::Week => Some(3),
            Uploaded::Month => Some(4),
            Uploaded::Year => Some(5),
        };
        within.extend(day.into_iter().flat_map(|day| [0x08, day]));
        within.extend([0x10, 1]);
        let length = match self.length {
            Length::Any => None,
            Length::Short => Some(1),
            Length::Long => Some(2),
            Length::Medium => Some(3),
        };
        within.extend(length.into_iter().flat_map(|length| [0x18, length]));
        let mut all: Vec<u8> = if self.order == Order::Views { vec![0x08, 3] } else { Vec::new() };
        all.extend([0x12, within.len() as u8]);
        all.extend(within);
        BASE64_STANDARD.encode(all)
    }
}

/// The last search and what it found, in YouTube's order, and the ones before it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Found {
    pub query: Query,
    pub videos: Vec<Video>,
    /// The words searched for, the last ones first.
    pub recent: Vec<String>,
}

impl Found {
    fn landed(self, query: Query, videos: Vec<Video>) -> Self {
        let mut recent = self.recent;
        let text = query.text.trim().to_owned();
        recent.retain(|kept| !kept.eq_ignore_ascii_case(&text));
        recent.insert(0, text);
        recent.truncate(REMEMBERED);
        Self { query, videos, recent }
    }
}

pub(super) fn path(app: &AppPaths) -> PathBuf {
    app.cache.join("watch-youtube-search.json")
}

/// The last search as it was kept. Asks nobody.
pub fn found(app: &AppPaths) -> Found {
    json_store::read(&path(app)).unwrap_or_default()
}

/// The ids only the search knows: in no channel followed, and not started or watched
/// here. The other pages leave them out.
pub fn only_found(app: &AppPaths, found: &Found) -> HashSet<String> {
    let (feed, seen) = (kept(app), seen(app));
    let known: HashSet<&str> = feed.videos.iter().map(|video| video.id.as_str()).chain(seen.keys().map(String::as_str)).collect();
    found.videos.iter().filter(|video| !known.contains(video.id.as_str())).map(|video| video.id.clone()).collect()
}

/// Forgets the searches made, and keeps the last one's videos.
pub fn forget_recent(app: &AppPaths) -> Result<()> {
    json_store::write(&path(app), &Found { recent: Vec::new(), ..found(app) }).context("forgetting the searches")
}

/// Searches, and keeps what was found. Blocking.
pub fn search(app: &AppPaths, query: &Query) -> Result<()> {
    let videos = read(&ask(query)?, Utc::now())?;
    json_store::write(&path(app), &found(app).landed(query.clone(), videos)).context("keeping what was found")
}

fn arguments(page: &Url) -> Vec<String> {
    let most = format!("1:{MOST}");
    // The person's own settings can change what it prints.
    ["--ignore-config", "--no-warnings", "--flat-playlist", "--dump-single-json", "--socket-timeout", "10", "--playlist-items", &most]
        .into_iter()
        // A result says "2 years ago": this makes a day of it.
        .chain(["--extractor-args", "youtubetab:approximate_date", "--", page.as_str()])
        .map(str::to_owned)
        .collect()
}

fn ask(query: &Query) -> Result<Vec<u8>> {
    let mut command = Command::new("yt-dlp");
    command.args(arguments(&query.page()?)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    heronite_data::proc::guard(&mut command);
    let mut child = heronite_data::proc::spawn(&mut command).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => anyhow!("yt-dlp is not installed: run the setup script again."),
        _ => anyhow!("yt-dlp could not start: {error}"),
    })?;
    // Read as it is written: a full pipe would stop it.
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let until = Instant::now() + TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            bail!("YouTube did not answer in time");
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    let read = |pipe: std::thread::JoinHandle<Vec<u8>>| pipe.join().unwrap_or_default();
    let (out, err) = (read(out), read(err));
    if !status.success() {
        let said = String::from_utf8_lossy(&err);
        bail!("{}", said.lines().last().filter(|line| !line.trim().is_empty()).unwrap_or("yt-dlp failed"));
    }
    Ok(out)
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut all);
        }
        all
    })
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    entries: Vec<Option<Entry>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    id: String,
    title: Option<String>,
    channel: Option<String>,
    channel_id: Option<String>,
    description: Option<String>,
    duration: Option<f64>,
    timestamp: Option<i64>,
    view_count: Option<u64>,
    live_status: Option<String>,
}

fn read(answer: &[u8], now: DateTime<Utc>) -> Result<Vec<Video>> {
    let answer: Answer = serde_json::from_slice(answer).context("reading YouTube's answer")?;
    let mut drawn = HashSet::new();
    Ok(answer.entries.into_iter().flatten().filter_map(|entry| video(entry, now)).filter(|video| drawn.insert(video.id.clone())).collect())
}

/// `None` for what cannot be played or is a Short.
fn video(entry: Entry, now: DateTime<Utc>) -> Option<Video> {
    let live = entry.live_status.as_deref() == Some("is_live");
    if entry.id.is_empty() || entry.live_status.as_deref() == Some("is_upcoming") {
        return None;
    }
    let seconds = entry.duration.filter(|seconds| *seconds > 0.);
    if !live && seconds.is_none_or(|seconds| seconds <= SHORT) {
        return None;
    }
    let published = entry.timestamp.and_then(|at| DateTime::from_timestamp(at, 0));
    let views = entry.view_count.map(|n| format!("{} {}", short(n), if live { "watching" } else { "views" }));
    let about = entry.description.map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
    Some(Video {
        title: entry.title.unwrap_or_else(|| entry.id.clone()),
        channel: entry.channel_id.unwrap_or_default(),
        by: entry.channel.unwrap_or_default(),
        // Only a live stream has no day, and it is on now.
        published: published.unwrap_or(now),
        // The page names a small one, whose address stops working: see `picture`.
        picture: String::new(),
        seconds: seconds.filter(|_| !live).map(|seconds| seconds as u64),
        live,
        about: views.into_iter().chain(about).collect::<Vec<_>>().join(" \u{b7} "),
        id: entry.id,
    })
}

/// `1.2M`.
fn short(n: u64) -> String {
    let (size, unit) = match n {
        0..=999 => return n.to_string(),
        1_000..=999_999 => (n / 100, "K"),
        1_000_000..=999_999_999 => (n / 100_000, "M"),
        _ => (n / 100_000_000, "B"),
    };
    match (size / 10, size % 10) {
        (whole, tenth) if whole < 10 && tenth > 0 => format!("{whole}.{tenth}{unit}"),
        (whole, _) => format!("{whole}{unit}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::paths::DataPaths;

    fn query(text: &str) -> Query {
        Query { text: text.into(), ..Query::default() }
    }

    #[test]
    fn the_filters_are_the_pages_own() {
        assert_eq!(query("a").filters(), "EgIQAQ==");
        let all = Query { order: Order::Views, length: Length::Long, uploaded: Uploaded::Week, ..query("a") };
        assert_eq!(all.filters(), "CAMSBggDEAEYAg==");
        assert_eq!(Query { length: Length::Medium, ..query("a") }.filters(), "EgQQARgD");
    }

    #[test]
    fn what_is_typed_stays_inside_the_address() {
        let arguments = arguments(&query(" --exec rm & x=1 ").page().unwrap());
        let last = arguments.last().unwrap();
        assert_eq!(arguments[arguments.len() - 2], "--");
        assert!(last.starts_with("https://www.youtube.com/results?search_query=--exec+rm+%26+x%3D1&sp="), "{last}");
    }

    #[test]
    fn an_answer_keeps_its_order_and_leaves_out_what_does_not_play() {
        let answer = br#"{"entries":[
            {"id":"b","title":"Second","channel":"One","channel_id":"UC1","duration":1295.0,"timestamp":1703721600,"view_count":17435165,"description":" A train. "},
            null,
            {"id":"s","title":"A Short","duration":42},
            {"id":"u","title":"Tomorrow","live_status":"is_upcoming"},
            {"id":"l","title":"Now","live_status":"is_live","view_count":1505,"duration":null,"timestamp":null},
            {"id":"b","title":"Again","duration":1295}
        ]}"#;
        let now = Utc::now();
        let videos = read(answer, now).unwrap();
        assert_eq!(videos.iter().map(|video| video.id.as_str()).collect::<Vec<_>>(), ["b", "l"]);
        assert_eq!((videos[0].seconds, videos[0].about.as_str()), (Some(1295), "17M views \u{b7} A train."));
        assert_eq!(videos[0].published.timestamp(), 1_703_721_600);
        assert!(videos[1].live && videos[1].seconds.is_none() && videos[1].published == now);
        assert_eq!(videos[1].about, "1.5K watching");
        assert!(read(br#"{"entries":[]}"#, now).unwrap().is_empty());
    }

    #[test]
    fn counts_are_short() {
        assert_eq!([7, 1_000, 1_250, 999_999, 2_900_000_000].map(short), ["7", "1K", "1.2K", "999K", "2.9B"]);
    }

    #[test]
    fn the_last_searches_are_kept_once_each() {
        let mut found = Found::default();
        for text in ["trains", "bread", "Trains"] {
            found = found.landed(query(text), Vec::new());
        }
        assert_eq!(found.recent, ["Trains", "bread"]);
        for n in 0..20 {
            found = found.landed(query(&n.to_string()), Vec::new());
        }
        assert_eq!(found.recent.len(), REMEMBERED);
    }

    #[test]
    fn a_video_started_from_a_search_is_no_longer_only_the_searchs() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        let answer = br#"{"entries":[{"id":"a","duration":300},{"id":"b","duration":300}]}"#;
        let landed = Found::default().landed(query("x"), read(answer, Utc::now()).unwrap());
        json_store::write(&path(&app), &landed).unwrap();
        assert_eq!(only_found(&app, &found(&app)).len(), 2);
        let library = super::super::library(&app, false).unwrap();
        assert_eq!(library.games.len(), 2, "the screens can draw them");
        super::super::mark(&app, &landed.videos[0], true).unwrap();
        assert_eq!(only_found(&app, &found(&app)), HashSet::from(["b".to_owned()]));
        forget_recent(&app).unwrap();
        let kept = found(&app);
        assert!(kept.recent.is_empty() && kept.videos.len() == 2);
    }
}
