//! YouTube for Watch: who the person follows, and what is new there.
//!
//! - [`auth`]: Google's sign-in for TVs. A code on screen, approved on a phone.
//! - [`feed`]: the account's subscriptions and each channel's newest videos.
//!
//! Read only: the one scope asked for cannot change anything in the account. The
//! account is used for these lists alone. A video is played from its public page
//! like a trailer is, and the player never sees the sign-in.
//!
//! The Google client belongs to whoever set the machine up, and no build carries
//! one: the bootstrap writes [`CLIENT_FILE`].

pub mod auth;
pub mod feed;

pub use auth::{Client, DeviceCode, Step, Tokens};
pub use feed::{Channel, Video};

/// The credential store's name for the sign-in.
pub const PROVIDER: &str = "youtube";

/// The file a machine keeps its Google client in, under the config folder: the
/// one Google's console downloads, or the bootstrap's shorter one.
pub const CLIENT_FILE: &str = "google-client.json";
