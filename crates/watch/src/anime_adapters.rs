//! AniList and MyAnimeList as tracker adapters: what the facade needs to know
//! about them, and nothing more (see `simkl_adapter`). Their sign-ins live in
//! `anilist_sign_in` and `mal_sign_in`; the deliverers in their own crates.
//!
//! Both match anime by their own databases' ids, which the played title carries
//! (`TrackedTitle.anime`, from its `kitsu:`/`anilist:` id) or ARM finds; a film
//! or series with only an IMDb id is unmatched there, which is the truth, not a
//! fault.

use anyhow::{anyhow, Result};
use heronite_data::paths::AppPaths;
use heronite_watch_core::http::UreqTransport;
use heronite_watch_core::tracker::WatchTracker;

use crate::trackers::TrackerAdapter;
use crate::{anilist_sign_in, mal_sign_in};

pub(crate) struct Anilist;

impl TrackerAdapter for Anilist {
    fn id(&self) -> &'static str {
        heronite_watch_anilist::PROVIDER
    }

    fn name(&self) -> &'static str {
        "AniList"
    }

    fn ready(&self, app: &AppPaths) -> bool {
        anilist_sign_in::token(app).is_some()
    }

    fn build<'a>(&self, app: &AppPaths, http: &'a UreqTransport) -> Result<Box<dyn WatchTracker + 'a>> {
        let token = anilist_sign_in::token(app).ok_or_else(|| anyhow!("no AniList sign-in on this machine"))?;
        Ok(Box::new(heronite_watch_anilist::tracker::AnilistTracker::new(http, &token)))
    }
}

pub(crate) struct Mal;

impl TrackerAdapter for Mal {
    fn id(&self) -> &'static str {
        heronite_watch_mal::PROVIDER
    }

    fn name(&self) -> &'static str {
        "MyAnimeList"
    }

    fn ready(&self, app: &AppPaths) -> bool {
        mal_sign_in::signed_in(app)
    }

    /// One deliverer for a drain, with the session refreshed if it is near expiry.
    fn build<'a>(&self, app: &AppPaths, http: &'a UreqTransport) -> Result<Box<dyn WatchTracker + 'a>> {
        let tokens = mal_sign_in::tokens_fresh_with(http, app)?.ok_or_else(|| anyhow!("no MyAnimeList sign-in on this machine"))?;
        Ok(Box::new(heronite_watch_mal::MalTracker::new(http, &tokens.access_token)))
    }
}

pub(crate) static ANILIST: Anilist = Anilist;
pub(crate) static MAL: Mal = Mal;
