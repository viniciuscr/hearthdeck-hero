//! What the person took off Continue watching, and when: `<config>/watch-continue.json`.
//!
//! User data, like the lists. A title stays off until it is watched again, so the
//! time is what is kept; the title's record is not touched. The trackers hear of it
//! through their outbox, the account it is played from through `owed` here.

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
    /// Title id → the provider whose account still lists it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    owed: BTreeMap<String, String>,
    /// Fields a newer build wrote; kept so a downgrade cannot drop them.
    #[serde(flatten)]
    extra: Map<String, Value>,
}

fn path(app: &AppPaths) -> PathBuf {
    app.config.join(FILE)
}

/// Every title taken off, with when.
pub fn read(app: &AppPaths) -> BTreeMap<String, DateTime<Utc>> {
    file(app).removed
}

/// The titles whose account was not told yet: id, provider, and when each was
/// taken off.
pub fn owed(app: &AppPaths) -> Vec<(String, String, DateTime<Utc>)> {
    let SetAsideFile { removed, owed, .. } = file(app);
    owed.into_iter().filter_map(|(id, provider)| removed.get(&id).map(|at| (id, provider, *at))).collect()
}

fn file(app: &AppPaths) -> SetAsideFile {
    json_store::read(&path(app)).unwrap_or_else(|error| {
        log::warn!("watch: {FILE} could not be read: {error:#}");
        SetAsideFile::default()
    })
}

/// Takes `id` off, as of `at`; `provider`'s account is to be told.
pub fn remove(app: &AppPaths, id: &str, provider: Option<&str>, at: DateTime<Utc>) -> Result<()> {
    json_store::update::<SetAsideFile, _>(&path(app), |file| {
        file.removed.insert(id.to_owned(), at);
        if let Some(provider) = provider {
            file.owed.insert(id.to_owned(), provider.to_owned());
        }
        Ok(())
    })
}

/// The account was told, or no longer needs to be.
pub fn settled(app: &AppPaths, id: &str) -> Result<()> {
    json_store::update::<SetAsideFile, _>(&path(app), |file| {
        file.owed.remove(id);
        Ok(())
    })
}
