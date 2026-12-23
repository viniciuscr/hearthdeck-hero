//! One anime, one identity, whichever id a service or a screen knows it by.
//!
//! A tracker, the Anime tab and the media provider each name the same episode
//! differently: Death Note is `tt0877057` season 1 to one and `anilist:1535` to
//! another, and the third season of a show is an entry of its own in the anime
//! databases. The published id list says how they relate
//! ([`heronite_watch_animeids::list`]), so this is a lookup, never a guess by name.

use heronite_watch_animeids::list::AnimeSet;
use heronite_watch_core::tracker::{AnimeIds, TrackEvent, TrackedView};

/// A film, or an episode by season and number: a [`TrackedView`] that can be a key.
pub(crate) type Slot = Option<(u32, u32)>;

pub(crate) fn slot(view: &TrackedView) -> Slot {
    match view {
        TrackedView::Movie => None,
        TrackedView::Episode { season, number } => Some((*season, *number)),
    }
}

fn view(slot: Slot) -> TrackedView {
    slot.map_or(TrackedView::Movie, |(season, number)| TrackedView::Episode { season, number })
}

/// The one name of the film or episode `slot` of the title `id`: its AniList entry
/// when it is an anime the list knows, else what it was.
pub(crate) fn canon(set: Option<&AnimeSet>, id: &str, at: Slot) -> (String, Slot) {
    if let Some(set) = set {
        if let Some(anilist) = set.own_anilist(id) {
            return (format!("anilist:{anilist}"), at);
        }
        if let Some((anilist, seat)) = set.seat(id, &view(at)) {
            return (format!("anilist:{anilist}"), slot(&seat));
        }
    }
    (id.to_owned(), at)
}

/// The trackers that keep anime and nothing else.
pub(crate) fn anime_only(tracker: &str) -> bool {
    matches!(tracker, heronite_watch_anilist::PROVIDER | heronite_watch_mal::PROVIDER)
}

/// `event` as an anime tracker counts it: the entry's own ids, and the episode
/// within it. `None` when the title is no anime, so not a thing to send there.
pub(crate) fn as_anime(set: &AnimeSet, event: &TrackEvent) -> Option<TrackEvent> {
    let named = event.title.anime.as_ref().is_some_and(|ids| !ids.is_empty());
    let within = matches!(event.view, TrackedView::Movie | TrackedView::Episode { season: 1, .. });
    if named && within {
        return Some(event.clone());
    }
    let (anilist, view) = set.seat(event.title.imdb.as_deref()?, &event.view)?;
    let mut event = event.clone();
    event.title.anime = Some(AnimeIds { anilist: Some(anilist), ..AnimeIds::default() });
    event.view = view;
    Some(event)
}
