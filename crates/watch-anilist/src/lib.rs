//! AniList for Watch: a catalogue, a metadata source and a tracker, kept apart.
//!
//! AniList is **not a media provider**: it plays nothing. Like Simkl it fills
//! three roles, one module each, and a person may turn any of them off without
//! the others noticing:
//!
//! - a **catalogue** ([`catalog`]) — trending, popular, top rated and this
//!   season's anime, paged and searchable, as titles Stremio can play (the Kitsu
//!   metadata addon resolves `anilist:N` ids to episodes);
//! - a **metadata** source ([`meta`]) — what an `anilist:N` title is: synopsis,
//!   studio, score, runtime, trailer, the next airing episode, and the page's two
//!   rails (its community `recommendations` and its related anime `relations`).
//!   It lists no episodes, the Kitsu source does;
//! - a **tracker** ([`tracker`]) — the person's progress, written to their AniList
//!   list with the `SaveMediaListEntry` mutation.
//!
//! The **import** ([`pull`]) reads the person's whole list back in one request.
//!
//! The sign-in ([`auth`]) is AniList's implicit grant: the person opens the
//! authorize page, approves, and pastes back the token (or the address it landed
//! on). No client secret exists and the token is never logged.
//!
//! ## The budget
//!
//! AniList allows 90 requests a minute and currently **30** ("degraded").
//! [`client::graphql`] therefore spaces every request at least two seconds apart
//! for the whole process, and a 429 becomes [`Refused::RateLimited`] carrying
//! `Retry-After`, which the tracker hands to the outbox. The terms of use forbid
//! hoarding the database: this crate fetches one page, one title or one write at
//! a time, on demand, and never walks the catalogue in bulk.

pub mod auth;
pub mod catalog;
pub mod client;
pub(crate) mod media;
pub mod meta;
pub mod pull;
pub mod tracker;

pub use auth::{authorize_url, token_from, viewer, Viewer};
pub use catalog::AnilistCatalog;
pub use client::{graphql, Refused};
pub use meta::AnilistMeta;
pub use pull::AnilistPull;
pub use tracker::AnilistTracker;

/// The name the credentials of this provider are kept under.
pub const PROVIDER: &str = "anilist";
