//! What the person chose for Home, in `home.json`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use anyhow::Result;
use heronite_data::json_store;
use heronite_data::paths::AppPaths;
use serde::{Deserialize, Serialize};

use crate::weather::Place;

/// A part of Home that can be turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Continue,
    NewEpisodes,
    Videos,
    /// The time played this week.
    Week,
    /// The time watched this week.
    Watched,
    Weather,
    Soon,
    Pick,
}

impl Part {
    pub const ALL: [Part; 8] =
        [Part::Continue, Part::NewEpisodes, Part::Videos, Part::Pick, Part::Week, Part::Watched, Part::Soon, Part::Weather];

    pub fn id(self) -> &'static str {
        match self {
            Part::Continue => "continue",
            Part::NewEpisodes => "new-episodes",
            Part::Videos => "videos",
            Part::Week => "week",
            Part::Watched => "week-watched",
            Part::Weather => "weather",
            Part::Soon => "coming-up",
            Part::Pick => "watchlist-pick",
        }
    }

    pub fn by_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|part| part.id() == id)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// The app starts on Home.
    pub start: bool,
    /// The parts turned off, by id: a part added later is on.
    off: BTreeSet<String>,
    /// Where the weather is asked for; none until the person names a place.
    pub place: Option<Place>,
    pub fahrenheit: bool,
    /// What a later version wrote.
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self { start: true, off: BTreeSet::new(), place: None, fahrenheit: false, extra: Default::default() }
    }
}

impl Settings {
    pub fn on(&self, part: Part) -> bool {
        !self.off.contains(part.id())
    }

    pub fn turn(&mut self, part: Part, on: bool) {
        if on {
            self.off.remove(part.id());
        } else {
            self.off.insert(part.id().to_owned());
        }
    }
}

fn path(app: &AppPaths) -> PathBuf {
    app.config.join("home.json")
}

/// The choices, or the first ones when there is no file or it cannot be read.
pub fn read(app: &AppPaths) -> Settings {
    json_store::read(&path(app)).unwrap_or_default()
}

pub fn write(app: &AppPaths, settings: &Settings) -> Result<()> {
    json_store::write(&path(app), settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_on_until_turned_off_and_what_is_unknown_stays() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().into(), cache: dir.path().into() };
        let mut settings = read(&app);
        assert!(settings.start && Part::ALL.into_iter().all(|part| settings.on(part)));

        std::fs::write(path(&app), r#"{"off":["week","later"],"videos":3}"#).unwrap();
        settings = read(&app);
        assert!(settings.start, "a file without the switch starts on Home");
        assert!(!settings.on(Part::Week) && settings.on(Part::Weather));
        settings.turn(Part::Week, true);
        write(&app, &settings).unwrap();
        let kept: serde_json::Value = serde_json::from_slice(&std::fs::read(path(&app)).unwrap()).unwrap();
        assert_eq!(kept["off"], serde_json::json!(["later"]));
        assert_eq!(kept["videos"], 3);
    }

    #[test]
    fn every_part_is_found_by_its_id() {
        assert!(Part::ALL.into_iter().all(|part| Part::by_id(part.id()) == Some(part)));
    }
}
