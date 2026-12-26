//! Home, the screen the app starts on: what the person switched on, where each tile
//! goes, and the weather. Nothing here draws; the app does
//! (`app/src/collection/console/home`). See `docs/HOME.md`.

pub mod settings;
pub mod tiles;
pub mod weather;

pub use settings::{Part, Settings};
