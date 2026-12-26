//! What the person took off Continue watching, and when: `<config>/watch-continue.json`.
//!
//! User data, like the lists. A title stays off until it is watched again, so the
//! time is what is kept; the title's record and the trackers are not touched.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use chrono::{DateTime, Utc};
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const FILE: &str = "watch-continue.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SetAsideFile {
    /// Title id → when it was taken off.
    #[serde(default)]
    removed: BTreeMap<String, DateTime<Utc>>,
    /// Fields a newer build wrote; kept so a downgrade cannot drop them.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn path(app: &AppPaths) -> PathBuf {
    app.config.join(FILE)
}

/// Every title taken off, with when.
pub fn read(app: &AppPaths) -> BTreeMap<String, DateTime<Utc>> {
    match json_store::read::<SetAsideFile>(&path(app)) {
        Ok(file) => file.removed,
        Err(error) => {
            log::warn!("watch: {FILE} could not be read: {error:#}");
            BTreeMap::new()
        }
    }
}

/// Takes `id` off, as of `at`.
pub fn remove(app: &AppPaths, id: &str, at: DateTime<Utc>) -> Result<()> {
    json_store::update::<SetAsideFile, _>(&path(app), |file| {
        file.removed.insert(id.to_owned(), at);
        Ok(())
    })
}
