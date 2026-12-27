//! The videos as a library, so that the screens of Games and Watch draw them: the
//! list of the channels and what was started or watched here, one title each, whose
//! genre is its channel.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use anyhow::{Context, Result};
use chrono::Local;
use heronite_data::paths::{AppPaths, DataPaths};
use heronite_data::Library;
use heronite_watch_core::title::{Art, ProviderId, Title, TitleKey, Watched};
use heronite_watch_youtube::PROVIDER;

use super::{found, kept, picture, seen, version, Feed, Seen, Version, Video};

/// Its folder in the cache.
pub const ROOT: &str = "youtube-library";

/// Which list each folder was last written from, by this run of the app.
static WRITTEN: Mutex<BTreeMap<PathBuf, Version>> = Mutex::new(BTreeMap::new());

/// The library as it is kept here, written again when the list or what was watched
/// changed. Asks nobody.
pub fn library(app: &AppPaths, include_hidden: bool) -> Result<Library> {
    let root = app.cache.join(ROOT);
    let mut written = WRITTEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // Before the files are read: one that changes meanwhile is read the next time.
    let now = version(app);
    if written.get(&root) != Some(&now) {
        heronite_watch_state::collection::write_root(&root, &titles(&kept(app), &seen(app), &found(app).videos))
            .context("writing the videos")?;
        written.insert(root.clone(), now);
    }
    Library::load_with(&DataPaths::at(root), include_hidden)
}

/// The video `id` names: in the list, among the ones watched here, or in the last search.
pub fn video(app: &AppPaths, id: &str) -> Option<Video> {
    let named = |videos: Vec<Video>| videos.into_iter().find(|video| video.id == id);
    named(kept(app).videos).or_else(|| seen(app).remove(id).map(|seen| seen.video)).or_else(|| named(found(app).videos))
}

/// Every video known here once, the newest first.
fn titles(feed: &Feed, seen: &BTreeMap<String, Seen>, found: &[Video]) -> Vec<Title> {
    let mut videos: BTreeMap<&str, &Video> = found.iter().map(|video| (video.id.as_str(), video)).collect();
    videos.extend(seen.values().map(|seen| (seen.video.id.as_str(), &seen.video)));
    videos.extend(feed.videos.iter().map(|video| (video.id.as_str(), video)));
    let mut videos: Vec<&Video> = videos.into_values().collect();
    videos.sort_by_key(|video| std::cmp::Reverse(video.published));
    videos.into_iter().map(|video| title(video, seen.get(&video.id))).collect()
}

fn title(video: &Video, seen: Option<&Seen>) -> Title {
    let provider = ProviderId::declared(PROVIDER);
    let mut title = Title::new(TitleKey::of_source("movie", &video.id, &provider), &video.title).plays(provider);
    // The day it came out is the day here, not in Greenwich.
    let out = video.published.with_timezone(&Local);
    title.release = Some(out.format("%Y-%m-%d").to_string());
    title.released = Some(out.to_rfc3339());
    title.runtime = video.seconds.map(|seconds| format!("{} min", seconds.div_ceil(60)));
    title.genres = vec![video.by.trim().to_owned()].into_iter().filter(|by| !by.is_empty()).collect();
    title.description = Some(video.about.clone()).filter(|about| !about.is_empty());
    let picture = Some(picture(video));
    title.art = Art { poster: picture.clone(), background: picture, logo: None };
    title.watched = seen.map(|seen| Watched {
        at: Some(seen.at),
        minutes: (seen.position_ms / 60_000) as f64,
        position_ms: seen.position_ms,
        duration_ms: seen.duration_ms,
        finished: seen.finished,
        video: None,
    });
    title
}

#[cfg(test)]
mod tests {
    use super::super::mark;
    use super::*;
    use chrono::{Duration, Utc};
    use heronite_data::json_store;

    fn video(id: &str, by: &str, hours: i64) -> Video {
        Video {
            id: id.into(),
            title: format!("Video {id}"),
            channel: format!("UC{by}"),
            by: by.into(),
            published: Utc::now() - Duration::hours(hours),
            picture: String::new(),
            seconds: Some(601),
            live: false,
            about: String::new(),
        }
    }

    #[test]
    fn the_videos_are_a_library_with_their_channels_as_genres() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths::for_data(&DataPaths::at(dir.path().to_path_buf()));
        let feed = Feed { videos: vec![video("a", "One", 30), video("b", "Two", 2)], ..Feed::default() };
        json_store::write(&super::super::feed_path(&app), &feed).unwrap();
        // One the list no longer has, but that was watched here.
        mark(&app, &video("old", "One", 3000), true).unwrap();

        let library = library(&app, false).unwrap();
        let ids: Vec<_> = library.games.iter().map(|game| crate::library::title_of_game(game).key.id.as_str().to_owned()).collect();
        assert_eq!(ids, ["b", "a", "old"], "the newest first");
        let newest = &library.games[0];
        assert_eq!(newest.genres(), ["Two"]);
        assert!(newest.installed, "it can be played");
        assert!(
            newest.game.art_cover.as_deref().is_some_and(|url| url.contains("/vi/b/")),
            "a video without a picture gets its own address"
        );
        assert!(crate::library::title_of_game(&library.games[2]).watched.is_some_and(|seen| seen.finished));

        // A mark reaches the next load.
        mark(&app, &feed.videos[1], true).unwrap();
        let library = super::library(&app, false).unwrap();
        assert!(library.games[0].last_played.is_some());
        assert_eq!(super::video(&app, "old").unwrap().title, "Video old");
        assert!(super::video(&app, "gone").is_none());
    }
}
