//! What a title is: the metadata sources' answer, with their cache.
//!
//! A media provider (Stremio, YouTube) owns titles and plays them; a metadata
//! source describes them. This facade is the app's only door to that layer:
//! it asks the sources in order, keeps their answer for a week in the app
//! cache, and serves the stale answer when none can be reached. It is
//! blocking: the app calls it from a background task.

use anyhow::Result;
use chrono::Utc;
use heronite_data::paths::AppPaths;

use heronite_watch_core::http::{Transport, UreqTransport};
use heronite_watch_core::metadata::MetaCtx;
use heronite_watch_state::details as cache;

pub use heronite_watch_core::metadata::{
    Episode, Fact, MetaDescriptor, Rail, Related, SeasonEntry, TitleDetails, TitleRef, Trailer, WatchMetadataSource,
};

/// The library title a rail's card is, ready to be kept and opened.
///
/// The card already names the id Watch keys the title by — an IMDb id for a
/// film or series, an anime id (`anilist:21`) for anime — the kind, the year and
/// the art, which is everything a title needs; the provider that plays it is the
/// one a catalogue stamps on its titles (Stremio), because a rail is a list of
/// things to open here and nothing else here can play them.
pub fn related_title(related: &Related) -> heronite_watch_core::title::Title {
    use heronite_watch_core::title::{Art, ProviderId, Title, TitleKey};

    let provider = ProviderId::declared("stremio");
    // The key the projection reads back (`TitleKey::of_item` → `of_parts`): an
    // IMDb id stays an IMDb id, and anything else is that provider's own id — an
    // `imdb` key built from a non-IMDb id could never be merged or adopted.
    let mut title = Title::new(TitleKey::of_source(&related.kind, &related.id, &provider), &related.name).plays(provider);
    title.release = related.year.clone();
    title.art = Art { poster: related.poster.clone(), background: related.background.clone(), logo: None };
    title
}

/// The metadata sources Watch ships with, in registry order.
pub fn sources() -> &'static [&'static dyn WatchMetadataSource] {
    heronite_watch_metadata::sources()
}

/// The sources the settings turn on, in their priority order: the first to fill
/// a field keeps it, the next fills what is still empty.
pub fn enabled(ids: &[String]) -> Vec<&'static dyn WatchMetadataSource> {
    heronite_watch_metadata::enabled(ids)
}

/// The sources asked for `title`: the ones the settings turn on, in their order.
///
/// An anime (`anilist:`, `kitsu:`, `mal:`, `anidb:`) is described by the anime
/// databases first, whatever else is on: AniList says what it is (its synopsis,
/// voices, staff, score and the Similar / Community rails) and Kitsu lists its
/// episodes, with the `kitsu:ID:EP` ids the stream addons are asked for. Both
/// are always asked, on or not: a person who turned on an anime catalogue must
/// not land on a page that cannot play what it listed. The person's order holds
/// among them, and the other sources fill what they leave empty. The cache key
/// stays the configured set ([`sources_key`]), which the library's art fold asks
/// with too.
fn sources_for(ids: &[String], title: &TitleRef) -> Vec<&'static dyn WatchMetadataSource> {
    let enabled = enabled(ids);
    if !is_anime(title) {
        return enabled;
    }
    let (mut sources, others): (Vec<_>, Vec<_>) = enabled.into_iter().partition(|source| ANIME_SOURCES.contains(&source.descriptor().id));
    for wanted in ANIME_SOURCES {
        if !sources.iter().any(|source| source.descriptor().id == wanted) {
            sources.extend(heronite_watch_metadata::sources().iter().copied().find(|source| source.descriptor().id == wanted));
        }
    }
    sources.extend(others);
    sources
}

/// The metadata sources that lead an anime page, in order when the person's list
/// leaves them out.
const ANIME_SOURCES: [&str; 2] = ["anilist", "kitsu"];

/// Whether the title is keyed by an anime database's id.
fn is_anime(title: &TitleRef) -> bool {
    heronite_watch_core::tracker::AnimeIds::of_id(&title.id).is_some()
}

/// The pictures of an anime no anime database has a gallery for: TMDB's, when
/// the person turned TMDB on and the anime maps to a title it knows. It adds
/// nothing else, and the page is whole without it, so a failure is only logged.
fn anime_stills(ctx: &MetaCtx<'_>, title: &TitleRef) -> Vec<String> {
    let asked = || -> Result<Vec<String>> {
        let Some(ids) = heronite_watch_core::tracker::AnimeIds::of_id(&title.id) else { return Ok(Vec::new()) };
        let Some(imdb) = heronite_watch_animeids::arm::resolve(ctx.http, &ids)?.and_then(|mapping| mapping.imdb) else {
            return Ok(Vec::new());
        };
        heronite_watch_tmdb::meta::stills(ctx, &imdb)
    };
    asked().unwrap_or_else(|error| {
        log::debug!("watch details: no stills for {}: {error:#}", title.id);
        Vec::new()
    })
}

/// Settles the page's season switch: without this title and another there is
/// nothing to switch between, and with them the rails need not repeat a season
/// the switch already reaches.
fn keep_the_show_apart(details: &mut TitleDetails, own: Option<u64>, id: &str) {
    // The switch knows the season on screen by the page's own id, which may be
    // another database's than the cards'.
    let card = own.map(|own| format!("anilist:{own}"));
    if let Some(entry) = details.entries.iter_mut().find(|entry| Some(&entry.card.id) == card.as_ref()) {
        entry.card.id = id.to_owned();
    }
    if details.entries.len() < 2 || !details.entries.iter().any(|entry| entry.card.id == id) {
        details.entries.clear();
    }
    let listed: Vec<&str> = details.entries.iter().map(|entry| entry.card.id.as_str()).collect();
    details.similar.retain(|card| !listed.contains(&card.id.as_str()));
    details.recommended.retain(|card| !listed.contains(&card.id.as_str()));
}

/// What this machine already knows about `title`, however old, and whether that is
/// still fresh. No network: a page draws this at once and asks behind it.
pub fn kept(app: &AppPaths, title: &TitleRef) -> Option<(TitleDetails, bool)> {
    let cached = cache::read(&app.cache.join(cache::ROOT), title, &sources_key(app))?;
    let fresh = cached.is_fresh(Utc::now()) && cached.is_current();
    Some((cached.details, fresh))
}

/// The details of `title`, from the cache or the sources.
pub fn details(app: &AppPaths, title: &TitleRef) -> Result<Option<TitleDetails>> {
    let http = UreqTransport::new();
    details_with(&http, app, title)
}

/// The id list the details cache is keyed by: the metadata sources the settings
/// turn on, in their priority order, joined with `+` (`simkl+tmdb+cinemeta`).
///
/// Turning one on or off is a different key, so an answer merged from another
/// set is never served as this one's — and the library's art fold
/// ([`crate::library::Titles::fold_cached_art`]) asks with the same key a page
/// wrote under.
pub fn sources_key(app: &AppPaths) -> String {
    heronite_watch_metadata::enabled(&heronite_watch_state::settings::read(app).metadata_sources)
        .iter()
        .map(|source| source.descriptor().id)
        .collect::<Vec<_>>()
        .join("+")
}

/// [`details`] with an injected transport, for tests.
pub fn details_with(http: &dyn Transport, app: &AppPaths, title: &TitleRef) -> Result<Option<TitleDetails>> {
    // The sources the person turned on, in their order: TMDB first by default,
    // Cinemeta as the fallback. The cache remembers which set answered.
    let sources = sources_key(app);
    let root = app.cache.join(cache::ROOT);
    let cached = cache::read(&root, title, &sources);
    // Fresh **and** of the shape this build draws: an answer from before a
    // screen gained a field (the trailers) must not hide it for a week.
    if cached.as_ref().is_some_and(|cached| cached.is_fresh(Utc::now()) && cached.is_current()) {
        log::debug!("watch details cache: {}:{} answered ({sources})", title.provider, title.id);
        return Ok(cached.map(|cached| cached.details));
    }
    log::debug!("watch details cache: {}:{} asked ({sources})", title.provider, title.id);
    // The machine's own credentials are adopted here too, not only when Settings
    // opens: a page must not go without a source because nobody visited it — the
    // bootstrap's key and client id are files waiting for a reader.
    // Both, always: `||` would skip Simkl's file whenever TMDB's was taken.
    let tmdb_adopted = crate::tmdb_sign_in::adopt_key_file(app);
    let simkl_adopted = crate::simkl_sign_in::adopt_client_id_file(app);
    if tmdb_adopted || simkl_adopted {
        log::debug!("watch details: adopted the machine's own credentials");
    }
    // A source that needs a key (TMDB) reads its own entry; Cinemeta ignores it.
    let credentials = heronite_watch_state::store::StoreCredentials::new(app);
    let ids = heronite_watch_state::settings::read(app).metadata_sources;
    let enabled = sources_for(&ids, title);
    // An anime's other seasons are titles of their own; the list that says so is
    // the catalogue's. One kept by an older build does not know: ask again soon.
    let anime = is_anime(title);
    let show = if anime { crate::catalog::show_of(app, &title.id) } else { Some(Default::default()) };
    let show_unknown = show.is_none();
    let (own, show) = show.unwrap_or_default();
    let ctx = MetaCtx { show: &show, ..MetaCtx::with(http, &credentials) };
    match heronite_watch_metadata::answer(&enabled, &ctx, title) {
        Ok(Some(heronite_watch_metadata::Answer { details: mut answer, partial })) => {
            // What the missing source said last time still stands.
            if let Some(known) = cached.filter(|_| partial) {
                answer.merge(known.details);
            }
            let partial = partial || show_unknown;
            keep_the_show_apart(&mut answer, own, &title.id);
            if answer.images.is_empty() && anime && ids.iter().any(|id| id == "tmdb") {
                answer.images = anime_stills(&ctx, title);
            }
            let kept = cache::CachedDetails { schema: cache::SCHEMA, fetched_at: Utc::now(), partial, details: answer.clone() };
            if let Err(error) = cache::keep(&root, title, &sources, kept) {
                log::warn!("watch details: {error:#}");
            }
            Ok(Some(answer))
        }
        // A title no source knows is not a fault, and not something to cache.
        Ok(None) => Ok(None),
        Err(error) => match cached {
            Some(cached) => {
                log::warn!("watch details: {error:#}; keeping the cached answer");
                Ok(Some(cached.details))
            }
            None => Err(error),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::metadata::Related;
    use heronite_watch_core::title::{ProviderId, TitleKey};

    #[test]
    fn an_anime_is_always_described_by_the_sources_that_list_its_episodes_and_rails() {
        let ids = |sources: Vec<&'static dyn WatchMetadataSource>| sources.iter().map(|source| source.descriptor().id).collect::<Vec<_>>();
        let anime = TitleRef::new("stremio", "anilist:21", "series");
        let film = TitleRef::new("stremio", "tt0133093", "movie");
        assert_eq!(ids(sources_for(&[], &anime)), ["anilist", "kitsu"], "nothing on, still what it is and its episodes");
        assert_eq!(ids(sources_for(&["simkl".into(), "tmdb".into()], &anime)), ["anilist", "kitsu", "simkl", "tmdb"], "they lead");
        assert_eq!(ids(sources_for(&["tmdb".into(), "anilist".into()], &anime)), ["anilist", "kitsu", "tmdb"], "whatever is above them");
        assert_eq!(ids(sources_for(&["kitsu".into(), "anilist".into()], &anime)), ["kitsu", "anilist"], "the person orders the two");
        assert_eq!(ids(sources_for(&["tmdb".into()], &film)), ["tmdb"], "a film is the settings' alone");
    }

    /// The key a rail's card is built with must be the key the projection reads
    /// back, or the title it keeps can never be found, merged or adopted.
    #[test]
    fn a_related_title_is_keyed_the_way_the_projection_reads_it_back() {
        let related = |id: &str| Related { id: id.into(), kind: "series".into(), name: id.into(), ..Related::default() };
        let stremio = ProviderId::declared("stremio");

        assert_eq!(related_title(&related("tt1234567")).key, TitleKey::of_source("series", "tt1234567", &stremio));
        let other = related_title(&related("kitsu:42"));
        assert_eq!(other.key, TitleKey::of_source("series", "kitsu:42", &stremio));
        assert_ne!(
            other.key.id,
            heronite_watch_core::title::TitleId::imdb("kitsu:42"),
            "a non-IMDb id stays in its provider's space, which is the shape the projection reads back"
        );
    }

    #[test]
    fn a_page_has_what_is_kept_however_old_and_knows_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppPaths { config: dir.path().join("config"), cache: dir.path().join("cache") };
        let title = TitleRef::new("stremio", "tt1", "movie");
        assert!(kept(&app, &title).is_none());
        let root = app.cache.join(cache::ROOT);
        let details = TitleDetails { name: "A Film".into(), ..TitleDetails::default() };
        let keep = |partial: bool, age: chrono::Duration| {
            let answer = cache::CachedDetails { schema: cache::SCHEMA, fetched_at: Utc::now() - age, partial, details: details.clone() };
            cache::keep(&root, &title, &sources_key(&app), answer).unwrap();
            kept(&app, &title).expect("kept").1
        };
        assert!(keep(false, chrono::Duration::days(1)));
        assert!(!keep(false, chrono::Duration::days(30)), "drawn, and asked again behind it");
        assert!(keep(true, chrono::Duration::minutes(5)));
        assert!(!keep(true, chrono::Duration::days(1)), "an answer with a source missing is not kept for a week");
    }

    #[test]
    fn the_season_switch_holds_the_page_itself_and_leaves_the_rails() {
        let card = |id: &str| Related { id: id.into(), name: id.into(), ..Related::default() };
        let entry = |season, id: &str| SeasonEntry { season, part: None, card: card(id) };
        let answer = |entries| TitleDetails {
            entries,
            similar: vec![card("anilist:2"), card("anilist:5")],
            recommended: vec![card("anilist:1"), card("anilist:6")],
            ..TitleDetails::default()
        };
        let ids = |cards: &[Related]| cards.iter().map(|card| card.id.clone()).collect::<Vec<_>>();

        let mut details = answer(vec![entry(1, "anilist:1"), entry(2, "anilist:2")]);
        keep_the_show_apart(&mut details, Some(1), "kitsu:9");
        assert_eq!(details.entries[0].card.id, "kitsu:9", "the page is known by its own id");
        assert_eq!(ids(&details.similar), ["anilist:5"], "a season is not a similar title");

        let mut alone = answer(vec![entry(2, "anilist:2")]);
        keep_the_show_apart(&mut alone, Some(1), "anilist:1");
        assert!(alone.entries.is_empty(), "nothing to switch from");
        assert_eq!(ids(&alone.similar), ["anilist:2", "anilist:5"]);
    }
}
