//! AniList as a **metadata** source: what an anime title is.
//!
//! It answers for the anime ids: `anilist:N` directly, `mal:N` through AniList's
//! own `idMal` (one request), and `kitsu:N` or `anidb:N` through the ARM mapping
//! API, which names the AniList id (two requests). That way a title found on the
//! Kitsu tab gets AniList's fields too, merged with Kitsu's; the facade caches the
//! merged details for days, so the ARM lookup is rare. Any other id (an IMDb one)
//! is no answer and costs nothing.
//! It lists no episodes: the Kitsu source provides them, with the ids the stream
//! addons are asked for. What this adds is what AniList knows best: the synopsis,
//! the score, the studio, the next episode, the trailer and the two rails the
//! page draws — its `recommendations` (Community, with the count of people) and
//! its `relations` (Similar: sequels, prequels, side stories and spin-offs).

use anyhow::Result;
use chrono::DateTime;
use serde_json::json;

use heronite_watch_animeids::arm;
use heronite_watch_core::metadata::{
    Fact, MetaCtx, MetaDescriptor, Related, SeasonEntry, ShowPart, TitleDetails, TitleRef, Trailer, WatchMetadataSource,
};
use heronite_watch_core::tracker::AnimeIds;

use crate::client::{graphql, refused, Refused};
use crate::media::{Media, RelatedMedia, CARD_FIELDS, FIELDS};

const DESCRIPTOR: MetaDescriptor = MetaDescriptor { id: "anilist", name: "AniList", applies_to: &[] };

/// How many cards one rail keeps: enough for a rail page, one request, never
/// the whole database (AniList's terms forbid hoarding). AniList's
/// `recommendations` takes it as `perPage`; `relations` has no paging argument,
/// so [`similar_of`] stops at it.
const RAIL_SIZE: u32 = 12;
/// How many characters name the cast, and how many staff are read for the few
/// roles the page prints (AniList sends at most 25, the most relevant first).
const CAST_SIZE: u32 = 10;
const STAFF_SIZE: u32 = 25;
/// How many themes the page prints, and how well one must fit (0 to 100).
const THEMES: usize = 6;
const THEME_FITS: u32 = 60;

/// AniList as a metadata source. Stateless: the details cache keeps its answers.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnilistMeta;

impl WatchMetadataSource for AnilistMeta {
    fn descriptor(&self) -> &MetaDescriptor {
        &DESCRIPTOR
    }

    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>> {
        let Some(wanted) = wanted(&title.id) else { return Ok(None) };
        let (query, mut variables) = match wanted {
            Wanted::AnilistId(id) => (by("id:$id"), json!({ "id": id })),
            Wanted::MalId(id) => (by("idMal:$id"), json!({ "id": id })),
            Wanted::Other(known) => {
                // ARM knows the AniList id of an anime another database numbers.
                let Some(id) = arm::resolve(ctx.http, &known)?.and_then(|mapping| mapping.anime.anilist) else { return Ok(None) };
                (by("id:$id"), json!({ "id": id }))
            }
        };
        // The show's other seasons come in the same request: AniList is asked at
        // most once every two seconds, so a second one would hold the page.
        let query = if ctx.show.is_empty() {
            query
        } else {
            variables["show"] = ctx.show.iter().map(|part| part.anilist).collect();
            with_show(&query)
        };
        let data = match graphql(ctx.http, None, &query, &variables) {
            Ok(data) => data,
            // No such media is "no answer": another source fills the card.
            Err(error) if matches!(refused(&error), Some(Refused::Query { status: 404, .. })) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(media) = data.get("Media").filter(|media| !media.is_null()) else { return Ok(None) };
        let media: Media = serde_json::from_value(media.clone())?;
        let mut details = details_of(&media, title);
        if let Some(details) = &mut details {
            details.entries = entries_of(ctx.show, data.pointer("/Page/media").cloned());
        }
        Ok(details)
    }
}

/// `query` with the cards of the show's seasons beside the title's own record.
fn with_show(query: &str) -> String {
    let inside = query.replacen("($id:Int)", "($id:Int,$show:[Int])", 1);
    let inside = inside.strip_suffix('}').unwrap_or(&inside);
    format!("{inside} Page(page:1,perPage:50){{media(id_in:$show,type:ANIME){{{CARD_FIELDS}}}}}}}")
}

/// The show's seasons as the page's switch, in the show's order; one AniList
/// does not answer for is left out.
fn entries_of(show: &[ShowPart], cards: Option<serde_json::Value>) -> Vec<SeasonEntry> {
    let cards: Vec<RelatedMedia> = cards.and_then(|cards| serde_json::from_value(cards).ok()).unwrap_or_default();
    show.iter()
        .filter_map(|part| {
            let card = related_of(cards.iter().find(|card| card.id == part.anilist)?, 0, None)?;
            Some(SeasonEntry { season: part.season, part: part.part, card })
        })
        .collect()
}

/// How an anime id is looked up.
enum Wanted {
    AnilistId(u64),
    MalId(u64),
    /// An id of a database AniList does not search by: ARM translates it.
    Other(AnimeIds),
}

/// The `Media` query looking one anime up by `argument` (`id:$id` or `idMal:$id`).
///
/// The fields are the catalogue's plus the metadata-only ones: the length, the
/// trailer, the voices and staff, the themes, the ranking, the community's recommendations and the related anime, each card
/// through [`CARD_FIELDS`] rather than the whole selection.
fn by(argument: &str) -> String {
    let per_page = RAIL_SIZE.to_string();
    let people = format!(
        "countryOfOrigin characters(sort:[ROLE,RELEVANCE,ID],perPage:{CAST_SIZE}){{edges{{node{{name{{full}}}} \
         voiceActors(language:JAPANESE,sort:[RELEVANCE,ID]){{name{{full}}}}}}}} \
         staff(sort:[RELEVANCE,ID],perPage:{STAFF_SIZE}){{edges{{role node{{name{{full}}}}}}}} "
    );
    [
        "query($id:Int){Media(",
        argument,
        ",type:ANIME){",
        FIELDS,
        " duration source season trailer{id site thumbnail} externalLinks{site type isDisabled} ",
        people.as_str(),
        "rankings{rank type allTime} tags{name rank isMediaSpoiler isGeneralSpoiler isAdult} ",
        "recommendations(page:1,perPage:",
        per_page.as_str(),
        ",sort:RATING_DESC){nodes{rating mediaRecommendation{",
        CARD_FIELDS,
        "}}} ",
        "relations{edges{relationType node{",
        CARD_FIELDS,
        "}}}}}",
    ]
    .concat()
}

/// What an `anilist:N`, `mal:N`, `kitsu:N` or `anidb:N` title id asks for, and
/// nothing else (not `anilist:N:5`, an episode id, nor an IMDb id).
fn wanted(id: &str) -> Option<Wanted> {
    let (space, number) = id.trim().split_once(':')?;
    let number: u64 = number.parse().ok().filter(|id| *id > 0)?;
    match space {
        "anilist" => Some(Wanted::AnilistId(number)),
        "mal" => Some(Wanted::MalId(number)),
        "kitsu" => Some(Wanted::Other(AnimeIds { kitsu: Some(number), ..AnimeIds::default() })),
        "anidb" => Some(Wanted::Other(AnimeIds { anidb: Some(number), ..AnimeIds::default() })),
        _ => None,
    }
}

fn details_of(media: &Media, title: &TitleRef) -> Option<TitleDetails> {
    let name = media.name()?;
    let series = media.format.as_deref() != Some("MOVIE");
    let mut details = TitleDetails {
        id: title.id.clone(),
        kind: title.kind.clone(),
        name,
        year: media.year(),
        released: media.released(),
        runtime: media.runtime(),
        rating: media.score.filter(|score| *score > 0).map(|score| format!("{:.1}", f64::from(score) / 10.0)),
        description: media.text(),
        genres: media.genre_list(),
        series_status: series.then(|| status_of(media.status.as_deref())).flatten(),
        poster: media.poster(),
        background: media.background(),
        background_is_banner: true,
        directors: staff_of(media, |role| role == "Director" || role == "Chief Director" || role.starts_with("Director (")),
        writers: staff_of(media, |role| matches!(role, "Series Composition" | "Screenplay" | "Script")),
        cast: cast_of(media),
        countries: media.country.as_deref().map(country_name).into_iter().collect(),
        trailers: trailer_of(media),
        similar: similar_of(media),
        recommended: recommended_of(media),
        ..TitleDetails::default()
    };
    let studios: Vec<&str> = media.studios.nodes.iter().map(|studio| studio.name.trim()).filter(|name| !name.is_empty()).collect();
    let next = media.next.as_ref().and_then(|next| {
        let day = DateTime::from_timestamp(next.airing_at, 0)?.format("%Y-%m-%d");
        Some(format!("Episode {} \u{b7} {day}", next.episode))
    });
    let season = media.season.as_deref().map(format_season).zip(media.season_year).map(|(season, year)| format!("{season} {year}"));
    let creators = staff_of(media, |role| matches!(role, "Original Creator" | "Original Story"));
    let music = staff_of(media, |role| role == "Music");
    let joined = |names: Vec<String>| (!names.is_empty()).then(|| names.join(", "));
    let facts = [
        ("original_title", "Original title", media.original_name()),
        ("creator", "Original creator", joined(creators)),
        ("music", "Music", joined(music)),
        ("themes", "Themes", joined(themes_of(media))),
        ("ranking", "Ranking", ranking_of(media)),
        ("studio", "Studio", (!studios.is_empty()).then(|| studios.join(", "))),
        ("format", "Format", media.format.as_deref().map(format_name)),
        ("season", "Season", season),
        ("episodes", "Episodes", media.episodes.filter(|count| *count > 0).map(|count| count.to_string())),
        ("source", "Source", media.source.as_deref().map(source_name)),
        ("next_episode", "Next episode", next),
        ("where_to_watch", "Where to watch", services_of(media)),
    ];
    details.extras = facts
        .into_iter()
        .filter_map(|(id, label, value)| Some(Fact { id: id.into(), label: label.into(), value: value?, source: DESCRIPTOR.id.into() }))
        .collect();
    Some(details)
}

/// The voice cast, each with the character: `Yuuki Kaji (Eren Yeager)`. A
/// character nobody is named for is left out.
fn cast_of(media: &Media) -> Vec<String> {
    let edges = media.characters.as_ref().map(|characters| characters.edges.as_slice()).unwrap_or_default();
    let voiced = edges.iter().filter_map(|edge| {
        let voice = edge.voices.as_ref()?.first()?.name()?;
        Some(match edge.node.as_ref().and_then(|character| character.name()) {
            Some(character) => format!("{voice} ({character})"),
            None => voice,
        })
    });
    voiced.collect()
}

/// The staff whose role `wanted` takes, each once, most relevant first.
fn staff_of(media: &Media, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let edges = media.staff.as_ref().map(|staff| staff.edges.as_slice()).unwrap_or_default();
    let mut names: Vec<String> = Vec::new();
    for edge in edges.iter().filter(|edge| edge.role.as_deref().is_some_and(|role| wanted(role.trim()))) {
        if let Some(name) = edge.node.as_ref().and_then(|person| person.name()).filter(|name| !names.contains(name)) {
            names.push(name);
        }
    }
    names
}

/// The tags that fit it best, never one that gives the story away.
fn themes_of(media: &Media) -> Vec<String> {
    let flagged = |flag: Option<bool>| flag == Some(true);
    let mut tags: Vec<_> = media
        .tags
        .iter()
        .flatten()
        .filter(|tag| !flagged(tag.spoiler) && !flagged(tag.always_spoiler) && !flagged(tag.adult))
        .filter(|tag| !tag.name.trim().is_empty() && tag.rank.is_some_and(|rank| rank >= THEME_FITS))
        .collect();
    tags.sort_by_key(|tag| std::cmp::Reverse(tag.rank));
    tags.into_iter().take(THEMES).map(|tag| tag.name.trim().to_owned()).collect()
}

/// Its places among every anime (`#1 most popular · #65 highest rated`).
fn ranking_of(media: &Media) -> Option<String> {
    let place = |kind: &str, words: &str| {
        let mut all_time = media.rankings.iter().flatten().filter(|ranking| ranking.all_time == Some(true) && ranking.rank > 0);
        all_time.find(|ranking| ranking.kind.as_deref() == Some(kind)).map(|ranking| format!("#{} {words}", ranking.rank))
    };
    let places: Vec<String> = [place("RATED", "highest rated"), place("POPULAR", "most popular")].into_iter().flatten().collect();
    (!places.is_empty()).then(|| places.join(" \u{b7} "))
}

/// The countries anime comes from, by name; any other keeps its code.
fn country_name(code: &str) -> String {
    match code {
        "JP" => "Japan",
        "CN" => "China",
        "KR" => "South Korea",
        "TW" => "Taiwan",
        other => other,
    }
    .to_owned()
}

/// The licensed services that stream it, as AniList lists them, each once.
fn services_of(media: &Media) -> Option<String> {
    let mut sites: Vec<&str> = Vec::new();
    for link in media.links.iter().flatten() {
        let site = link.site.as_deref().map(str::trim).unwrap_or_default();
        let streams = link.kind.as_deref() == Some("STREAMING") && link.disabled != Some(true);
        if streams && !site.is_empty() && !sites.contains(&site) {
            sites.push(site);
        }
    }
    (!sites.is_empty()).then(|| sites.join(", "))
}

/// AniList's one trailer: a YouTube page, with the stills the player and the
/// thumbnail card read. A site this build cannot open is left out.
fn trailer_of(media: &Media) -> Vec<Trailer> {
    let Some(trailer) = media.trailer.as_ref() else { return Vec::new() };
    let Some(id) = trailer.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) else { return Vec::new() };
    let site = trailer.site.as_deref().map(str::trim).unwrap_or_default();
    if !site.is_empty() && !site.eq_ignore_ascii_case("youtube") {
        return Vec::new();
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Vec::new();
    }
    let mut stills: Vec<String> = Vec::new();
    if let Some(thumbnail) = trailer.thumbnail.as_deref().map(str::trim).filter(|url| url.starts_with("https://")) {
        stills.push(thumbnail.to_owned());
    }
    stills.extend(["maxresdefault", "hq720", "mqdefault"].iter().map(|size| format!("https://i.ytimg.com/vi/{id}/{size}.jpg")));
    vec![Trailer { name: String::new(), kind: "trailer".into(), url: format!("https://www.youtube.com/watch?v={id}"), stills }]
}

/// The titles people recommend alongside this one, best rated first (AniList's
/// `recommendations`), as the Community rail.
fn recommended_of(media: &Media) -> Vec<Related> {
    let nodes = media.recommendations.as_ref().map(|recommendations| recommendations.nodes.as_slice()).unwrap_or_default();
    let mut rail = Vec::new();
    for recommendation in nodes {
        // A negative rating is the community downvoting it: not a recommendation
        // to show beside the title.
        if recommendation.rating.is_some_and(|rating| rating < 0) {
            continue;
        }
        let Some(node) = recommendation.media.as_ref() else { continue };
        let related = related_of(node, media.id, recommendation.rating.and_then(|rating| u32::try_from(rating).ok()));
        push_related(&mut rail, related);
    }
    rail
}

/// The related anime (AniList's `relations`): sequels, prequels, side stories,
/// spin-offs and the rest, as the Similar rail, what to watch before and after
/// it first (a long show has dozens of side stories). Manga and novel entries are left
/// out: this app plays anime, and a card is a thing to open.
fn similar_of(media: &Media) -> Vec<Related> {
    let edges = media.relations.as_ref().map(|relations| relations.edges.as_slice()).unwrap_or_default();
    let mut edges: Vec<_> = edges.iter().collect();
    edges.sort_by_key(|edge| match edge.relation.as_deref() {
        Some("SEQUEL") => 0,
        Some("PREQUEL") => 1,
        Some("PARENT") => 2,
        Some("CHARACTER" | "SUMMARY" | "OTHER") => 4,
        _ => 3,
    });
    let mut rail = Vec::new();
    for edge in edges {
        if rail.len() >= RAIL_SIZE as usize {
            break;
        }
        let Some(node) = edge.node.as_ref() else { continue };
        push_related(&mut rail, related_of(node, media.id, None));
    }
    rail
}

/// One related media as a card, or `None` when it cannot be opened here: no id,
/// no name, an adult title, a non-anime entry, or the title itself.
fn related_of(node: &RelatedMedia, own: u64, users: Option<u32>) -> Option<Related> {
    if node.id == 0 || node.id == own || node.adult || !node.is_anime() {
        return None;
    }
    let name = node.name()?;
    Some(Related {
        id: format!("anilist:{}", node.id),
        kind: node.kind().to_owned(),
        name,
        year: node.year(),
        poster: node.poster(),
        background: node.background(),
        users: users.filter(|users| *users > 0),
        source: Some(DESCRIPTOR.id.into()),
    })
}

fn push_related(rail: &mut Vec<Related>, related: Option<Related>) {
    if let Some(related) = related {
        if !rail.iter().any(|kept| kept.id == related.id) {
            rail.push(related);
        }
    }
}

/// What the series page calls the airing state: a finished or cancelled show is
/// `Ended`, one still coming or on a break is `Continuing`.
fn status_of(status: Option<&str>) -> Option<String> {
    match status? {
        "FINISHED" | "CANCELLED" => Some("Ended".into()),
        "RELEASING" | "NOT_YET_RELEASED" | "HIATUS" => Some("Continuing".into()),
        _ => None,
    }
}

fn format_name(format: &str) -> String {
    match format {
        "TV_SHORT" => "TV Short".into(),
        "MOVIE" => "Movie".into(),
        other => other.to_owned(),
    }
}

/// AniList's source material (`LIGHT_NOVEL`, `ORIGINAL`, …) as the details row
/// prints it.
fn source_name(source: &str) -> String {
    match source {
        "LIGHT_NOVEL" => "Light novel".into(),
        "VISUAL_NOVEL" => "Visual novel".into(),
        "VIDEO_GAME" => "Video game".into(),
        "WEB_NOVEL" => "Web novel".into(),
        "ONE_SHOT" => "One shot".into(),
        other => capitalised(other),
    }
}

fn format_season(season: &str) -> String {
    capitalised(season)
}

/// `fall` → `Fall`; the rest of the word keeps its lower case.
fn capitalised(raw: &str) -> String {
    let lowered = raw.to_ascii_lowercase();
    let mut chars = lowered.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::fake::{Fake, Reply};

    const MEDIA: &str = include_str!("../tests/fixtures/media.json");

    fn ask(fake: &Fake, id: &str) -> Option<TitleDetails> {
        AnilistMeta.details(&MetaCtx::new(fake), &TitleRef::new("stremio", id, "series")).unwrap()
    }

    #[test]
    fn only_anilist_ids_are_answered_and_without_a_request() {
        let fake = Fake::new(vec![]);
        for id in ["tt0388629", "kitsu:12:3", "anilist:21:5", "anilist:abc", "anilist:0", "mal:0", "tmdb:21", "mal:x", ""] {
            assert!(ask(&fake, id).is_none(), "{id}");
        }
        assert_eq!(fake.requests(), 0);
    }

    #[test]
    fn a_kitsu_id_goes_through_arm_to_one_media_request() {
        let arm = r#"{"anidb":69,"anilist":21,"imdb":"tt0388629","kitsu":12,"myanimelist":21,"themoviedb":37854}"#;
        let fake = Fake::new(vec![Reply::ok(MEDIA)]).arm(arm);
        let details = ask(&fake, "kitsu:12").expect("an answer");
        let gets = fake.gets.lock().unwrap().clone();
        assert_eq!(gets.len(), 1);
        assert!(gets[0].contains("source=kitsu") && gets[0].contains("id=12"), "{gets:?}");
        assert_eq!(fake.requests(), 1);
        assert_eq!(fake.variables(0), json!({"id": 21}));
        assert!(fake.query(0).contains("Media(id:$id"));
        assert_eq!(details.id, "kitsu:12", "the card keeps the id it was asked by");
        assert_eq!(details.name, "ONE PIECE");
    }

    #[test]
    fn an_anidb_id_is_asked_of_arm_by_anidb_and_an_unknown_one_is_no_answer() {
        let fake = Fake::new(vec![]).arm("null");
        assert!(ask(&fake, "anidb:69").is_none());
        assert!(fake.gets.lock().unwrap()[0].contains("source=anidb"));
        assert_eq!(fake.requests(), 0, "no AniList id, no media request");
        let fake = Fake::new(vec![]).arm(r#"{"anidb":70,"anilist":null,"kitsu":3}"#);
        assert!(ask(&fake, "kitsu:3").is_none());
        assert_eq!(fake.requests(), 0);
    }

    #[test]
    fn a_mal_id_is_one_id_mal_query_and_no_arm_call() {
        let fake = Fake::new(vec![Reply::ok(MEDIA)]);
        let details = ask(&fake, "mal:21").expect("an answer");
        assert_eq!(fake.requests(), 1);
        assert!(fake.gets.lock().unwrap().is_empty(), "AniList searches by idMal itself");
        assert_eq!(fake.variables(0), json!({"id": 21}));
        assert!(fake.query(0).contains("Media(idMal:$id,type:ANIME)"), "{}", fake.query(0));
        assert_eq!(details.id, "mal:21");
    }

    #[test]
    fn a_series_is_described_with_its_facts() {
        let fake = Fake::new(vec![Reply::ok(MEDIA)]);
        let details = ask(&fake, "anilist:21").expect("an answer");
        assert_eq!(fake.variables(0), json!({"id": 21}));
        assert_eq!(details.id, "anilist:21");
        assert_eq!(details.name, "ONE PIECE");
        assert_eq!(details.year.as_deref(), Some("1999"));
        assert_eq!(details.released.as_deref(), Some("1999-10-20"));
        assert_eq!(details.series_status.as_deref(), Some("Continuing"));
        assert!(details.rating.as_deref().is_some_and(|rating| rating.len() == 3 && rating.contains('.')), "{:?}", details.rating);
        assert!(details.poster.is_some() && !details.genres.is_empty());
        assert!(details.episodes.is_empty(), "the Kitsu source lists episodes");
        let fact = |id: &str| details.extras.iter().find(|fact| fact.id == id).map(|fact| fact.value.clone());
        assert_eq!(fact("format").as_deref(), Some("TV"));
        assert_eq!(fact("studio").as_deref(), Some("Toei Animation"));
        assert_eq!(fact("episodes"), None, "One Piece has no known count");
        assert!(fact("next_episode").unwrap().starts_with("Episode "), "{:?}", fact("next_episode"));
    }

    #[test]
    fn the_next_episode_is_a_utc_date_and_a_finished_film_has_no_series_status() {
        let body = r#"{"data":{"Media":{"id":9,"title":{"english":"A Film"},"format":"MOVIE","status":"FINISHED","episodes":1,
            "averageScore":84,"studios":{"nodes":[{"name":"X"},{"name":"Y"}]},"nextAiringEpisode":{"episode":12,"airingAt":1796774400}}}}"#;
        let fake = Fake::new(vec![Reply::ok(body)]);
        let details = ask(&fake, "anilist:9").unwrap();
        let fact = |id: &str| details.extras.iter().find(|fact| fact.id == id).map(|fact| fact.value.clone());
        assert_eq!(fact("next_episode").as_deref(), Some("Episode 12 \u{b7} 2026-12-09"));
        assert_eq!(fact("studio").as_deref(), Some("X, Y"));
        assert_eq!(fact("format").as_deref(), Some("Movie"));
        assert_eq!(details.rating.as_deref(), Some("8.4"));
        assert_eq!(details.series_status, None);
        assert_eq!(status_of(Some("FINISHED")).as_deref(), Some("Ended"));
    }

    #[test]
    fn the_people_themes_and_ranking_are_read() {
        let body = r#"{"data":{"Media":{"id":9,"title":{"english":"A Show","romaji":"Aru Show"},"format":"TV","countryOfOrigin":"JP",
            "bannerImage":"https://b/9.jpg",
            "characters":{"edges":[{"node":{"name":{"full":"Hero"}},"voiceActors":[{"name":{"full":"Voice  One "}}]},
                {"node":{"name":{"full":"Mute"}},"voiceActors":[]}]},
            "staff":{"edges":[{"role":"Original Creator","node":{"name":{"full":"Creator"}}},
                {"role":"Director (eps 1-278)","node":{"name":{"full":"Director"}}},
                {"role":"Director of Photography","node":{"name":{"full":"Camera"}}},
                {"role":"Episode Director","node":{"name":{"full":"Episodes"}}},
                {"role":"Series Composition","node":{"name":{"full":"Writer"}}},{"role":"Script","node":{"name":{"full":"Writer"}}},
                {"role":"Music","node":{"name":{"full":"Composer"}}}]},
            "rankings":[{"rank":65,"type":"RATED","allTime":true},{"rank":1,"type":"RATED","allTime":false},
                {"rank":2,"type":"POPULAR","allTime":true}],
            "tags":[{"name":"Magic","rank":70},{"name":"Travel","rank":90},{"name":"He dies","rank":99,"isMediaSpoiler":true},
                {"name":"Barely","rank":20}],
            "relations":{"edges":[{"relationType":"CHARACTER","node":{"id":1,"type":"ANIME","title":{"romaji":"Cameo"}}},
                {"relationType":"SIDE_STORY","node":{"id":2,"type":"ANIME","title":{"romaji":"Side"}}},
                {"relationType":"SEQUEL","node":{"id":3,"type":"ANIME","title":{"romaji":"Next"}}}]}}}}"#;
        let details = ask(&Fake::new(vec![Reply::ok(body)]), "anilist:9").unwrap();
        assert_eq!(details.cast, ["Voice One (Hero)"]);
        assert_eq!(details.directors, ["Director"]);
        assert_eq!(details.writers, ["Writer"], "one person, one name");
        assert_eq!(details.countries, ["Japan"]);
        assert!(details.background_is_banner, "a source with a real background replaces it");
        let fact = |id: &str| details.extras.iter().find(|fact| fact.id == id).map(|fact| fact.value.as_str());
        assert_eq!(fact("original_title"), Some("Aru Show"));
        assert_eq!(fact("creator"), Some("Creator"));
        assert_eq!(fact("music"), Some("Composer"));
        assert_eq!(fact("themes"), Some("Travel, Magic"), "best first, no spoiler and nothing that barely fits");
        assert_eq!(fact("ranking"), Some("#65 highest rated \u{b7} #2 most popular"));
        let similar: Vec<&str> = details.similar.iter().map(|related| related.name.as_str()).collect();
        assert_eq!(similar, ["Next", "Side", "Cameo"], "what to watch next leads");
    }

    #[test]
    fn the_licensed_services_are_named_once_each() {
        let body = r#"{"data":{"Media":{"id":9,"title":{"english":"A Show"},"format":"TV","externalLinks":[
            {"site":"Service One","type":"STREAMING","isDisabled":false},{"site":"Official Site","type":"INFO"},
            {"site":"Service One","type":"STREAMING"},{"site":"Gone","type":"STREAMING","isDisabled":true},
            {"site":"Service Two","type":"STREAMING"}]}}}"#;
        let details = ask(&Fake::new(vec![Reply::ok(body)]), "anilist:9").unwrap();
        let fact = details.extras.iter().find(|fact| fact.id == "where_to_watch").map(|fact| fact.value.as_str());
        assert_eq!(fact, Some("Service One, Service Two"));
    }

    #[test]
    fn an_unknown_media_is_no_answer_and_a_rate_limit_is_an_error() {
        let fake = Fake::new(vec![
            Reply::status(404, r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#),
            Reply::status(429, "{}"),
        ]);
        assert!(ask(&fake, "anilist:1").is_none());
        let error = AnilistMeta.details(&MetaCtx::new(&fake), &TitleRef::new("stremio", "anilist:2", "series")).unwrap_err();
        assert!(matches!(refused(&error), Some(Refused::RateLimited { .. })));
    }

    #[test]
    fn the_rails_runtime_and_trailer_come_from_anilist() {
        let body = r#"{"data":{"Media":{"id":21,"title":{"english":"One Piece"},"format":"TV","status":"RELEASING",
            "duration":24,"season":"FALL","seasonYear":1999,"source":"MANGA",
            "trailer":{"id":"abc_123","site":"youtube","thumbnail":"https://img.example/t.jpg"},
            "recommendations":{"nodes":[
                {"rating":120,"mediaRecommendation":{"id":300,"type":"ANIME","title":{"romaji":"Naruto"},"format":"TV",
                    "seasonYear":2002,"coverImage":{"large":"https://p/300.jpg"},"bannerImage":"https://b/300.jpg","isAdult":false}},
                {"rating":80,"mediaRecommendation":{"id":300,"type":"ANIME","title":{"romaji":"Naruto"},"format":"TV"}},
                {"rating":-3,"mediaRecommendation":{"id":301,"type":"ANIME","title":{"romaji":"Downvoted"},"format":"TV"}},
                {"rating":4,"mediaRecommendation":{"id":302,"type":"MANGA","title":{"romaji":"A Manga"},"format":"MANGA"}},
                {"rating":5,"mediaRecommendation":{"id":303,"type":"ANIME","title":{"romaji":"Adult"},"format":"TV","isAdult":true}},
                {"rating":0,"mediaRecommendation":{"id":304,"type":"ANIME","title":{"romaji":"Film"},"format":"MOVIE",
                    "seasonYear":2020,"coverImage":{"extraLarge":"https://p/304.jpg"}}}
            ]},
            "relations":{"edges":[
                {"node":{"id":305,"type":"ANIME","title":{"romaji":"Sequel"},"format":"TV","seasonYear":2005,
                    "coverImage":{"large":"https://p/305.jpg"}}},
                {"node":{"id":21,"type":"ANIME","title":{"romaji":"Self"},"format":"TV"}},
                {"node":{"id":306,"type":"MANGA","title":{"romaji":"Manga"},"format":"MANGA"}}
            ]}}}}"#;
        let fake = Fake::new(vec![Reply::ok(body)]);
        let details = ask(&fake, "anilist:21").expect("an answer");
        let query = fake.query(0);
        assert!(
            query.contains("recommendations(page:1,perPage:12,sort:RATING_DESC)")
                && query.contains("relations{edges{relationType node{")
                && query.contains("duration")
                && query.contains("trailer{id site thumbnail}"),
            "{query}"
        );
        assert_eq!(details.runtime.as_deref(), Some("24 min"));
        let fact = |id: &str| details.extras.iter().find(|fact| fact.id == id).map(|fact| fact.value.clone());
        assert_eq!(fact("season").as_deref(), Some("Fall 1999"));
        assert_eq!(fact("source").as_deref(), Some("Manga"));

        assert_eq!(details.trailers.len(), 1);
        let trailer = &details.trailers[0];
        assert_eq!(trailer.url, "https://www.youtube.com/watch?v=abc_123");
        assert_eq!(trailer.kind, "trailer");
        assert_eq!(trailer.stills[0], "https://img.example/t.jpg");
        assert!(trailer.stills.iter().any(|still| still.contains("maxresdefault")));

        let recommended: Vec<(&str, &str, Option<u32>, Option<&str>)> = details
            .recommended
            .iter()
            .map(|related| (related.id.as_str(), related.kind.as_str(), related.users, related.year.as_deref()))
            .collect();
        assert_eq!(
            recommended,
            [("anilist:300", "series", Some(120), Some("2002")), ("anilist:304", "movie", None, Some("2020"))],
            "community recommendations: downvoted, adult, manga and duplicate cards left out; a zero count is no count"
        );
        assert_eq!(details.recommended[0].name, "Naruto");
        assert_eq!(details.recommended[0].poster.as_deref(), Some("https://p/300.jpg"));
        assert_eq!(details.recommended[0].source.as_deref(), Some("anilist"));
        assert_eq!(details.recommended[1].name, "Film");

        let similar: Vec<(&str, &str, Option<&str>)> =
            details.similar.iter().map(|related| (related.id.as_str(), related.kind.as_str(), related.year.as_deref())).collect();
        assert_eq!(similar, [("anilist:305", "series", Some("2005"))], "relations: the anime entries alone, never the title itself");
        assert_eq!(details.similar[0].name, "Sequel");
        assert_eq!(details.similar[0].poster.as_deref(), Some("https://p/305.jpg"));
        assert_eq!(details.similar[0].users, None, "a relation has no vote count");
    }

    #[test]
    fn the_shows_other_seasons_come_in_the_same_request_and_in_its_order() {
        let mut body: serde_json::Value = serde_json::from_str(MEDIA).unwrap();
        let card = |id: u64, name: &str| json!({"id": id, "type": "ANIME", "format": "TV", "title": {"english": name}});
        body["data"]["Page"] = json!({"media": [card(3, "Third"), card(1, "First")]});
        let fake = Fake::new(vec![Reply::ok(&body.to_string())]);
        let part = |anilist, season, part| ShowPart { anilist, season, part };
        let show = [part(1, 1, None), part(2, 2, Some(1)), part(3, 2, Some(2))];
        let ctx = MetaCtx { show: &show, ..MetaCtx::new(&fake) };
        let details = AnilistMeta.details(&ctx, &TitleRef::new("stremio", "anilist:1", "series")).unwrap().unwrap();
        let entries: Vec<_> = details.entries.iter().map(|entry| (entry.card.id.as_str(), entry.season, entry.part)).collect();
        assert_eq!(entries, [("anilist:1", 1, None), ("anilist:3", 2, Some(2))], "one AniList does not name is left out");
        assert_eq!(fake.requests(), 1);
        assert_eq!(fake.variables(0)["show"], json!([1, 2, 3]));
        let query = fake.query(0);
        assert!(query.starts_with("query($id:Int,$show:[Int]){Media("), "{query}");
        assert_eq!(query.matches('{').count(), query.matches('}').count(), "{query}");
    }
}
