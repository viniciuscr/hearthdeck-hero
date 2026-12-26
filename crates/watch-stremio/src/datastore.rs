//! Stremio's datastore: `libraryItem` records and watch progress.
//!
//! Reading is verified against a real account. Writing is probe-gated: the
//! document is replaced whole, so every write reads first and merges into the
//! full item (see `docs/WATCH.md`).

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use heronite_watch_addon::addon::decode_entries;
use heronite_watch_core::auth::AuthKey;
use heronite_watch_core::http::Transport;
use heronite_watch_core::types::{MovieProgress, PosterShape};

use crate::endpoints::Endpoints;

pub const COLLECTION: &str = "libraryItem";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItem {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub poster_shape: PosterShape,
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub temp: bool,
    #[serde(rename = "_ctime", default)]
    pub ctime: Option<DateTime<Utc>>,
    #[serde(rename = "_mtime", default)]
    pub mtime: Option<DateTime<Utc>>,
    #[serde(default)]
    pub state: LibraryItemState,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryItemState {
    #[serde(default)]
    pub last_watched: Option<DateTime<Utc>>,
    #[serde(default)]
    pub time_watched: u64,
    #[serde(default)]
    pub time_offset: u64,
    #[serde(default)]
    pub overall_time_watched: u64,
    #[serde(default)]
    pub times_watched: u32,
    #[serde(default)]
    pub flagged_watched: u32,
    #[serde(default)]
    pub duration: u64,
    #[serde(default, rename = "video_id")]
    pub video_id: Option<String>,
    #[serde(default)]
    pub watched: Option<String>,
    #[serde(default, rename = "last_vid_released")]
    pub last_vid_released: Option<DateTime<Utc>>,
    #[serde(default)]
    pub no_notif: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl LibraryItem {
    /// `movie` or `series`. A build before 2026-12-22 created a show it played as
    /// a movie; its position still names an episode (`tt1:1:2`), which no film has.
    pub fn title_kind(&self) -> &str {
        let episode = self.state.video_id.as_deref().and_then(|video| video.strip_prefix(self.id.as_str()));
        if self.kind == "movie" && episode.is_some_and(|rest| rest.starts_with(':')) {
            return "series";
        }
        &self.kind
    }
}

pub struct DatastoreClient<'a> {
    http: &'a dyn Transport,
    endpoints: &'a Endpoints,
    key: AuthKey,
}

impl<'a> DatastoreClient<'a> {
    pub fn new(http: &'a dyn Transport, endpoints: &'a Endpoints, key: AuthKey) -> Self {
        Self { http, endpoints, key }
    }

    /// The whole library: for the Continue watching rail. One title is read
    /// with [`get_one`](Self::get_one).
    pub fn get_all(&self) -> Result<Vec<LibraryItem>> {
        Ok(decode_entries(self.records(&[], true)?, "library"))
    }

    /// One record by id, `None` when the account has none. A record that is
    /// there but cannot be read is an error, never `None`: a write would then
    /// replace it with a new one.
    pub fn get_one(&self, id: &str) -> Result<Option<LibraryItem>> {
        let mut nameless = false;
        for record in self.records(&[id], false)? {
            match record.get("_id").and_then(Value::as_str) {
                Some(found) if found == id => return serde_json::from_value(record).context("Stremio libraryItem record").map(Some),
                Some(_) => {}
                None => nameless |= !record.is_null(),
            }
        }
        if nameless {
            bail!("Stremio datastoreGet answered a record without an id");
        }
        Ok(None)
    }

    fn records(&self, ids: &[&str], all: bool) -> Result<Vec<Value>> {
        let result = self.call("datastoreGet", json!({"authKey": &self.key, "collection": COLLECTION, "ids": ids, "all": all}))?;
        serde_json::from_value(result).context("Stremio libraryItem result")
    }

    /// `(id, epoch_ms)` pairs; cheap change detection before a full read.
    pub fn meta(&self) -> Result<Vec<(String, i64)>> {
        let result = self.call("datastoreMeta", json!({"authKey": &self.key, "collection": COLLECTION}))?;
        serde_json::from_value(result).context("Stremio libraryItem meta")
    }

    /// Replaces the given items. The caller sends full records, never a patch.
    pub fn put(&self, changes: &[LibraryItem]) -> Result<()> {
        let _ = self.call("datastorePut", json!({"authKey": &self.key, "collection": COLLECTION, "changes": changes}))?;
        Ok(())
    }

    fn call(&self, method: &str, body: Value) -> Result<Value> {
        let url = self.endpoints.api.join(method).with_context(|| format!("building {method} url"))?;
        let bytes = self.http.post_json(&url, &body)?;
        let value: Value = serde_json::from_slice(&bytes).with_context(|| format!("Stremio {method} answered non-JSON"))?;
        if let Some(error) = value.get("error") {
            bail!("Stremio {method}: {}", error_text(error));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }
}

fn error_text(error: &Value) -> String {
    error.get("message").and_then(Value::as_str).unwrap_or("request failed").to_owned()
}

/// Stremio's Continue Watching predicate and order.
pub fn continue_watching(items: &[LibraryItem]) -> Vec<&LibraryItem> {
    let mut out: Vec<&LibraryItem> =
        items.iter().filter(|item| item.kind != "other" && (!item.removed || item.temp) && item.state.time_offset > 0).collect();
    out.sort_by(|a, b| b.state.last_watched.cmp(&a.state.last_watched).then_with(|| b.mtime.cmp(&a.mtime)));
    out
}

/// Merges a local position into a full record without touching anything else.
pub fn merge_progress(item: &mut LibraryItem, progress: &MovieProgress, now: DateTime<Utc>) {
    // Stremio lists what has a position. A film played to its credits has none
    // left, and its own marks say it was watched: what its player writes too.
    let film_ended = item.title_kind() == "movie" && heronite_watch_core::progress::ended(progress.position_ms, progress.duration_ms);
    if film_ended {
        item.state.flagged_watched = 1;
        item.state.times_watched = item.state.times_watched.saturating_add(1);
    }
    item.state.time_offset = if film_ended { 0 } else { progress.position_ms };
    item.state.duration = progress.duration_ms;
    item.state.last_watched = Some(now);
    if let Some(video_id) = &progress.video_id {
        item.state.video_id = Some(video_id.clone());
    } else if item.state.video_id.is_none() {
        item.state.video_id = Some(item.id.clone());
    }
    item.mtime = Some(now);
}

/// A new `temp` record for a title played but not saved to the library.
pub fn new_progress_item(id: &str, name: &str, kind: &str, poster: Option<String>, now: DateTime<Utc>) -> LibraryItem {
    LibraryItem {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: kind.to_owned(),
        poster,
        removed: true,
        temp: true,
        ctime: Some(now),
        mtime: Some(now),
        state: LibraryItemState { last_watched: Some(now), ..Default::default() },
        ..Default::default()
    }
}

/// Reads the current record, merges progress, and returns the full item to put.
///
/// `title` names the film or show as the library knows it. Stremio's item keeps
/// a name besides the position, and a record created without one used to spell
/// the id (`stremio:tt35538033` on a card): the name is used for a new record,
/// and replaces a name that is empty or only the id.
pub fn progress_changes(client: &DatastoreClient<'_>, progress: &MovieProgress, title: &str, kind: &str) -> Result<Vec<LibraryItem>> {
    let found = client.get_one(&progress.id)?;
    let now = Utc::now();
    let title = title.trim();
    let mut item = match found {
        Some(item) => item,
        // Only the whole library proves there is none: a record created over one the
        // short read missed would replace it.
        None => match client.get_all()?.into_iter().find(|item| item.id == progress.id) {
            Some(item) => item,
            None => new_progress_item(&progress.id, title, if kind.is_empty() { "movie" } else { kind }, None, now),
        },
    };
    // A show an earlier build created as a movie is repaired; nothing else about a
    // record's kind is ours to change.
    if item.kind == "movie" && (kind == "series" || item.title_kind() == "series") {
        item.kind = "series".to_owned();
    }
    name_record(&mut item, title);
    merge_progress(&mut item, progress, now);
    Ok(vec![item])
}

/// Names a record after the title, when it has no name or only its id — what a
/// record an earlier build created carries. A real name is never replaced.
fn name_record(item: &mut LibraryItem, title: &str) {
    let title = title.trim();
    if !title.is_empty() && (item.name.trim().is_empty() || item.name.trim() == item.id) {
        item.name = title.to_owned();
    }
}

/// Takes a title off Continue watching, as Stremio's own apps do: its list is what
/// has a position ([`continue_watching`]). The rest of the record stays.
pub fn clear_position(client: &DatastoreClient<'_>, id: &str) -> Result<()> {
    let Some(mut item) = client.get_one(id)?.filter(|item| item.state.time_offset > 0) else { return Ok(()) };
    item.state.time_offset = 0;
    item.mtime = Some(Utc::now());
    client.put(&[item])
}

/// Reads, merges and writes one record. On failure the caller keeps the local
/// progress and retries later; nothing is deleted or partially updated.
pub fn write_progress(client: &DatastoreClient<'_>, progress: &MovieProgress, title: &str, kind: &str) -> Result<LibraryItem> {
    let changes = progress_changes(client, progress, title, kind)?;
    client.put(&changes)?;
    changes.into_iter().next().ok_or_else(|| anyhow!("progress produced no change"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    /// Nothing in the library; there is no record to send unchanged.
    Empty,
    /// The full record was accepted by `datastorePut` unchanged.
    Verified { items: usize },
}

/// Proves the write envelope by sending the first existing record unchanged.
/// Do this once before the first real progress write (docs/WATCH.md).
pub fn probe_put(client: &DatastoreClient<'_>) -> Result<Probe> {
    let items = client.get_all()?;
    let Some(first) = items.first() else {
        return Ok(Probe::Empty);
    };
    client.put(std::slice::from_ref(first))?;
    Ok(Probe::Verified { items: 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(json: &str) -> LibraryItem {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let original = item(
            r#"{"_id":"tt1","name":"A Film","type":"movie","poster":"p","posterShape":"poster",
                "removed":true,"temp":true,"_ctime":"2026-01-01T00:00:00Z","_mtime":"2026-01-02T00:00:00Z",
                "state":{"timeOffset":1000,"duration":2000,"video_id":"tt1","noNotif":false,"futureState":7},
                "futureTop":true}"#,
        );
        let text = serde_json::to_string(&original).unwrap();
        assert!(text.contains("\"futureTop\":true"), "{text}");
        assert!(text.contains("\"futureState\":7"), "{text}");
        assert_eq!(serde_json::from_str::<LibraryItem>(&text).unwrap(), original);
    }

    #[test]
    fn continue_watching_includes_temp_and_excludes_finished() {
        let items = vec![
            item(
                r#"{"_id":"a","name":"A","type":"movie","removed":true,"temp":true,"_mtime":"2026-01-03T00:00:00Z","state":{"timeOffset":1000}}"#,
            ),
            item(
                r#"{"_id":"b","name":"B","type":"movie","removed":true,"temp":false,"_mtime":"2026-01-02T00:00:00Z","state":{"timeOffset":1000}}"#,
            ),
            item(
                r#"{"_id":"c","name":"C","type":"movie","removed":false,"temp":false,"_mtime":"2026-01-01T00:00:00Z","state":{"timeOffset":0}}"#,
            ),
        ];
        let ids: Vec<&str> = continue_watching(&items).iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["a"]);
    }

    #[test]
    fn merge_progress_preserves_other_state() {
        let mut original = item(
            r#"{"_id":"tt1","name":"A","type":"movie","_mtime":"2026-01-01T00:00:00Z",
                "state":{"timeOffset":10,"duration":20,"timesWatched":3,"flaggedWatched":1,"futureState":7}}"#,
        );
        let progress = MovieProgress {
            provider: "stremio".into(),
            id: "tt1".into(),
            position_ms: 5000,
            duration_ms: 10_000,
            updated_at: Utc::now(),
            finished: false,
            video_id: None,
            imdb: Some("tt1".into()),
            episodes: Default::default(),
            ..Default::default()
        };
        merge_progress(&mut original, &progress, Utc::now());
        assert_eq!(original.state.time_offset, 5000);
        assert_eq!(original.state.duration, 10_000);
        assert_eq!(original.state.times_watched, 3);
        assert_eq!(original.state.flagged_watched, 1);
        assert_eq!(original.state.extra.get("futureState"), Some(&json!(7)));
        assert_eq!(original.state.video_id.as_deref(), Some("tt1"));
    }

    #[test]
    fn an_id_named_record_takes_the_title_it_is_given() {
        let mut record = item(r#"{"_id":"tt35538033","name":"tt35538033","type":"movie"}"#);
        name_record(&mut record, "Resident Evil");
        assert_eq!(record.name, "Resident Evil", "a record an earlier build named after its id is repaired");
        name_record(&mut record, "Some Other Film");
        assert_eq!(record.name, "Resident Evil", "a real name is never replaced");

        let mut unnamed = item(r#"{"_id":"tt1","name":"  ","type":"movie"}"#);
        name_record(&mut unnamed, " A Film ");
        assert_eq!(unnamed.name, "A Film", "the title arrives trimmed");
        name_record(&mut unnamed, "");
        assert_eq!(unnamed.name, "A Film", "an unknown title leaves the name alone");
    }

    #[test]
    fn a_show_an_older_build_created_as_a_movie_is_read_as_a_show() {
        let kind = |json: &str| item(json).title_kind().to_owned();
        assert_eq!(kind(r#"{"_id":"tt1","type":"movie","state":{"video_id":"tt1:1:2"}}"#), "series");
        assert_eq!(kind(r#"{"_id":"tt1","type":"movie","state":{"video_id":"tt1"}}"#), "movie");
        assert_eq!(kind(r#"{"_id":"tt1","type":"movie"}"#), "movie");
        assert_eq!(kind(r#"{"_id":"tt1","type":"movie","state":{"video_id":"tt12:1:2"}}"#), "movie");
    }

    /// Answers every `datastoreGet` with one fixed result.
    struct Answers(&'static str);

    impl Transport for Answers {
        fn get(&self, _: &url::Url) -> Result<Vec<u8>> {
            unreachable!()
        }
        fn post_json(&self, _: &url::Url, _: &Value) -> Result<Vec<u8>> {
            Ok(self.0.as_bytes().to_vec())
        }
    }

    fn with_client<T>(answer: &'static str, run: impl FnOnce(&DatastoreClient<'_>) -> T) -> T {
        let endpoints = Endpoints::default();
        run(&DatastoreClient::new(&Answers(answer), &endpoints, AuthKey::new("test-session-key")))
    }

    #[test]
    fn one_unreadable_record_does_not_cost_the_library() {
        let answer = r#"{"result":[{"_id":"tt1","state":{"timeOffset":"soon"}},3,{"_id":"tt2"}]}"#;
        let items = with_client(answer, |client| client.get_all()).unwrap();
        assert_eq!(items.iter().map(|item| item.id.as_str()).collect::<Vec<_>>(), ["tt2"]);
        assert!(with_client(r#"{"result":{"tt2":{}}}"#, |client| client.get_all()).is_err(), "not a list at all is still a fault");
    }

    #[test]
    fn a_record_that_cannot_be_read_is_never_taken_for_no_record() {
        let odd = r#"{"result":[{"_id":"tt1","state":{"timeOffset":"soon"}}]}"#;
        assert!(with_client(odd, |client| client.get_one("tt1")).is_err());
        assert!(with_client(r#"{"result":[{"name":"whose?"}]}"#, |client| client.get_one("tt1")).is_err());
        for empty in [r#"{"result":[]}"#, r#"{"result":[null]}"#, r#"{"result":[{"_id":"tt2"}]}"#] {
            assert_eq!(with_client(empty, |client| client.get_one("tt1")).unwrap(), None, "{empty}");
        }
    }

    #[test]
    fn a_failed_envelope_is_an_error() {
        let text = r#"{"error":{"code":1,"message":"Session does not exist"}}"#;
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(error_text(value.get("error").unwrap()), "Session does not exist");
        assert!(anyhow::Error::msg(error_text(value.get("error").unwrap())).to_string().contains("Session does not exist"));
    }

    #[test]
    fn a_film_played_to_its_credits_leaves_continue_watching_there_too() {
        let written = |kind: &str, position_ms: u64| {
            let mut item = item(&format!(r#"{{"_id":"tt1","name":"A Title","type":"{kind}","state":{{"timeOffset":5,"duration":100}}}}"#));
            merge_progress(&mut item, &MovieProgress { id: "tt1".into(), position_ms, duration_ms: 100, ..Default::default() }, Utc::now());
            (item.state.time_offset, item.state.flagged_watched, item.state.times_watched, continue_watching(&[item]).len())
        };
        assert_eq!(written("movie", 89), (89, 0, 0, 1));
        assert_eq!(written("movie", 90), (0, 1, 1, 0));
        assert_eq!(written("series", 95), (95, 0, 0, 1), "an episode's end is the facade's to tell");
    }
}
