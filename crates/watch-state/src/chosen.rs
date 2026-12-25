//! The kind of source that last showed a picture for each title, so the next
//! play of it (the next episode, or the rest of a film) starts on the same one.
//!
//! A cache like the probes beside it: without the file, Play goes by the
//! person's settings alone.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use heronite_watch_core::rank::Trait;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::collection::ROOT;
use crate::streams::key;

pub const FILE: &str = "chosen-sources.json";

/// How many titles are remembered; the one played longest ago goes first.
const KEPT: usize = 500;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Chosen {
    #[serde(flatten)]
    source: Trait,
    at: DateTime<Utc>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ChosenFile {
    #[serde(default)]
    titles: HashMap<String, Chosen>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn path(app: &AppPaths) -> PathBuf {
    app.cache.join(ROOT).join(FILE)
}

/// What last played the title.
pub fn last(app: &AppPaths, provider: &str, kind: &str, id: &str) -> Option<Trait> {
    match json_store::read::<ChosenFile>(&path(app)) {
        Ok(mut file) => file.titles.remove(&key(provider, kind, id)).map(|chosen| chosen.source),
        Err(error) => {
            log::warn!("watch: {FILE} could not be read: {error:#}");
            None
        }
    }
}

/// Records what is playing the title now.
pub fn note(app: &AppPaths, provider: &str, kind: &str, id: &str, source: Trait) -> Result<()> {
    json_store::update::<ChosenFile, _>(&path(app), |file| {
        file.titles.insert(key(provider, kind, id), Chosen { source, at: Utc::now() });
        while file.titles.len() > KEPT {
            let Some(oldest) = file.titles.iter().min_by_key(|(_, chosen)| chosen.at).map(|(key, _)| key.clone()) else { break };
            file.titles.remove(&oldest);
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_remembers_the_source_that_played_it_last() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        assert_eq!(last(&app, "stremio", "series", "tt1"), None);

        let source = |lines| Trait { addon: "Example Streams".into(), lines: Some(lines), direct: true };
        note(&app, "stremio", "series", "tt1", source(1080)).unwrap();
        note(&app, "stremio", "series", "tt1", source(720)).unwrap();
        assert_eq!(last(&app, "stremio", "series", "tt1"), Some(source(720)));
        assert_eq!(last(&app, "stremio", "movie", "tt1"), None, "a film sharing the id is another title");
    }
}
