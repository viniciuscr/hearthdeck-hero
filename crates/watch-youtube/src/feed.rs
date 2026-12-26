//! The account's subscriptions, and each channel's newest videos.
//!
//! YouTube's Data API allows a client 10,000 units a day. Fifty subscriptions, one
//! channel's newest videos and the lengths of fifty videos cost one unit each, so
//! following 200 channels costs about 205 to look at once.

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use heronite_watch_core::http::Transport;

const API: &str = "https://www.googleapis.com/youtube/v3/";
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
    content_details: Details,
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
struct Details {
    video_id: String,
    video_published_at: Option<DateTime<Utc>>,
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
    match status {
        200 => Ok(Some(serde_json::from_slice(&body).context("reading YouTube's answer")?)),
        404 => Ok(None),
        403 if String::from_utf8_lossy(&body).contains("quotaExceeded") => {
            bail!("YouTube's daily limit for this machine's Google client is used up: it starts again tomorrow")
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
pub fn newest(http: &dyn Transport, token: &str, channel: &Channel) -> Result<Vec<Video>> {
    let Some(rest) = channel.id.strip_prefix("UC") else { return Ok(Vec::new()) };
    let count = NEWEST.to_string();
    for kind in ["UULF", "UU"] {
        let list = format!("{kind}{rest}");
        let query = [("part", "snippet,contentDetails"), ("playlistId", &*list), ("maxResults", &*count)];
        if let Some(page) = ask::<Item>(http, token, "playlistItems", &query)? {
            return Ok(page.items.into_iter().filter_map(|item| video(item, channel)).collect());
        }
    }
    Ok(Vec::new())
}

/// `None` for a video that is private, deleted or not out yet.
fn video(mut item: Item, channel: &Channel) -> Option<Video> {
    let published = item.content_details.video_published_at?;
    Some(Video {
        picture: item.snippet.picture(),
        id: Some(item.content_details.video_id).filter(|id| !id.is_empty())?,
        title: item.snippet.title,
        channel: channel.id.clone(),
        by: channel.name.clone(),
        published,
        seconds: None,
    })
}

/// Fills in the lengths not known yet, and leaves out what turns out to be a Short,
/// a stream announced for later, or gone.
pub fn with_lengths(http: &dyn Transport, token: &str, videos: Vec<Video>) -> Result<Vec<Video>> {
    let unknown: Vec<&str> = videos.iter().filter(|video| video.seconds.is_none()).map(|video| video.id.as_str()).collect();
    let mut found: HashMap<String, Option<u64>> = HashMap::new();
    for ids in unknown.chunks(PAGE) {
        let ids = ids.join(",");
        let page = ask::<Item>(http, token, "videos", &[("part", "contentDetails,snippet"), ("id", &*ids)])?;
        for item in page.into_iter().flat_map(|page| page.items) {
            let Some(id) = item.id.as_str().map(str::to_owned) else { continue };
            match item.snippet.live_broadcast_content.as_str() {
                "upcoming" => {}
                "live" => {
                    found.insert(id, None);
                }
                _ => {
                    if let Some(length) = seconds(&item.content_details.duration).filter(|length| *length > SHORT) {
                        found.insert(id, Some(length));
                    }
                }
            }
        }
    }
    let known = |mut video: Video| {
        if video.seconds.is_none() {
            video.seconds = *found.get(&video.id)?;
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
    use serde_json::{json, Value};

    /// Answers by what the address contains; anything else is a 404.
    struct YouTube(Vec<(&'static str, u16, Value)>);

    impl Transport for YouTube {
        fn get(&self, _: &Url) -> Result<Vec<u8>> {
            bail!("asked without the sign-in")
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

    fn upload(id: &str) -> Value {
        json!({"id": "entry", "snippet": {"title": id, "thumbnails": {
                "default": {"url": "https://img.invalid/small.jpg", "width": 120},
                "maxres": {"url": "https://img.invalid/big.jpg", "width": 1280}}},
            "contentDetails": {"videoId": id, "videoPublishedAt": "2026-12-20T10:00:00Z"}})
    }

    fn uploads(ids: &[&str]) -> Vec<Video> {
        let page = json!({"items": ids.iter().map(|id| upload(id)).collect::<Vec<_>>()});
        newest(&YouTube(vec![("playlistId=UULFexample", 200, page)]), "token", &channel()).unwrap()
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
    fn the_uploads_stand_in_for_a_missing_list_and_private_videos_are_left_out() {
        let private = json!({"snippet": {"title": "Private video"}, "contentDetails": {"videoId": "p"}});
        let youtube = YouTube(vec![("playlistId=UUexample", 200, json!({"items": [upload("a"), private]}))]);
        let videos = newest(&youtube, "token", &channel()).unwrap();
        assert_eq!(videos.len(), 1);
        assert_eq!((videos[0].by.as_str(), videos[0].picture.as_str()), ("Example Channel", "https://img.invalid/big.jpg"));
        assert_eq!(videos[0].page(), "https://www.youtube.com/watch?v=a");
        assert!(newest(&YouTube(vec![]), "token", &channel()).unwrap().is_empty(), "a channel with no videos");
    }

    #[test]
    fn shorts_and_streams_to_come_are_left_out_and_a_live_one_is_kept() {
        let about = |id: &str, duration: &str, live: &str| json!({"id": id, "snippet": {"liveBroadcastContent": live}, "contentDetails": {"duration": duration}});
        let answer = json!({"items": [
            about("film", "PT1H2M3S", "none"), about("short", "PT58S", "none"),
            about("later", "P0D", "upcoming"), about("now", "P0D", "live")]});
        let videos = with_lengths(&YouTube(vec![("videos?", 200, answer)]), "token", uploads(&["film", "short", "later", "now", "gone"]));
        let kept: Vec<_> = videos.unwrap().into_iter().map(|video| (video.id, video.seconds)).collect();
        assert_eq!(kept, [("film".to_owned(), Some(3723)), ("now".to_owned(), None)]);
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
        assert!(error.to_string().contains("tomorrow"), "{error:#}");
    }

    #[test]
    fn durations() {
        assert_eq!(seconds("PT4M"), Some(240));
        assert_eq!(seconds("P1DT1S"), Some(86_401));
        assert_eq!(seconds("P0D"), Some(0));
        assert_eq!(seconds("4:00"), None);
    }
}
