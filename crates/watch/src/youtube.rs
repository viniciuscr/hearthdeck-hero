//! YouTube, as the app asks for it: the sign-in, and the newest videos of the
//! channels the account follows.
//!
//! The list is kept in the cache folder and shown from there at once; [`refresh`]
//! asks the account again, off the UI's thread.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Duration, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::provider::Credentials;
use heronite_watch_state::store::StoreCredentials;
use heronite_watch_youtube::auth::{self, Client};
use heronite_watch_youtube::{feed, CLIENT_FILE, PROVIDER};
use serde::{Deserialize, Serialize};

pub use heronite_watch_youtube::auth::{DeviceCode, Step, SLOW_DOWN};
pub use heronite_watch_youtube::{Channel, Video};
pub use library::{library, video, ROOT};
pub use picture::{other_pictures, picture};
pub use search::{forget_recent, found, only_found, search, Found, Length, Order, Query, Uploaded};
pub use seen::{mark, play, seen, started, Seen};

mod library;
mod picture;
mod search;
mod seen;

/// How long a list stands before the account is asked again.
const FRESH: Duration = Duration::minutes(60);
/// How long the channels followed stand: they change seldom, and cost some of the
/// client's daily limit.
const FOLLOWED: Duration = Duration::days(1);
/// How long a video stays in the list.
const KEPT: Duration = Duration::days(60);
/// How many channels are asked at the same time.
const AT_ONCE: usize = 8;

/// What the account follows and what is new there, the newest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Feed {
    pub channels: Vec<Channel>,
    pub videos: Vec<Video>,
    /// When every channel was last asked.
    pub asked: Option<DateTime<Utc>>,
    /// When the account was last asked which channels it follows.
    pub followed: Option<DateTime<Utc>>,
}

impl Feed {
    pub fn is_fresh(&self) -> bool {
        self.asked.is_some_and(|at| (Duration::zero()..FRESH).contains(&(Utc::now() - at)))
    }
}

/// Whether this machine has a Google client to sign in with.
pub fn configured(app: &AppPaths) -> bool {
    client(app).is_ok()
}

fn client(app: &AppPaths) -> Result<Client> {
    let path = app.config.join(CLIENT_FILE);
    let text = std::fs::read_to_string(&path).map_err(|error| match error.kind() {
        // The path names the account: the setup may have been run for another one.
        std::io::ErrorKind::NotFound => {
            anyhow!("YouTube needs your own Google client: run the setup script with --only youtube. It is not in {}.", path.display())
        }
        _ => anyhow!("The Google client in {} cannot be read: {error}.", path.display()),
    })?;
    Client::from_file(&text).ok_or_else(|| anyhow!("{} holds no Google client: delete it and run the setup again.", path.display()))
}

/// Why this machine cannot sign in, when it cannot.
pub fn problem(app: &AppPaths) -> Option<String> {
    client(app).err().map(|error| error.to_string())
}

pub fn signed_in(app: &AppPaths) -> bool {
    StoreCredentials::new(app).get(PROVIDER).ok().flatten().as_ref().and_then(auth::tokens_of).is_some()
}

/// Asks Google for a code to show.
pub fn start(app: &AppPaths) -> Result<DeviceCode> {
    auth::start(&UreqTransport::new(), &client(app)?)
}

/// Asks once whether the code was approved, and keeps the sign-in when it was.
pub fn poll(app: &AppPaths, code: &DeviceCode) -> Result<Step> {
    let step = auth::poll(&UreqTransport::new(), &client(app)?, code)?;
    if let Step::Approved(tokens) = &step {
        // Another account's list is not this one's.
        forget_feed(app);
        StoreCredentials::new(app).set(PROVIDER, &auth::secret_of(tokens)).context("keeping the YouTube sign-in")?;
    }
    Ok(step)
}

/// Forgets the account and its list here at once, and then tells Google. Blocking.
pub fn sign_out(app: &AppPaths) -> Result<()> {
    let store = StoreCredentials::new(app);
    let tokens = store.get(PROVIDER).ok().flatten().as_ref().and_then(auth::tokens_of);
    store.clear(PROVIDER).context("forgetting the YouTube sign-in")?;
    forget_feed(app);
    if let Some(Err(error)) = tokens.map(|tokens| auth::revoke(&UreqTransport::new(), &tokens)) {
        log::warn!("youtube: Google was not told of the sign-out: {error:#}");
    }
    Ok(())
}

fn feed_path(app: &AppPaths) -> PathBuf {
    app.cache.join("watch-youtube.json")
}

fn forget_feed(app: &AppPaths) {
    if let Err(error) = std::fs::remove_file(feed_path(app)) {
        if error.kind() != std::io::ErrorKind::NotFound {
            log::warn!("youtube: forgetting the list: {error}");
        }
    }
}

/// The list as it was last read. Asks nobody.
pub fn kept(app: &AppPaths) -> Feed {
    json_store::read(&feed_path(app)).unwrap_or_default()
}

/// The videos not watched or started here, the newest first.
pub fn unseen<'a>(feed: &'a Feed, seen: &'a BTreeMap<String, Seen>) -> impl Iterator<Item = &'a Video> {
    feed.videos.iter().filter(|video| !seen.get(&video.id).is_some_and(|seen| seen.finished || seen.is_started()))
}

/// Which version of the list, of what was watched and of the last search is on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version([Option<(SystemTime, u64)>; 3]);

/// Their version now, by three `stat`s.
pub fn version(app: &AppPaths) -> Version {
    let of = |path: PathBuf| {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    };
    Version([of(feed_path(app)), of(seen::path(app)), of(search::path(app))])
}

/// One question at a time: whoever waited finds the answer kept.
static ASKING: Mutex<()> = Mutex::new(());

/// Asks the account again when the list is old, or `now`. `None` when nothing was
/// asked: the list is fresh, or no one is signed in. Blocking.
pub fn refresh(app: &AppPaths, now: bool) -> Result<Option<Feed>> {
    let _one = ASKING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let old = kept(app);
    if (old.is_fresh() && !now) || !signed_in(app) {
        return Ok(None);
    }
    let http = UreqTransport::new();
    let access = client(app).and_then(|client| auth::access(&http, &client, &StoreCredentials::new(app)));
    let (token, refused) = match access {
        Ok(Some(token)) => (Some(token), None),
        Ok(None) => return Ok(None),
        Err(error) if old.channels.is_empty() => return Err(error),
        // The channels' feeds are public: known channels need no sign-in, which
        // Google ends every week for a client left in testing.
        Err(error) => (None, Some(error)),
    };
    let feed = read(&http, token.as_deref(), &old, now)?;
    // Signed out while it was asked: the list goes with the account.
    if !signed_in(app) {
        return Ok(None);
    }
    json_store::write(&feed_path(app), &feed).context("keeping the YouTube list")?;
    match refused {
        // Who asked is told; the list is as new as it can be.
        Some(error) if now => Err(error),
        Some(error) => {
            log::warn!("youtube: read without the account: {error:#}");
            Ok(Some(feed))
        }
        None => Ok(Some(feed)),
    }
}

/// Which channels the account follows, and when it said so: asked once a day, or
/// `now`. What `old` has stands when the account cannot be asked.
fn channels(http: &dyn Transport, token: Option<&str>, old: &Feed, now: bool) -> Result<(Vec<Channel>, Option<DateTime<Utc>>)> {
    let kept = || (old.channels.clone(), old.followed);
    let stands = old.followed.is_some_and(|at| (Duration::zero()..FOLLOWED).contains(&(Utc::now() - at)));
    let Some(token) = token.filter(|_| now || !stands) else { return Ok(kept()) };
    match feed::subscriptions(http, token) {
        Ok(channels) => Ok((channels, Some(Utc::now()))),
        Err(error) if !old.channels.is_empty() => {
            log::warn!("youtube: the channels followed stay as they were: {error:#}");
            Ok(kept())
        }
        Err(error) => Err(error),
    }
}

/// A channel that does not answer keeps the videos `old` has of it. Without a
/// `token` the channels `old` has are read, and no lengths.
fn read(http: &dyn Transport, token: Option<&str>, old: &Feed, now: bool) -> Result<Feed> {
    let (channels, followed) = channels(http, token, old, now)?;
    let mut videos: Vec<Video> = Vec::new();
    let mut failed: Vec<(&str, anyhow::Error)> = Vec::new();
    for some in channels.chunks(AT_ONCE) {
        let answers: Vec<_> = std::thread::scope(|scope| {
            let asked: Vec<_> = some.iter().map(|channel| scope.spawn(move || feed::newest(http, channel))).collect();
            asked.into_iter().map(|answer| answer.join().unwrap_or_else(|_| Err(anyhow!("asking a channel panicked")))).collect()
        });
        for (channel, answer) in some.iter().zip(answers) {
            match answer {
                Ok(found) => videos.extend(found),
                Err(error) => failed.push((channel.id.as_str(), error)),
            }
        }
    }
    // None answered: say why, and leave the list as it was.
    if failed.len() == channels.len() {
        if let Some((_, error)) = failed.pop() {
            return Err(error);
        }
    }
    if let Some((_, error)) = failed.first() {
        log::warn!("youtube: {} of {} channels did not answer: {error:#}", failed.len(), channels.len());
    }
    let silent: HashSet<&str> = failed.iter().map(|(id, _)| *id).collect();
    videos.extend(old.videos.iter().filter(|video| silent.contains(video.channel.as_str())).cloned());
    let oldest = Utc::now() - KEPT;
    videos.retain(|video| video.published > oldest);
    let known: HashMap<&str, &Video> = old.videos.iter().map(|video| (video.id.as_str(), video)).collect();
    for video in &mut videos {
        if let Some(old) = known.get(video.id.as_str()) {
            (video.seconds, video.live) = (old.seconds, old.live);
            video.picture.clone_from(&old.picture);
        }
    }
    if let Some(token) = token {
        // Asked again the next time: a video is worth showing without its length.
        match feed::with_lengths(http, token, videos.clone()) {
            Ok(measured) => videos = measured,
            Err(error) => log::warn!("youtube: the lengths are not known: {error:#}"),
        }
    }
    videos.sort_by_key(|video| std::cmp::Reverse(video.published));
    Ok(Feed { channels, videos, asked: Some(Utc::now()), followed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use heronite_data::paths::DataPaths;
    use heronite_watch_core::http::HttpStatus;
    use serde_json::{json, Value};
    use url::Url;

    /// Two channels; `UCquiet` refuses when `quiet` is set, and `UCloud` always
    /// has a video out an hour ago. `spent` is a client whose day is used up.
    #[derive(Default)]
    struct YouTube {
        quiet: bool,
        spent: bool,
    }

    impl Transport for YouTube {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            let upload = |id: &str, hours: i64| {
                let published = (Utc::now() - Duration::hours(hours)).to_rfc3339();
                format!(
                    r#"<feed xmlns:yt="urn:yt"><entry><yt:videoId>{id}</yt:videoId><title>{id}</title><published>{published}</published></entry></feed>"#
                )
                .into_bytes()
            };
            match url.as_str().contains("UULFquiet") {
                true if self.quiet => Err(HttpStatus::new(url, 500).into()),
                true => Ok(upload("older", 48)),
                false => Ok(upload("new", 1)),
            }
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            bail!("nothing is written")
        }
        fn get_bearer_answer(&self, url: &Url, _: &str) -> Result<(u16, Vec<u8>)> {
            let answer = if self.spent {
                return Ok((403, br#"{"error":{"errors":[{"reason":"quotaExceeded"}]}}"#.to_vec()));
            } else if url.as_str().contains("subscriptions") {
                json!({"items": (["UCquiet", "UCloud"].map(|id| json!({"snippet": {"title": id, "resourceId": {"channelId": id}}})))})
            } else {
                json!({"items": (["new", "older", "ancient"].map(|id| json!({"id": id, "contentDetails": {"duration": "PT10M"}})))})
            };
            Ok((200, answer.to_string().into_bytes()))
        }
    }

    fn ids(feed: &Feed) -> Vec<&str> {
        feed.videos.iter().map(|video| video.id.as_str()).collect()
    }

    #[test]
    fn the_newest_is_first_and_a_silent_channel_keeps_its_videos() {
        let all = read(&YouTube::default(), Some("token"), &Feed::default(), false).unwrap();
        assert_eq!(ids(&all), ["new", "older"]);
        assert_eq!(all.videos[0].seconds, Some(600));
        assert!(all.is_fresh());
        let again = read(&YouTube { quiet: true, ..YouTube::default() }, Some("token"), &all, false).unwrap();
        assert_eq!(ids(&again), ["new", "older"]);
    }

    #[test]
    fn an_old_video_leaves_the_list() {
        let mut old = read(&YouTube::default(), Some("token"), &Feed::default(), false).unwrap();
        old.videos[1].published = Utc::now() - KEPT - Duration::days(1);
        assert_eq!(ids(&read(&YouTube { quiet: true, ..YouTube::default() }, Some("token"), &old, false).unwrap()), ["new"]);
    }

    #[test]
    fn a_used_up_day_or_an_ended_sign_in_still_brings_the_new_videos() {
        let spent = YouTube { spent: true, ..YouTube::default() };
        assert!(read(&spent, Some("token"), &Feed::default(), true).is_err(), "no channel is known yet");
        let known = Feed { videos: Vec::new(), ..read(&YouTube::default(), Some("token"), &Feed::default(), false).unwrap() };
        for token in [Some("token"), None] {
            let feed = read(&spent, token, &known, true).unwrap();
            assert_eq!(ids(&feed), ["new", "older"]);
            assert_eq!((feed.videos[0].seconds, feed.videos[0].live), (None, false), "its length is not known");
            assert_eq!(feed.followed, known.followed, "the channels are asked for again when they are due");
        }
    }

    #[test]
    fn the_channels_followed_are_asked_for_once_a_day() {
        let mut old =
            Feed { channels: vec![Channel { id: "UCloud".into(), ..Channel::default() }], followed: Some(Utc::now()), ..Feed::default() };
        let count = |old: &Feed, now| read(&YouTube::default(), Some("token"), old, now).unwrap().channels.len();
        assert_eq!((count(&old, false), count(&old, true)), (1, 2), "or when the person asks");
        old.followed = Some(Utc::now() - FOLLOWED);
        assert_eq!(count(&old, false), 2);
    }

    #[test]
    fn nothing_is_asked_without_a_client_or_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        assert!(!configured(&app) && !signed_in(&app));
        assert!(start(&app).unwrap_err().to_string().contains("--only youtube"));
        assert_eq!(refresh(&app, true).unwrap(), None);
        std::fs::create_dir_all(&app.config).unwrap();
        let file = app.config.join(CLIENT_FILE);
        assert!(problem(&app).unwrap().contains(&file.display().to_string()), "it says where it looked");
        std::fs::write(app.config.join(CLIENT_FILE), r#"{"client_id":"a","client_secret":"b"}"#).unwrap();
        assert!(configured(&app));
    }
}
