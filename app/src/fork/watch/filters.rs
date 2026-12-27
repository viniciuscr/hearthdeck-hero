//! The Watch grid's filtering and ordering: type, genre, provider and sort.
//! The Collection grid supplies the candidate items; this module owns the
//! Watch rules.

use heronite_data::organize::title_order;
use heronite_data::CollectionGame;

use super::sources;

pub fn retain_and_sort(
    games: &mut Vec<&CollectionGame>,
    videos: bool,
    kind: usize,
    genre: Option<&str>,
    provider: Option<&str>,
    sort: usize,
    fixed_kind: Option<&str>,
) {
    // A video is no film or series: what there is to ask of it is whether it was seen.
    if videos {
        super::videos::retain_state(games, kind);
    } else if fixed_kind.is_none() {
        games.retain(|g| match kind {
            1 => sources::kind(g) == "movie",
            2 => sources::kind(g) == "series",
            _ => true,
        });
    }
    // The chosen genre and provider travel as **values**: a list of the library's
    // genres grows as catalog pages land, and an index into it would name
    // another genre after a page arrived — the grid would change under the
    // person for no reason they made.
    if let Some(selected) = genre {
        games.retain(|g| sources::has_genre(g, selected));
    }
    if let Some(selected) = provider {
        games.retain(|g| g.source_label == selected);
    }
    // The chip order the Watch grid draws (`WATCH_SORT`: Popular, A–Z, Newest,
    // Recently watched). "Popular" (0) keeps the order the feed sent — the library's
    // own, which a page only ever appends to — because re-sorting by title would
    // move every row whenever a page landed.
    // A catalogue's order is its source's (the panel's Sort asks for another), so the
    // one kept from another grid does not touch it.
    match if fixed_kind.is_some() { 0 } else { sort } {
        1 => games.sort_by(|a, b| title_order(a, b)),
        // They come the newest first.
        2 if videos => games.reverse(),
        2 => games.sort_by(|a, b| release_key(b).cmp(release_key(a)).then_with(|| title_order(a, b))),
        3 => games.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| title_order(a, b))),
        _ => {}
    }
}

fn release_key(game: &CollectionGame) -> &str {
    game.metadata.as_ref().and_then(|metadata| metadata.release_date.as_deref()).unwrap_or("")
}
