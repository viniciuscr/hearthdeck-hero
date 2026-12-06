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
        if self.format.as_deref() == Some("MOVIE") {
            "movie"
        } else {
            "series"
        }
    }

    /// The English title, else AniList's own preferred one, else the romaji.
    pub fn name(&self) -> Option<String> {
        [&self.title.english, &self.title.preferred, &self.title.romaji]
            .into_iter()
            .flatten()
            .map(|name| name.trim())
            .find(|name| !name.is_empty())
            .map(str::to_owned)
    }

    pub fn year(&self) -> Option<String> {
        self.season_year.or(self.start_date.year).map(|year| year.to_string())
    }

    /// The first airing day (`2026-01-09`), only when AniList knows all of it.
    pub fn released(&self) -> Option<String> {
        let Date { year: Some(year), month: Some(month), day: Some(day) } = self.start_date else { return None };
        Some(format!("{year:04}-{month:02}-{day:02}"))
    }

    pub fn poster(&self) -> Option<String> {
        non_blank(self.cover.extra_large.as_deref()).or_else(|| non_blank(self.cover.large.as_deref()))
    }

    pub fn background(&self) -> Option<String> {
        non_blank(self.banner.as_deref())
    }

    pub fn text(&self) -> Option<String> {
        let text = strip_html(self.description.as_deref()?);
        (!text.is_empty()).then_some(text)
    }

    pub fn genre_list(&self) -> Vec<String> {
        self.genres.iter().flatten().map(|genre| genre.trim().to_owned()).filter(|genre| !genre.is_empty()).collect()
    }
}

fn non_blank(text: Option<&str>) -> Option<String> {
    text.map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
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
