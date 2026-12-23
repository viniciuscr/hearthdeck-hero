//! AniList's `Media` record, as the catalogue and the metadata source read it.
//!
//! One selection and one reading for both, so a card and its page cannot
//! disagree about a title's name or year.

use serde::Deserialize;

/// The fields asked of every media. Kept as one string so the two sources send
/// the same selection (and a field renamed upstream is fixed in one place).
pub(crate) const FIELDS: &str = "id idMal title{romaji english native userPreferred} format status episodes seasonYear season \
startDate{year month day} coverImage{extraLarge large} bannerImage description(asHtml:false) genres averageScore \
studios(isMain:true){nodes{name}} nextAiringEpisode{episode airingAt} isAdult";

/// The fields a related card asks: enough to draw it, open it and ask for its
/// streams, and not the whole `FIELDS` selection (a recommendation list would
/// otherwise carry studios, airing schedules and descriptions for every card).
pub(crate) const CARD_FIELDS: &str =
    "id type title{romaji english userPreferred} format seasonYear startDate{year} coverImage{extraLarge large} bannerImage isAdult";

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Media {
    pub id: u64,
    #[serde(rename = "idMal")]
    pub id_mal: Option<u64>,
    pub title: Names,
    pub format: Option<String>,
    pub status: Option<String>,
    pub episodes: Option<u32>,
    /// Minutes one episode runs (AniList's `duration`).
    pub duration: Option<u32>,
    pub season: Option<String>,
    #[serde(rename = "seasonYear")]
    pub season_year: Option<i32>,
    #[serde(rename = "startDate")]
    pub start_date: Date,
    #[serde(rename = "coverImage")]
    pub cover: Cover,
    #[serde(rename = "bannerImage")]
    pub banner: Option<String>,
    pub description: Option<String>,
    pub genres: Option<Vec<String>>,
    #[serde(rename = "averageScore")]
    pub score: Option<u32>,
    pub studios: Studios,
    #[serde(rename = "nextAiringEpisode")]
    pub next: Option<Next>,
    #[serde(rename = "isAdult")]
    pub adult: bool,
    /// The source material (`ORIGINAL`, `MANGA`, `LIGHT_NOVEL`, …).
    pub source: Option<String>,
    /// The one trailer AniList names (usually YouTube) and its still.
    pub trailer: Option<MediaTrailer>,
    /// Community recommendations, best rated first; the page's Community rail.
    pub recommendations: Option<Recommendations>,
    /// Related anime: sequels, prequels, side stories, spin-offs; the page's
    /// Similar rail for an anime.
    pub relations: Option<Relations>,
    /// The pages AniList lists for it; the licensed services among them are
    /// where the page says it can be watched.
    #[serde(rename = "externalLinks")]
    pub links: Option<Vec<ExternalLink>>,
    #[serde(rename = "countryOfOrigin")]
    pub country: Option<String>,
    pub characters: Option<Characters>,
    pub staff: Option<Staff>,
    pub rankings: Option<Vec<Ranking>>,
    pub tags: Option<Vec<Tag>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Characters {
    pub edges: Vec<CharacterEdge>,
}

/// A character, with who voices it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CharacterEdge {
    pub node: Option<Person>,
    #[serde(rename = "voiceActors")]
    pub voices: Option<Vec<Person>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Staff {
    pub edges: Vec<StaffEdge>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct StaffEdge {
    /// `Director`, `Series Composition`, `Director (eps 1-278)`…
    pub role: Option<String>,
    pub node: Option<Person>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Person {
    pub name: PersonName,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct PersonName {
    pub full: Option<String>,
}

impl Person {
    /// The name with its runs of blanks closed (AniList has `Kazuhiro Yamada `
    /// and `Daisuke  Kusaka`); `None` when it has none.
    pub fn name(&self) -> Option<String> {
        let name = self.name.full.as_deref()?.split_whitespace().collect::<Vec<_>>().join(" ");
        (!name.is_empty()).then_some(name)
    }
}

/// Where it stands among every anime, or among its year's.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Ranking {
    pub rank: u32,
    /// `RATED` or `POPULAR`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(rename = "allTime")]
    pub all_time: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Tag {
    pub name: String,
    /// How much it fits, 0 to 100, by the community's votes.
    pub rank: Option<u32>,
    #[serde(rename = "isMediaSpoiler")]
    pub spoiler: Option<bool>,
    #[serde(rename = "isGeneralSpoiler")]
    pub always_spoiler: Option<bool>,
    #[serde(rename = "isAdult")]
    pub adult: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ExternalLink {
    pub site: Option<String>,
    /// `STREAMING`, `INFO` or `SOCIAL`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(rename = "isDisabled")]
    pub disabled: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Recommendations {
    pub nodes: Vec<Recommendation>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Recommendation {
    /// How many people recommend it; negative when downvoted more than upvoted.
    pub rating: Option<i32>,
    #[serde(rename = "mediaRecommendation")]
    pub media: Option<RelatedMedia>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Relations {
    pub edges: Vec<RelationEdge>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RelationEdge {
    /// `SEQUEL`, `PREQUEL`, `SIDE_STORY`, `CHARACTER`…
    #[serde(rename = "relationType")]
    pub relation: Option<String>,
    pub node: Option<RelatedMedia>,
}

/// One media of a recommendation or relation, as a card needs it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RelatedMedia {
    pub id: u64,
    #[serde(rename = "type")]
    pub media_type: Option<String>,
    pub title: Names,
    pub format: Option<String>,
    #[serde(rename = "seasonYear")]
    pub season_year: Option<i32>,
    #[serde(rename = "startDate")]
    pub start_date: Date,
    #[serde(rename = "coverImage")]
    pub cover: Cover,
    #[serde(rename = "bannerImage")]
    pub banner: Option<String>,
    #[serde(rename = "isAdult")]
    pub adult: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct MediaTrailer {
    pub id: Option<String>,
    pub site: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Names {
    pub romaji: Option<String>,
    pub english: Option<String>,
    #[serde(rename = "userPreferred")]
    pub preferred: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Date {
    pub year: Option<i32>,
    pub month: Option<u32>,
    pub day: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Cover {
    #[serde(rename = "extraLarge")]
    pub extra_large: Option<String>,
    pub large: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Studios {
    pub nodes: Vec<Studio>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct Studio {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Next {
    pub episode: u32,
    #[serde(rename = "airingAt")]
    pub airing_at: i64,
}

impl Media {
    /// `movie` for a film, `series` for everything else (TV, OVA, ONA, specials
    /// are all watched episode by episode).
    pub fn kind(&self) -> &'static str {
        kind_of(self.format.as_deref())
    }

    /// The English title, else AniList's own preferred one, else the romaji.
    pub fn name(&self) -> Option<String> {
        picked_name(&self.title)
    }

    pub fn year(&self) -> Option<String> {
        year_of(self.season_year, self.start_date.year)
    }

    /// The first airing day (`2026-01-09`), only when AniList knows all of it.
    pub fn released(&self) -> Option<String> {
        let Date { year: Some(year), month: Some(month), day: Some(day) } = self.start_date else { return None };
        Some(format!("{year:04}-{month:02}-{day:02}"))
    }

    pub fn poster(&self) -> Option<String> {
        poster_of(&self.cover)
    }

    pub fn background(&self) -> Option<String> {
        non_blank(self.banner.as_deref())
    }

    pub fn text(&self) -> Option<String> {
        let text = strip_html(self.description.as_deref()?);
        let text = without_credit(&text);
        (!text.is_empty()).then(|| text.to_owned())
    }

    /// The romaji title, when the page does not already lead with it.
    pub fn original_name(&self) -> Option<String> {
        non_blank(self.title.romaji.as_deref()).filter(|romaji| self.name().is_none_or(|name| !name.eq_ignore_ascii_case(romaji)))
    }

    pub fn genre_list(&self) -> Vec<String> {
        self.genres.iter().flatten().map(|genre| genre.trim().to_owned()).filter(|genre| !genre.is_empty()).collect()
    }

    /// `24 min`, or nothing when AniList has no length.
    pub fn runtime(&self) -> Option<String> {
        self.duration.filter(|minutes| *minutes > 0).map(|minutes| format!("{minutes} min"))
    }
}

impl RelatedMedia {
    /// Whether this card is an anime, not a manga/novel entry a relation or a
    /// recommendation can point at. A record that says nothing keeps it.
    pub fn is_anime(&self) -> bool {
        !self.media_type.as_deref().is_some_and(|kind| kind.eq_ignore_ascii_case("MANGA") || kind.eq_ignore_ascii_case("NOVEL"))
    }

    pub fn kind(&self) -> &'static str {
        kind_of(self.format.as_deref())
    }

    pub fn name(&self) -> Option<String> {
        picked_name(&self.title)
    }

    pub fn year(&self) -> Option<String> {
        year_of(self.season_year, self.start_date.year)
    }

    pub fn poster(&self) -> Option<String> {
        poster_of(&self.cover)
    }

    pub fn background(&self) -> Option<String> {
        non_blank(self.banner.as_deref())
    }
}

/// `movie` for a film, `series` for everything else.
fn kind_of(format: Option<&str>) -> &'static str {
    if format == Some("MOVIE") {
        "movie"
    } else {
        "series"
    }
}

/// The English title, else AniList's own preferred one, else the romaji.
fn picked_name(title: &Names) -> Option<String> {
    [&title.english, &title.preferred, &title.romaji]
        .into_iter()
        .flatten()
        .map(|name| name.trim())
        .find(|name| !name.is_empty())
        .map(str::to_owned)
}

fn year_of(season_year: Option<i32>, start_year: Option<i32>) -> Option<String> {
    season_year.or(start_year).map(|year| year.to_string())
}

fn poster_of(cover: &Cover) -> Option<String> {
    non_blank(cover.extra_large.as_deref()).or_else(|| non_blank(cover.large.as_deref()))
}

fn non_blank(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// A description without the line that credits who wrote it (`(Source: X)`),
/// which AniList's contributors put last.
fn without_credit(text: &str) -> &str {
    let (kept, last) = text.rsplit_once('\n').unwrap_or(("", text));
    let credit = last.trim().to_ascii_lowercase();
    if credit.starts_with("(source") && credit.ends_with(')') {
        kept.trim_end()
    } else {
        text
    }
}

/// AniList's description with its HTML taken out: `<br>` becomes a line break,
/// every other tag goes, the common entities are decoded, and runs of blank lines
/// collapse to one. (`asHtml:false` still leaves `<br>`, `<i>` and `<b>` in.)
pub(crate) fn strip_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '<' {
            text.push(c);
            continue;
        }
        let mut tag = String::new();
        let mut closed = false;
        for next in chars.by_ref() {
            if next == '>' {
                closed = true;
                break;
            }
            tag.push(next);
        }
        if !closed {
            // A lone `<` in prose, not a tag.
            text.push('<');
            text.push_str(&tag);
        } else if tag.trim_start_matches('/').trim().to_ascii_lowercase().starts_with("br") {
            text.push('\n');
        }
    }
    let text = decode(&text);
    let mut out = String::with_capacity(text.len());
    let mut blank_lines = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            blank_lines += 1;
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            if blank_lines > 0 {
                out.push('\n');
            }
        }
        blank_lines = 0;
        out.push_str(line);
    }
    out
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix('#')
                .and_then(|number| match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => number.parse().ok(),
                })
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_credit_line_is_not_part_of_the_story() {
        assert_eq!(without_credit("He runs.\n\n(Source: X)"), "He runs.");
        assert_eq!(without_credit("He runs (Source: no)."), "He runs (Source: no).");
        assert_eq!(without_credit("(Source: X)"), "");
    }

    #[test]
    fn html_is_stripped_to_paragraphs() {
        let text =
            strip_html("The second season of <i>Ao no Hako</i>.<br><br>\nAs Taiki &amp; Chinatsu &#8212; &quot;go&quot;<br>(Source: X)");
        assert_eq!(text, "The second season of Ao no Hako.\n\nAs Taiki & Chinatsu \u{2014} \"go\"\n(Source: X)");
    }

    #[test]
    fn a_lone_angle_bracket_and_an_unknown_entity_survive() {
        assert_eq!(strip_html("a < b &unknown; c & d"), "a < b &unknown; c & d");
    }
}
