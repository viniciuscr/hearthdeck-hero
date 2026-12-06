//! One anime's ids across the databases that describe it.
//!
//! An anime is known by an AniList, a MyAnimeList, a Kitsu and an AniDB id at
//! once, and sometimes by an IMDb or TMDB one. A tracker matches by the id it
//! knows, so a title played from the Anime tab (`kitsu:12`) needs the rest
//! looked up: that is what [`arm`] does, through the ARM mapping API
//! (`arm.haglund.dev`, refreshed daily). Matching is always a lookup, never a
//! guess by name.

pub mod arm;
pub mod list;

pub use arm::{resolve, Mapping};
