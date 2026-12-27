//! The account's subscriptions, and each channel's newest videos.
//!
//! YouTube's Data API allows a client 10,000 units a day: fifty subscriptions, or the
//! lengths of fifty videos, cost one. A channel's newest videos come from its public
//! feed instead, which costs none and needs no sign-in.

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use heronite_watch_core::http::{http_status, Transport};

const API: &str = "https://www.googleapis.com/youtube/v3/";
const FEED: &str = "https://www.youtube.com/feeds/videos.xml";
/// The most parts a feed is read with: one has fifteen videos of about twenty each.
const FEED_NODES: u32 = 20_000;
/// The most entries the API gives, or takes, at once.
const PAGE: usize = 50;
/// The newest videos asked of a channel.
const NEWEST: usize = 10;
/// The longest a Short can be, in seconds.
const SHORT: u64 = 180;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub picture: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Video {
    pub id: String,
    pub title: String,
    /// The channel's id and name.
    pub channel: String,
    pub by: String,
    pub published: DateTime<Utc>,
    pub picture: String,
    /// `None` until it was asked for, and for a stream still live.
    #[serde(default)]
    pub seconds: Option<u64>,
    #[serde(default)]
    pub live: bool,
    /// What is said of it, when a search found it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
}

impl Video {
    /// The page the player opens.
    pub fn page(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.id)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    #[serde(default)]
    next_page_token: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Item {
    id: serde_json::Value,
    snippet: Snippet,
    content_details: Length,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Snippet {
    title: String,
    resource_id: Resource,
    thumbnails: HashMap<String, Picture>,
    live_broadcast_content: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Resource {
    channel_id: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Picture {
    url: String,
    width: u32,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Length {
    duration: String,
}

impl Snippet {
    /// The widest picture: the wide ones have no black bars.
    fn picture(&mut self) -> String {
        let widest = self.thumbnails.drain().map(|(_, picture)| picture).max_by_key(|picture| picture.width);
        widest.map(|picture| picture.url).filter(|url| url.starts_with("https://")).unwrap_or_default()
    }
}

/// `None` is a list that does not exist.
fn ask<T: DeserializeOwned>(http: &dyn Transport, token: &str, list: &str, query: &[(&str, &str)]) -> Result<Option<Page<T>>> {
    let url = Url::parse_with_params(&format!("{API}{list}"), query)?;
    let (status, body) = http.get_bearer_answer(&url, token).context("YouTube")?;
    if !matches!(status, 200 | 404) {
        // In Google's words: which limit it was, or what is not enabled.
        let said = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
        log::warn!("youtube: {list}: HTTP {status}: {}", said["error"]["message"].as_str().unwrap_or("no reason given"));
    }
    match status {
        200 => Ok(Some(serde_json::from_slice(&body).context("reading YouTube's answer")?)),
        404 => Ok(None),
        403 if String::from_utf8_lossy(&body).contains("quotaExceeded") => {
            bail!("Google says your Google client has no requests left today. If its console shows a limit of 0 Queries per day, it never had any: see BOOTSTRAP.md")
        }
        403 if String::from_utf8_lossy(&body).contains("accessNotConfigured") => {
            bail!("the YouTube Data API is not enabled for this machine's Google client")
        }
        status => bail!("YouTube: HTTP {status}"),
    }
}

/// Every channel the account follows.
pub fn subscriptions(http: &dyn Transport, token: &str) -> Result<Vec<Channel>> {
    let (mut channels, mut next) = (Vec::new(), String::new());
    let size = PAGE.to_string();
    // Far more pages than an account can have: an answer that loops ends.
    for _ in 0..100 {
        let mut query = vec![("part", "snippet"), ("mine", "true"), ("order", "alphabetical"), ("maxResults", &*size)];
        if !next.is_empty() {
            query.push(("pageToken", &*next));
        }
        let Some(page) = ask::<Item>(http, token, "subscriptions", &query)? else { break };
        channels.extend(page.items.into_iter().filter(|item| !item.snippet.resource_id.channel_id.is_empty()).map(|mut item| Channel {
            picture: item.snippet.picture(),
            id: item.snippet.resource_id.channel_id,
            name: item.snippet.title,
        }));
        next = page.next_page_token;
        if next.is_empty() {
            break;
        }
    }
    Ok(channels)
}

/// The channel's newest videos, without its Shorts.
///
/// YouTube keeps a list of a channel's ordinary videos beside the one of all its
/// uploads; it is not documented, so when it is not there the uploads are asked
/// for, and [`with_lengths`] tells the Shorts by how long they are.
pub fn newest(http: &dyn Transport, channel: &Channel) -> Result<Vec<Video>> {
    let Some(rest) = channel.id.strip_prefix("UC") else { return Ok(Vec::new()) };
    for kind in ["UULF", "UU"] {
        let url = Url::parse_with_params(FEED, [("playlist_id", format!("{kind}{rest}"))])?;
        match http.get(&url) {
            Ok(body) => return videos(&body, channel),
            Err(error) if http_status(&error) == Some(404) => {}
            Err(error) => return Err(error.context("YouTube")),
        }
    }
    Ok(Vec::new())
}

fn videos(feed: &[u8], channel: &Channel) -> Result<Vec<Video>> {
    let text = std::str::from_utf8(feed).context("reading a channel's feed")?;
    let options = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: FEED_NODES, ..Default::default() };
    let feed = roxmltree::Document::parse_with_options(text, options).context("reading a channel's feed")?;
    let entries = feed.root_element().children().filter(|node| node.tag_name().name() == "entry");
    Ok(entries.filter_map(|entry| video(entry, channel)).take(NEWEST).collect())
}

/// `None` for an entry without a video or its day.
fn video(entry: roxmltree::Node, channel: &Channel) -> Option<Video> {
    let text = |name: &str| entry.children().find(|node| node.tag_name().name() == name)?.text().map(str::trim);
    let published = DateTime::parse_from_rfc3339(text("published")?).ok()?.to_utc();
    let picture = entry.descendants().find(|node| node.tag_name().name() == "thumbnail").and_then(|node| node.attribute("url"));
    Some(Video {
        picture: picture.filter(|url| url.starts_with("https://")).unwrap_or_default().to_owned(),
        id: text("videoId").filter(|id| !id.is_empty())?.to_owned(),
        title: text("title").unwrap_or_default().to_owned(),
        channel: channel.id.clone(),
        by: channel.name.clone(),
        published,
        seconds: None,
        live: false,
        about: String::new(),
    })
}

/// Fills in the lengths not known yet, with the wide picture a feed does not name,
/// and leaves out what turns out to be a Short, a stream announced for later, or gone.
pub fn with_lengths(http: &dyn Transport, token: &str, videos: Vec<Video>) -> Result<Vec<Video>> {
    let unknown: Vec<&str> = videos.iter().filter(|video| video.seconds.is_none()).map(|video| video.id.as_str()).collect();
    let mut found: HashMap<String, (Option<u64>, String)> = HashMap::new();
    for ids in unknown.chunks(PAGE) {
        let ids = ids.join(",");
        let page = ask::<Item>(http, token, "videos", &[("part", "contentDetails,snippet"), ("id", &*ids)])?;
        for mut item in page.into_iter().flat_map(|page| page.items) {
            let picture = item.snippet.picture();
            let Some(id) = item.id.as_str().map(str::to_owned) else { continue };
            match item.snippet.live_broadcast_content.as_str() {
                "upcoming" => {}
                "live" => {
                    found.insert(id, (None, picture));
                }
                _ => {
                    if let Some(length) = seconds(&item.content_details.duration).filter(|length| *length > SHORT) {
                        found.insert(id, (Some(length), picture));
                    }
                }
            }
        }
    }
    let known = |mut video: Video| {
        if video.seconds.is_none() {
            let (seconds, picture) = found.get(&video.id)?;
            (video.seconds, video.live) = (*seconds, seconds.is_none());
            if !picture.is_empty() {
                video.picture.clone_from(picture);
            }
        }
        Some(video)
    };
    Ok(videos.into_iter().filter_map(known).collect())
}

/// `PT1H2M3S`, or `P1DT2H` for the very long.
fn seconds(duration: &str) -> Option<u64> {
    let (mut total, mut number) = (0u64, String::new());
    for letter in duration.strip_prefix('P')?.chars() {
        let unit = match letter {
            '0'..='9' => {
                number.push(letter);
                continue;
            }
            'T' => continue,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total = total.checked_add(number.parse::<u64>().ok()?.checked_mul(unit)?)?;
        number.clear();
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::HttpStatus;
    use serde_json::{json, Value};

    /// Answers by what the address contains; anything else is a 404.
    struct YouTube(Vec<(&'static str, u16, Value)>);

    impl Transport for YouTube {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            let found = self.0.iter().find(|(part, ..)| url.as_str().contains(part));
            found.and_then(|(.., body)| body.as_str()).map(|body| body.as_bytes().to_vec()).ok_or_else(|| HttpStatus::new(url, 404).into())
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            bail!("nothing is written")
        }
        fn get_bearer_answer(&self, url: &Url, token: &str) -> Result<(u16, Vec<u8>)> {
            assert_eq!(token, "token");
            let found = self.0.iter().find(|(part, ..)| url.as_str().contains(part));
            Ok(found.map_or((404, b"{}".to_vec()), |(_, status, body)| (*status, body.to_string().into_bytes())))
        }
    }

    fn channel() -> Channel {
        Channel { id: "UCexample".into(), name: "Example Channel".into(), picture: String::new() }
    }

    fn feed(ids: &[&str]) -> Value {
        let entry = |id: &&str| {
            format!(
                r#"<entry><id>yt:video:{id}</id><yt:videoId>{id}</yt:videoId><title>{id} &amp; more</title>
                <author><name>Someone</name></author><published>2026-12-20T10:00:00+00:00</published>
                <media:group><media:title>{id}</media:title><media:thumbnail url="https://img.invalid/{id}.jpg" width="480"/></media:group></entry>"#
            )
        };
        let entries: String = ids.iter().map(entry).collect();
        let spaces = r#"xmlns:yt="http://www.youtube.com/xml/schemas/2015" xmlns:media="http://search.yahoo.com/mrss/" xmlns="http://www.w3.org/2005/Atom""#;
        format!(r#"<?xml version="1.0" encoding="UTF-8"?><feed {spaces}><title>Videos</title>{entries}</feed>"#).into()
    }

    fn uploads(ids: &[&str]) -> Vec<Video> {
        newest(&YouTube(vec![("playlist_id=UULFexample", 200, feed(ids))]), &channel()).unwrap()
    }

    #[test]
    fn every_page_of_the_subscriptions_is_read() {
        let one = |id: &str| json!({"snippet": {"title": id, "resourceId": {"channelId": id}}});
        let youtube = YouTube(vec![
            ("pageToken=more", 200, json!({"items": [one("UCb")]})),
            ("subscriptions", 200, json!({"items": [one("UCa")], "nextPageToken": "more"})),
        ]);
        let ids: Vec<String> = subscriptions(&youtube, "token").unwrap().into_iter().map(|channel| channel.id).collect();
        assert_eq!(ids, ["UCa", "UCb"]);
    }

    #[test]
    fn the_uploads_stand_in_for_a_missing_list() {
        let videos = newest(&YouTube(vec![("playlist_id=UUexample", 200, feed(&["a"]))]), &channel()).unwrap();
        assert_eq!(videos.len(), 1);
        let video = &videos[0];
        assert_eq!((&*video.id, &*video.title, &*video.by), ("a", "a & more", "Example Channel"));
        assert_eq!((&*video.picture, video.published.timestamp()), ("https://img.invalid/a.jpg", 1_797_760_800));
        assert_eq!(video.page(), "https://www.youtube.com/watch?v=a");
        assert!(newest(&YouTube(vec![]), &channel()).unwrap().is_empty(), "a channel with no videos");
        assert!(newest(&YouTube(vec![("UULF", 200, "<html>".into())]), &channel()).is_err(), "no feed is no empty channel");
    }

    #[test]
    fn a_length_brings_the_wide_picture() {
        let pictures = json!({"default": {"url": "https://img.invalid/small.jpg", "width": 120}, "maxres": {"url": "https://img.invalid/big.jpg", "width": 1280}});
        let answer = json!({"items": [{"id": "a", "snippet": {"thumbnails": pictures}, "contentDetails": {"duration": "PT10M"}}]});
        let videos = with_lengths(&YouTube(vec![("videos?", 200, answer)]), "token", uploads(&["a"])).unwrap();
        assert_eq!((videos[0].seconds, &*videos[0].picture), (Some(600), "https://img.invalid/big.jpg"));
    }

    #[test]
    fn shorts_and_streams_to_come_are_left_out_and_a_live_one_is_kept() {
        let about = |id: &str, duration: &str, live: &str| json!({"id": id, "snippet": {"liveBroadcastContent": live}, "contentDetails": {"duration": duration}});
        let answer = json!({"items": [
            about("film", "PT1H2M3S", "none"), about("short", "PT58S", "none"),
            about("later", "P0D", "upcoming"), about("now", "P0D", "live")]});
        let videos = with_lengths(&YouTube(vec![("videos?", 200, answer)]), "token", uploads(&["film", "short", "later", "now", "gone"]));
        let kept: Vec<_> = videos.unwrap().into_iter().map(|video| (video.id, video.seconds, video.live)).collect();
        assert_eq!(kept, [("film".to_owned(), Some(3723), false), ("now".to_owned(), None, true)]);
    }

    #[test]
    fn a_length_already_known_is_not_asked_again() {
        let mut videos = uploads(&["a"]);
        videos[0].seconds = Some(600);
        assert_eq!(with_lengths(&YouTube(vec![("videos?", 500, json!({}))]), "token", videos.clone()).unwrap(), videos);
    }

    #[test]
    fn a_used_up_day_is_said_in_words() {
        let refused = json!({"error": {"errors": [{"reason": "quotaExceeded"}]}});
        let error = subscriptions(&YouTube(vec![("subscriptions", 403, refused)]), "token").unwrap_err();
        assert!(error.to_string().contains("no requests left"), "{error:#}");
    }

    #[test]
    fn durations() {
        assert_eq!(seconds("PT4M"), Some(240));
        assert_eq!(seconds("P1DT1S"), Some(86_401));
        assert_eq!(seconds("P0D"), Some(0));
        assert_eq!(seconds("4:00"), None);
    }
}
