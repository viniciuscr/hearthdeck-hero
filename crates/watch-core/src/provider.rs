//! The contract every Watch provider implements, and the ports it is given.
//!
//! A provider never opens a file or spawns a process: the transport and its own
//! credentials arrive in [`Ctx`], and the facade owns everything else.

use std::fmt;

use url::Url;

use crate::http::Transport;
use crate::title::Title;
use crate::types::{MovieProgress, StreamChoice};
use crate::Result;

/// One home rail a provider contributes, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RailDescriptor {
    /// Stable id, e.g. `continue-watching` or `top`.
    pub id: &'static str,
    /// `movie`, `series`, or empty when the rail mixes kinds.
    pub kind: &'static str,
}

/// A rail and the items it answered with.
#[derive(Clone, Debug)]
pub struct Rail {
    pub catalog: RailDescriptor,
    pub items: Vec<Title>,
}

/// What a provider is given: the transport, and its own credentials.
pub struct Ctx<'a> {
    pub http: &'a dyn Transport,
    pub credentials: &'a dyn Credentials,
}

/// Where a provider's URL points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamOrigin {
    /// The provider's own service on loopback (the Stremio Service).
    LocalService,
    /// Anywhere else: https only.
    Remote,
}

impl StreamOrigin {
    /// The scheme and host a resolved URL may use for this origin.
    pub fn allows(self, url: &Url) -> bool {
        match self {
            Self::Remote => url.scheme() == "https",
            Self::LocalService => {
                matches!(url.scheme(), "http" | "https") && matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "::1" | "[::1]"))
            }
        }
    }
}

/// A stream turned into the URL the player opens, and where that URL points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedStream {
    pub url: Url,
    pub origin: StreamOrigin,
}

/// A media source the Watch space can show.
///
/// The facade asks every provider for its rails, assembles one library, and
/// routes playback to the provider named by the game's `runner`.
pub trait WatchProvider: Send + Sync {
    /// The value `GameInfo.runner` carries, e.g. `stremio`.
    fn id(&self) -> &'static str;

    /// How the provider is named in an error or a log line.
    fn name(&self) -> &'static str;

    /// Every home rail, in display order. A provider that cannot reach its
    /// service returns an error and the facade keeps the last good library.
    fn browse(&self, ctx: &Ctx<'_>) -> Result<Vec<Rail>>;

    /// The playable streams of one title, best first.
    fn streams(&self, ctx: &Ctx<'_>, kind: &str, id: &str) -> Result<Vec<StreamChoice>> {
        self.streams_by(ctx, kind, &[id.to_owned()], &mut |_| {})
    }

    /// [`streams`](Self::streams) of one title known by several `ids`: an anime
    /// has one per database, and a source answers only for the ones it knows. A
    /// stream found under two of them is listed once.
    ///
    /// `early` hears, at most once, what is known while a slow source is still
    /// being waited for. The answer then starts with those same streams in the same
    /// order, and what came later follows them.
    fn streams_by(&self, ctx: &Ctx<'_>, kind: &str, ids: &[String], early: &mut dyn FnMut(&[StreamChoice])) -> Result<Vec<StreamChoice>>;

    /// The URL the player opens for a picked stream, and where it points.
    /// `episode` is the season and number being played, for a stream that holds
    /// several files and does not say which one it is.
    fn resolve(&self, ctx: &Ctx<'_>, stream: &StreamChoice, episode: Option<(u32, u32)>) -> Result<ResolvedStream>;

    /// The provider's own record of where the title stopped. A provider
    /// without history returns `None`.
    fn read_progress(&self, _ctx: &Ctx<'_>, _id: &str) -> Result<Option<MovieProgress>> {
        Ok(None)
    }

    /// Writes cross-device progress. A provider without history does nothing.
    /// `title` is the name the library gives the title, so a provider that keeps
    /// a record of its own names it instead of spelling its id; `kind` is `movie`
    /// or `series`, for a record it has to create.
    fn write_progress(&self, _ctx: &Ctx<'_>, _progress: &MovieProgress, _title: &str, _kind: &str) -> Result<()> {
        Ok(())
    }

    /// Takes the title off the provider's own Continue watching. A provider
    /// without one, and a title it does not hold, are both done already.
    fn leave_continue(&self, _ctx: &Ctx<'_>, _id: &str) -> Result<()> {
        Ok(())
    }
}

/// A provider's credentials, opaque to the core: each provider decodes its own
/// shape. Its `Debug` is redacted, like `AuthKey`'s.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct Secret(serde_json::Value);

impl Secret {
    pub fn new(value: serde_json::Value) -> Self {
        Self(value)
    }

    pub fn value(&self) -> &serde_json::Value {
        &self.0
    }

    pub fn decode<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        Ok(serde_json::from_value(self.0.clone())?)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Per-provider credential storage. The state crate implements it over the
/// app's files; tests implement it over a map.
pub trait Credentials: Send + Sync {
    fn get(&self, provider: &str) -> Result<Option<Secret>>;
    fn set(&self, provider: &str, secret: &Secret) -> Result<()>;
    fn clear(&self, provider: &str) -> Result<()>;
}
