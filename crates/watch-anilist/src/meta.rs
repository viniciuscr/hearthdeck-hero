//! AniList as a **metadata** source: what an `anilist:N` title is.
//!
//! It answers only for those ids (the Anime tab's own), and costs one request.
//! It lists no episodes: the Kitsu source provides them, with the ids the stream
//! addons are asked for. What this adds is what AniList knows best: the synopsis,
//! the score, the studio and when the next episode airs.

use anyhow::Result;
use chrono::DateTime;
use serde_json::json;

use heronite_watch_core::metadata::{Fact, MetaCtx, MetaDescriptor, TitleDetails, TitleRef, WatchMetadataSource};

use crate::client::{graphql, refused, Refused};
use crate::media::{Media, FIELDS};

const DESCRIPTOR: MetaDescriptor = MetaDescriptor { id: "anilist", name: "AniList", applies_to: &[] };

/// AniList as a metadata source. Stateless: the details cache keeps its answers.
#[derive(Clone, Copy, Debug, Default)]
pub struct AnilistMeta;

impl WatchMetadataSource for AnilistMeta {
    fn descriptor(&self) -> &MetaDescriptor {
        &DESCRIPTOR
    }

    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>> {
        let Some(id) = anilist_id(&title.id) else { return Ok(None) };
        let query = format!("query($id:Int){{Media(id:$id,type:ANIME){{{FIELDS}}}}}");
        let data = match graphql(ctx.http, None, &query, &json!({ "id": id })) {
            Ok(data) => data,
            // No such media is "no answer": another source fills the card.
            Err(error) if matches!(refused(&error), Some(Refused::Query { status: 404, .. })) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(media) = data.get("Media").filter(|media| !media.is_null()) else { return Ok(None) };
        let media: Media = serde_json::from_value(media.clone())?;
        Ok(details_of(&media, title))
    }
}

/// The id of an `anilist:N` title id, and nothing else (not `anilist:N:5`, not a
/// `kitsu:` or IMDb id).
fn anilist_id(id: &str) -> Option<u64> {
    let (space, number) = id.trim().split_once(':')?;
    if space != "anilist" {
        return None;
    }
    number.parse().ok().filter(|id| *id > 0)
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
        rating: media.score.filter(|score| *score > 0).map(|score| format!("{:.1}", f64::from(score) / 10.0)),
        description: media.text(),
        genres: media.genre_list(),
        series_status: series.then(|| status_of(media.status.as_deref())).flatten(),
        poster: media.poster(),
        background: media.background(),
        ..TitleDetails::default()
    };
    let studios: Vec<&str> = media.studios.nodes.iter().map(|studio| studio.name.trim()).filter(|name| !name.is_empty()).collect();
    let next = media.next.as_ref().and_then(|next| {
        let day = DateTime::from_timestamp(next.airing_at, 0)?.format("%Y-%m-%d");
        Some(format!("Episode {} \u{b7} {day}", next.episode))
    });
    let facts = [
        ("studio", "Studio", (!studios.is_empty()).then(|| studios.join(", "))),
        ("format", "Format", media.format.as_deref().map(format_name)),
        ("episodes", "Episodes", media.episodes.filter(|count| *count > 0).map(|count| count.to_string())),
        ("next_episode", "Next episode", next),
    ];
    details.extras = facts
        .into_iter()
        .filter_map(|(id, label, value)| Some(Fact { id: id.into(), label: label.into(), value: value?, source: DESCRIPTOR.id.into() }))
        .collect();
    Some(details)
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
        for id in ["tt0388629", "kitsu:12", "anilist:21:5", "anilist:abc", "anilist:0", "mal:21", ""] {
            assert!(ask(&fake, id).is_none(), "{id}");
        }
        assert_eq!(fake.requests(), 0);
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
    fn an_unknown_media_is_no_answer_and_a_rate_limit_is_an_error() {
        let fake = Fake::new(vec![
            Reply::status(404, r#"{"errors":[{"message":"Not Found.","status":404}],"data":{"Media":null}}"#),
            Reply::status(429, "{}"),
        ]);
        assert!(ask(&fake, "anilist:1").is_none());
        let error = AnilistMeta.details(&MetaCtx::new(&fake), &TitleRef::new("stremio", "anilist:2", "series")).unwrap_err();
        assert!(matches!(refused(&error), Some(Refused::RateLimited { .. })));
    }
}
