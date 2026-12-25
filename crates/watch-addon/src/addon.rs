//! Stremio addons: manifest, catalog, meta and stream resources.
//!
//! The addon protocol is HTTP. Cinemeta supplies catalogs and metadata; the
//! `stream` addons the person installed supply streams. Transport URLs can carry the user's own
//! configuration, so they are never quoted in an error or a log line.

use anyhow::{anyhow, Context, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use heronite_watch_core::http::{http_status, redacted, Transport};
use heronite_watch_core::metadata::{Episode, TitleDetails, Trailer};
use heronite_watch_core::title::{Art, ProviderId, Title, TitleKey};
use heronite_watch_core::types::StreamChoice;

/// Addons serialize optional lists as `null`, and `serde(default)` only
/// covers a missing field; make `null` mean the same.
pub fn null_as_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// The entries that can be read. One odd entry must not cost the person the
/// rest of a list, so it is skipped; only the count is logged, never its content.
pub fn decode_entries<T: DeserializeOwned>(entries: Vec<Value>, what: &str) -> Vec<T> {
    let total = entries.len();
    let decoded: Vec<T> = entries.into_iter().filter_map(|entry| serde_json::from_value(entry).ok()).collect();
    if decoded.len() < total {
        log::warn!("watch: skipped {} of {total} unreadable {what} entries", total - decoded.len());
    }
    decoded
}

/// A list read entry by entry ([`decode_entries`]); `null` is an empty list, and
/// anything that is not a list is still an error.
pub fn lenient_list<'de, D, T>(deserializer: D) -> std::result::Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: DeserializeOwned,
{
    let entries: Vec<Value> = null_as_default(deserializer)?;
    let what = std::any::type_name::<T>().rsplit("::").next().unwrap_or_default();
    Ok(decode_entries(entries, what))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    #[serde(default, deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub resources: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub types: Vec<String>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub catalogs: Vec<Catalog>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub id_prefixes: Vec<String>,
}

impl Manifest {
    pub fn has_resource(&self, name: &str) -> bool {
        self.resources.iter().any(|resource| resource.as_str() == Some(name) || resource.get("name").and_then(Value::as_str) == Some(name))
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    #[serde(rename = "type", default, deserialize_with = "null_as_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub extra: Value,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaPreview {
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub year: Option<Value>,
    /// When the source says it came out (`1999-03-31T00:00:00.000Z`): a
    /// catalogue has no added date, so this is what "New" measures.
    #[serde(default)]
    pub released: Option<Value>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub genres: Vec<String>,
    /// The protocol spells the same list `genres`, and catalogues in the wild
    /// send `genre` (Cinemeta does both, on different entries). The same
    /// tolerance [`MetaDetails`] keeps: a source's spelling is not the
    /// screens', and the projection stores one list either way.
    #[serde(default, deserialize_with = "lenient_list")]
    pub genre: Vec<String>,
    #[serde(default)]
    pub runtime: Option<Value>,
}

impl MetaPreview {
    /// The title a catalogue preview describes, played by `provider`.
    ///
    /// The rail that lists it is the source's to record (`catalog` is one of
    /// many feeds); the protocol type only says what the title is.
    pub fn into_title(self, provider: &ProviderId) -> Title {
        let mut title = Title::new(TitleKey::of_source(&self.kind, &self.id, provider), &self.name).plays(provider.clone());
        title.released = text(self.released).as_deref().and_then(day_of);
        // "1999", or a series' "2011–2019", is what the library prints; a
        // preview that only names the day gets its year from it.
        title.release = text(self.year).or_else(|| title.released.as_deref().and_then(|day| day.get(..4)).map(str::to_owned));
        title.runtime = text(self.runtime);
        title.art = Art { poster: self.poster, background: self.background, logo: self.logo };
        title.description = self.description;
        title.genres = clean(if self.genres.is_empty() { self.genre } else { self.genres });
        title
    }
}

/// One `trailers` entry of a meta: a YouTube id (`source`) or an https page, and
/// the source's word for what it is (`Trailer`, `Teaser`, `Clip`).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaTrailer {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
}

/// One `videos` entry of a series' meta: an episode and what its row and the
/// stream request for it need.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaVideo {
    /// The addon's video id (`tt0944947:1:1`): what its `stream` resource takes.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub season: Option<u32>,
    /// The episode number; Cinemeta sends it as both `number` and `episode`.
    #[serde(default)]
    pub number: Option<u32>,
    #[serde(default)]
    pub episode: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
    /// The episode's name where the addon says `title` instead of `name`
    /// (Anime Kitsu). A field of its own, not an alias: an addon that sends
    /// both would make an alias a duplicate-field error.
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub released: Option<Value>,
    #[serde(default)]
    pub first_aired: Option<Value>,
    #[serde(default)]
    pub rating: Option<Value>,
    /// The same episode as IMDb numbers it, where the addon numbers its own way
    /// (Anime Kitsu): the show's id, and the season and episode there.
    #[serde(rename = "imdb_id", default)]
    pub imdb_id: Option<Value>,
    #[serde(default)]
    pub imdb_season: Option<Value>,
    #[serde(default)]
    pub imdb_episode: Option<Value>,
}

impl MetaVideo {
    /// The episode's IMDb video id (`tt2560140:3:13`), when the addon names the
    /// show, the season and the episode there. Loose values on purpose: one the
    /// addon got wrong costs this id, never the episode.
    pub fn imdb_video_id(&self) -> Option<String> {
        let show = self.imdb_id.as_ref()?.as_str().filter(|id| id.starts_with("tt"))?;
        let season = self.imdb_season.as_ref()?.as_u64()?;
        let episode = self.imdb_episode.as_ref()?.as_u64().filter(|episode| *episode > 0)?;
        Some(format!("{show}:{season}:{episode}"))
    }
}

/// The addon protocol's `meta` object: what a `meta/{type}/{id}.json` answers.
/// Addons send `null` for what they do not know, and Cinemeta joins its people
/// and countries with `, `.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetaDetails {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub year: Option<Value>,
    #[serde(default)]
    pub release_info: Option<Value>,
    #[serde(default)]
    pub released: Option<Value>,
    #[serde(default)]
    pub runtime: Option<Value>,
    #[serde(default)]
    pub imdb_rating: Option<Value>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub genres: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub genre: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub director: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub writer: Vec<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub cast: Vec<String>,
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default)]
    pub awards: Option<String>,
    #[serde(default)]
    pub status: Option<Value>,
    #[serde(default, deserialize_with = "lenient_list")]
    pub videos: Vec<MetaVideo>,
    /// Trailers, teasers and clips: the page a person opens and a still for the
    /// card. Standard Stremio protocol (`trailers: [{ source, type }]`), which
    /// Anime Kitsu and Cinemeta send.
    #[serde(default, deserialize_with = "lenient_list")]
    pub trailers: Vec<MetaTrailer>,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    /// The title's IMDb id, where the addon keys by another database's.
    #[serde(rename = "imdb_id", default)]
    pub imdb_id: Option<Value>,
}

impl MetaDetails {
    /// The wire object as the screens' details type, `None` without a name.
    /// The id and kind are the requested ones: they key the cache and the
    /// record, and an addon that omits them must not break that. `source` is
    /// left to the registry, which knows which source answered.
    pub fn into_details(self, id: &str, kind: &str) -> Option<TitleDetails> {
        let name = self.name.filter(|name| !name.trim().is_empty())?;
        let genres = if self.genres.is_empty() { self.genre } else { self.genres };
        let episodes = episodes_of(&self.videos, id);
        Some(TitleDetails {
            source: String::new(),
            id: id.to_owned(),
            kind: kind.to_owned(),
            name,
            year: text(self.release_info).or_else(|| text(self.year)),
            released: text(self.released).and_then(|date| day_of(&date)),
            runtime: text(self.runtime),
            rating: text(self.imdb_rating),
            rating_source: None,
            entries: Vec::new(),
            description: self.description.filter(|text| !text.trim().is_empty()),
            genres: clean(genres),
            directors: clean(self.director),
            writers: clean(self.writer),
            cast: clean(self.cast),
            countries: split_names(self.country.as_deref()),
            awards: self.awards.filter(|awards| !awards.trim().is_empty()),
            series_status: text(self.status),
            episodes,
            poster: self.poster,
            background: self.background,
            background_is_banner: false,
            logo: self.logo,
            // The addon protocol's meta carries one backdrop, not a gallery.
            images: Vec::new(),
            // The addon protocol's meta carries none of the open facts (a
            // source's own tagline, budget, networks); its trailers are read
            // when the addon names one, and it knows no recommendations.
            trailers: trailers_of(&self.trailers),
            extras: Vec::new(),
            similar: Vec::new(),
            recommended: Vec::new(),
        })
    }
}

/// The addon's trailers as the page opens them: a YouTube id becomes its page
/// and wide stills, an https address stands as it is, and anything else (an
/// insecure address, a foreign id) is no trailer this build will open.
fn trailers_of(trailers: &[MetaTrailer]) -> Vec<Trailer> {
    trailers
        .iter()
        .filter_map(|trailer| {
            let source = trailer.source.as_deref().map(str::trim).filter(|source| !source.is_empty())?;
            let kind = trailer.kind.as_deref().map(str::trim).unwrap_or_default().to_ascii_lowercase();
            let (url, stills) = if source.contains("://") {
                let url = Url::parse(source).ok()?;
                if url.scheme() != "https" {
                    return None;
                }
                (url.to_string(), Vec::new())
            } else {
                if !source.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
                    return None;
                }
                let stills = ["maxresdefault", "hq720", "mqdefault"]
                    .iter()
                    .map(|size| format!("https://i.ytimg.com/vi/{source}/{size}.jpg"))
                    .collect();
                (format!("https://www.youtube.com/watch?v={source}"), stills)
            };
            Some(Trailer { name: String::new(), kind, url, stills })
        })
        .collect()
}

/// The `videos` list as episodes, in season order. Season 0 holds the specials
/// and is left out, as is any entry without a season or an episode number.
fn episodes_of(videos: &[MetaVideo], series_id: &str) -> Vec<Episode> {
    let mut episodes: Vec<Episode> = videos
        .iter()
        .filter_map(|video| {
            let season = video.season.filter(|season| *season > 0)?;
            let number = video.number.or(video.episode).filter(|number| *number > 0)?;
            // An addon that omits the id still names the episode the standard
            // way, which is what the `stream` resource expects.
            let id = video.id.clone().filter(|id| !id.trim().is_empty()).unwrap_or_else(|| format!("{series_id}:{season}:{number}"));
            Some(Episode {
                id,
                season,
                number,
                name: video
                    .name
                    .clone()
                    .or_else(|| video.title.clone())
                    .map(|name| name.trim().to_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_default(),
                overview: video.overview.clone().or_else(|| video.description.clone()).filter(|overview| !overview.trim().is_empty()),
                thumbnail: video.thumbnail.clone().filter(|thumbnail| !thumbnail.trim().is_empty()),
                released: text(video.released.clone()).or_else(|| text(video.first_aired.clone())).and_then(|date| day_of(&date)),
                // Cinemeta rates an unreleased episode "0"; that is no rating.
                rating: text(video.rating.clone()).filter(|rating| rating.trim() != "0"),
            })
        })
        .collect();
    episodes.sort_by_key(|episode| (episode.season, episode.number));
    episodes
}

/// `1999-03-31T00:00:00.000Z` as `1999-03-31`; a date alone is unchanged.
fn day_of(text: &str) -> Option<String> {
    let day = text.split('T').next().unwrap_or(text).trim();
    (!day.is_empty()).then(|| day.to_owned())
}

/// A path segment's value: percent-encoded (not form-encoded: a space is
/// `%20`), so a search with spaces or an `&` cannot break the extras.
fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => encoded.push(char::from(byte)),
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

/// The names as the source lists them, without blanks.
fn clean(names: Vec<String>) -> Vec<String> {
    names.into_iter().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect()
}

/// `"United States, United Kingdom"` as two names.
fn split_names(list: Option<&str>) -> Vec<String> {
    list.map(|list| clean(list.split(',').map(str::to_owned).collect())).unwrap_or_default()
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stream {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, alias = "title")]
    pub description: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub info_hash: Option<String>,
    #[serde(default)]
    pub file_idx: Option<u16>,
    /// The torrent's trackers and DHT nodes, each with its prefix.
    #[serde(default, deserialize_with = "lenient_list")]
    pub sources: Vec<String>,
    #[serde(default)]
    pub behavior_hints: Value,
}

impl Stream {
    pub fn into_choice(self, addon: &str) -> StreamChoice {
        let text = self.description.clone().unwrap_or_default();
        let size_bytes = parse_size(&text);
        let seeders = parse_seeders(&text);
        StreamChoice {
            addon: addon.to_owned(),
            name: self.name,
            description: self.description,
            url: self.url,
            info_hash: self.info_hash,
            file_idx: self.file_idx,
            sources: self.sources,
            behavior_hints: self.behavior_hints,
            size_bytes,
            seeders,
        }
    }
}

/// What an addon answered for a stream request.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamAnswer {
    /// The addon serves this title; the list may be empty.
    Streams(Vec<StreamChoice>),
    /// The addon answered 404: it does not serve this title. That is not a
    /// fault, and it must not hide the streams of the other addons.
    NotServed,
}

pub struct AddonClient<'a> {
    http: &'a dyn Transport,
    base: Url,
    id: String,
}

impl<'a> AddonClient<'a> {
    /// `transport_url` is the addon's manifest URL (or its base).
    pub fn new(http: &'a dyn Transport, transport_url: &str) -> Result<Self> {
        let url = Url::parse(transport_url).with_context(|| "addon transport URL")?;
        Ok(Self { http, base: base_url(url)?, id: String::new() })
    }

    pub fn manifest(&mut self) -> Result<Manifest> {
        let body = self.http.get(&self.base.join("manifest.json")?)?;
        let manifest: Manifest = serde_json::from_slice(&body).context("addon manifest")?;
        self.id.clone_from(&manifest.id);
        Ok(manifest)
    }

    /// A page of a catalog, as the protocol describes it — the source decides
    /// which provider plays its titles and turns the previews into titles.
    /// Extras (`skip`, `search`, `genre`) go into the path, as Stremio's
    /// protocol has them —
    /// `catalog/{type}/{id}/skip=100&genre=Sci-Fi.json`; the query string is
    /// ignored by Cinemeta, and by the catalogs it redirects to.
    pub fn catalog(&self, kind: &str, id: &str, extra: &[(&str, &str)]) -> Result<Vec<MetaPreview>> {
        let body = self.http.get(&self.catalog_url(kind, id, extra)?)?;
        let value: Value = serde_json::from_slice(&body).context("addon catalog")?;
        let metas = value.get("metas").ok_or_else(|| anyhow!("addon catalog answered without metas"))?;
        let entries: Vec<Value> = serde_json::from_value(metas.clone()).context("addon catalog metas")?;
        Ok(decode_entries(entries, "catalog"))
    }

    /// The URL [`catalog`](Self::catalog) asks.
    pub fn catalog_url(&self, kind: &str, id: &str, extra: &[(&str, &str)]) -> Result<Url> {
        let pairs: Vec<String> = extra
            .iter()
            .filter(|(name, value)| !name.is_empty() && !value.is_empty())
            .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
            .collect();
        let path =
            if pairs.is_empty() { format!("catalog/{kind}/{id}.json") } else { format!("catalog/{kind}/{id}/{}.json", pairs.join("&")) };
        Ok(self.base.join(&path)?)
    }

    /// What the addon knows about one title, or `None` when it does not serve
    /// it (a 404). Any other answer is a fault: a body without `meta` is not
    /// the same as a title the addon does not have.
    pub fn details(&self, kind: &str, id: &str) -> Result<Option<TitleDetails>> {
        Ok(self.meta(kind, id)?.and_then(|meta| meta.into_details(id, kind)))
    }

    /// [`details`](Self::details) as the addon sent it, with the ids it knows
    /// the title and its episodes by.
    pub fn meta(&self, kind: &str, id: &str) -> Result<Option<MetaDetails>> {
        let body = match self.http.get(&self.base.join(&format!("meta/{kind}/{id}.json"))?) {
            Ok(body) => body,
            Err(error) if http_status(&error) == Some(404) => return Ok(None),
            Err(error) => return Err(error),
        };
        let value: Value = serde_json::from_slice(&body).context("addon meta")?;
        let Some(meta) = value.get("meta").filter(|meta| !meta.is_null()) else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_value(meta.clone()).context("addon meta object")?))
    }

    /// A missing `streams` list is an error; an empty list is a valid answer.
    /// A 404 is neither: it means the addon does not serve this title.
    pub fn stream(&self, kind: &str, id: &str) -> Result<StreamAnswer> {
        let body = match self.http.get(&self.base.join(&format!("stream/{kind}/{id}.json"))?) {
            Ok(body) => body,
            Err(error) if http_status(&error) == Some(404) => return Ok(StreamAnswer::NotServed),
            Err(error) => return Err(error),
        };
        let value: Value = serde_json::from_slice(&body).context("addon stream")?;
        let streams = value.get("streams").ok_or_else(|| anyhow!("addon stream answered without a streams list"))?;
        let entries: Vec<Value> = serde_json::from_value(streams.clone()).context("addon streams")?;
        let streams: Vec<Stream> = decode_entries(entries, "stream");
        Ok(StreamAnswer::Streams(streams.into_iter().map(|stream| stream.into_choice(&self.id)).collect()))
    }

    /// `scheme://host/…`: what a log line may name. The path is where the
    /// person's configuration, and possibly a debrid key, waits.
    pub fn host(&self) -> String {
        redacted(&self.base)
    }
}

/// Strips `manifest.json`, keeps a configured path, and leaves a trailing `/`
/// so `Url::join` replaces the last segment correctly.
fn base_url(mut url: Url) -> Result<Url> {
    let path = url.path().to_owned();
    if let Some(stripped) = path.strip_suffix("manifest.json") {
        url.set_path(stripped);
    }
    if !url.path().ends_with('/') {
        let mut path = url.path().to_owned();
        path.push('/');
        url.set_path(&path);
    }
    Ok(url)
}

fn text(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}

/// `💾 1.2 GB` or `1.2 GB`; the description format is addon-owned. A number
/// without a unit (`1080p`, a year) is no size.
fn parse_size(text: &str) -> Option<u64> {
    const UNITS: [(&str, f64); 8] =
        [("TB", 1e12), ("GB", 1e9), ("MB", 1e6), ("KB", 1e3), ("TiB", 1e12), ("GiB", 1e9), ("MiB", 1e6), ("KiB", 1e3)];
    let mut rest = text.split_once('💾').map_or(text, |(_, after)| after);
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let tail = &rest[start..];
        let len = tail.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(tail.len());
        let unit = tail[len..].trim_start();
        let bytes = UNITS.iter().find(|(name, _)| unit.starts_with(name)).map(|(_, bytes)| *bytes);
        if let (Ok(number), Some(bytes)) = (tail[..len].parse::<f64>(), bytes) {
            return Some((number * bytes) as u64);
        }
        rest = &tail[len..];
    }
    None
}

/// `👤 123`: stream addons commonly put the peers after the person glyph.
/// Without it nothing says which number they are.
fn parse_seeders(text: &str) -> Option<u32> {
    let (_, tail) = text.split_once('👤')?;
    let tail = tail.trim_start_matches(|c: char| !c.is_ascii_digit());
    let len = tail.find(|c: char| !c.is_ascii_digit()).unwrap_or(tail.len());
    tail[..len].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_watch_core::http::HttpStatus;

    #[test]
    fn a_configured_transport_keeps_its_path() {
        let base = base_url(Url::parse("https://streams.example.invalid/options=quality/sort=size/manifest.json").unwrap()).unwrap();
        assert_eq!(base.as_str(), "https://streams.example.invalid/options=quality/sort=size/");
    }

    #[test]
    fn a_bare_host_gets_a_trailing_slash() {
        let base = base_url(Url::parse("https://streams.example.invalid").unwrap()).unwrap();
        assert_eq!(base.as_str(), "https://streams.example.invalid/");
    }

    #[test]
    fn descriptions_yield_size_and_seeders() {
        assert_eq!(parse_size("Example Streams\n1080p\n👤 123 💾 1.5 GB"), Some(1_500_000_000));
        assert_eq!(parse_seeders("Example Streams\n1080p\n👤 123 💾 1.5 GB"), Some(123));
        assert_eq!(parse_size("no size"), None);
        assert_eq!(parse_size("Film 2026 1080p 2.5 GB"), Some(2_500_000_000), "the picture and the year are not the size");
        assert_eq!(parse_size("1080p"), None);
        assert_eq!(parse_seeders("1080p 2.5 GB"), None, "nothing says how many share it");
    }

    #[test]
    fn a_stream_keeps_the_trackers_the_addon_names() {
        let transport = Stub(Answer::Body(
            r#"{"streams":[{"infoHash":"dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c","sources":["tracker:udp://tracker.invalid:80"]},
                {"infoHash":"dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c","sources":null}]}"#,
        ));
        let StreamAnswer::Streams(streams) = client(&transport).stream("movie", "tt1").unwrap() else { panic!("streams") };
        assert_eq!(streams[0].sources, ["tracker:udp://tracker.invalid:80"]);
        assert!(streams[1].sources.is_empty(), "a null list is no list, not a lost stream");
    }

    #[test]
    fn catalog_extras_go_into_the_path_encoded() {
        let transport = Stub(Answer::Body(r#"{"metas":[]}"#));
        let mut client = AddonClient::new(&transport, "https://v3-cinemeta.strem.io/manifest.json").unwrap();
        client.id = "addon".into();
        let url = client.catalog_url("movie", "top", &[("skip", "100"), ("genre", "Sci-Fi")]).unwrap();
        assert_eq!(url.as_str(), "https://v3-cinemeta.strem.io/catalog/movie/top/skip=100&genre=Sci-Fi.json");
        let url = client.catalog_url("movie", "top", &[("search", "star wars")]).unwrap();
        assert_eq!(url.as_str(), "https://v3-cinemeta.strem.io/catalog/movie/top/search=star%20wars.json");
        let url = client.catalog_url("series", "top", &[("skip", "")]).unwrap();
        assert_eq!(url.as_str(), "https://v3-cinemeta.strem.io/catalog/series/top.json", "an empty extra is left out");
        assert!(client.catalog("movie", "top", &[("skip", "50")]).unwrap().is_empty());
    }

    #[test]
    fn a_catalogue_entry_spelling_the_list_genre_still_names_its_genres() {
        // Cinemeta sends both spellings, on different entries of the same
        // catalogue: the projection stores one list either way, and the screens
        // never read a source's field.
        let transport = Stub(Answer::Body(
            r#"{"metas":[{"id":"tt1","type":"movie","name":"A Film","genre":["Action","Sci-Fi"],"released":"2026-11-14T00:00:00.000Z","runtime":"173 min"}]}"#,
        ));
        let mut metas = client(&transport).catalog("movie", "top", &[]).unwrap();
        let title = metas.remove(0).into_title(&ProviderId::declared("stremio"));
        assert_eq!(title.genres, ["Action", "Sci-Fi"]);
        assert_eq!(title.released.as_deref(), Some("2026-11-14"), "the day it came out, not the stamp");
        assert_eq!(title.runtime.as_deref(), Some("173 min"));
        assert_eq!(title.release.as_deref(), Some("2026"), "a preview that names no year takes it from the day");
    }

    #[test]
    fn a_manifest_can_declare_streams_as_a_string_or_an_object() {
        let manifest: Manifest =
            serde_json::from_str(r#"{"id":"x","name":"X","resources":["catalog",{"name":"stream","types":["movie"]}],"types":["movie"]}"#)
                .unwrap();
        assert!(manifest.has_resource("catalog"));
        assert!(manifest.has_resource("stream"));
        assert!(!manifest.has_resource("meta"));
    }

    #[test]
    fn a_manifest_reads_null_lists_as_empty() {
        let manifest: Manifest =
            serde_json::from_str(r#"{"id":null,"name":null,"resources":null,"types":null,"catalogs":null,"idPrefixes":null}"#).unwrap();
        assert!(manifest.resources.is_empty());
        assert!(manifest.types.is_empty());
        assert!(manifest.catalogs.is_empty());
        assert!(manifest.id_prefixes.is_empty());
        assert!(!manifest.has_resource("stream"));
    }

    /// One fixed outcome for every GET, so a test names what the addon
    /// answered rather than which URL it asked.
    enum Answer {
        Body(&'static str),
        Status(u16),
        Fault,
    }

    struct Stub(Answer);

    impl Transport for Stub {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            match self.0 {
                Answer::Body(body) => Ok(body.as_bytes().to_vec()),
                Answer::Status(status) => Err(HttpStatus::new(url, status).into()),
                Answer::Fault => Err(anyhow!("connection reset by peer")),
            }
        }

        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            Err(anyhow!("unexpected POST"))
        }
    }

    fn client(transport: &Stub) -> AddonClient<'_> {
        let mut client = AddonClient::new(transport, "https://addon.example/debrid=key/manifest.json").unwrap();
        client.id = "addon".into();
        client
    }

    #[test]
    fn a_404_means_the_addon_does_not_serve_the_title() {
        let transport = Stub(Answer::Status(404));
        assert_eq!(client(&transport).stream("movie", "tt0133093").unwrap(), StreamAnswer::NotServed);
    }

    #[test]
    fn a_500_is_still_a_fault_with_its_status() {
        let transport = Stub(Answer::Status(500));
        let error = client(&transport).stream("movie", "tt0133093").unwrap_err();
        assert_eq!(http_status(&error), Some(500));
        assert!(!format!("{error:#}").contains("debrid=key"), "{error:#}");
    }

    #[test]
    fn a_connection_failure_is_a_fault() {
        let transport = Stub(Answer::Fault);
        assert!(client(&transport).stream("movie", "tt0133093").is_err());
    }

    #[test]
    fn a_body_without_a_streams_list_is_a_fault() {
        let transport = Stub(Answer::Body(r#"{"metas":[]}"#));
        let error = client(&transport).stream("movie", "tt0133093").unwrap_err();
        assert!(format!("{error:#}").contains("without a streams list"), "{error:#}");
    }

    #[test]
    fn a_body_with_streams_is_an_answer() {
        let transport =
            Stub(Answer::Body(r#"{"streams":[{"title":"1080p","infoHash":"dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c","fileIdx":0}]}"#));
        let StreamAnswer::Streams(streams) = client(&transport).stream("movie", "tt0133093").unwrap() else {
            panic!("a body with streams is a stream answer");
        };
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].addon, "addon");
        assert_eq!(streams[0].file_idx, Some(0));
    }

    fn details(transport: &Stub, kind: &str, id: &str) -> Option<TitleDetails> {
        client(transport).details(kind, id).unwrap()
    }

    #[test]
    fn a_movie_meta_becomes_the_pages_details() {
        let transport = Stub(Answer::Body(include_str!("../tests/fixtures/meta_movie.json")));
        let details = details(&transport, "movie", "tt0133093").expect("the fixture has a meta");
        assert_eq!(details.id, "tt0133093");
        assert_eq!(details.kind, "movie");
        assert_eq!(details.name, "The Matrix");
        assert_eq!(details.year.as_deref(), Some("1999"));
        assert_eq!(details.released.as_deref(), Some("1999-03-31"));
        assert_eq!(details.runtime.as_deref(), Some("136 min"));
        assert_eq!(details.rating.as_deref(), Some("8.7"));
        assert_eq!(details.genres, ["Action", "Sci-Fi"]);
        assert_eq!(details.directors, ["Lana Wachowski", "Lilly Wachowski"]);
        assert_eq!(details.writers.len(), 2);
        assert_eq!(details.cast.len(), 3);
        assert_eq!(details.countries, ["United States"]);
        assert!(details.awards.as_deref().is_some_and(|awards| awards.contains("Oscars")));
        assert_eq!(details.series_status, None);
        assert!(details.episodes.is_empty(), "a film has no episodes");
        assert_eq!(details.season_count(), 0);
    }

    #[test]
    fn a_series_lists_its_episodes_without_the_specials() {
        let transport = Stub(Answer::Body(include_str!("../tests/fixtures/meta_series.json")));
        let details = details(&transport, "series", "tt0944947").expect("the fixture has a meta");
        assert_eq!(details.year.as_deref(), Some("2011–2019"));
        assert_eq!(details.series_status.as_deref(), Some("Ended"));
        assert_eq!(details.countries, ["United States", "United Kingdom"]);
        assert!(details.directors.is_empty());
        // Season 0 (the specials) is out, and so is the entry with no number.
        assert_eq!(details.seasons(), [1, 2]);
        assert_eq!(details.episode_count(), 3);

        let first = &details.episodes[0];
        assert_eq!(first.id, "tt0944947:1:1");
        assert_eq!(first.season, 1);
        assert_eq!(first.number, 1);
        assert_eq!(first.code(), "S1E1");
        assert_eq!(first.name, "Winter Is Coming");
        assert!(first.overview.as_deref().is_some_and(|overview| overview.contains("Ned Stark")));
        assert_eq!(first.thumbnail.as_deref(), Some("https://episodes.metahub.space/tt0944947/1/1/w780.jpg"));
        assert_eq!(first.released.as_deref(), Some("2011-04-18"));
        assert_eq!(first.rating.as_deref(), Some("8.9"));
        // "0" is Cinemeta's way of saying it has no rating for the episode.
        assert_eq!(details.episodes[1].rating, None);
        assert_eq!(details.episodes_of(1).count(), 2);
    }

    #[test]
    fn an_episode_without_an_id_is_named_the_standard_way() {
        let transport = Stub(Answer::Body(include_str!("../tests/fixtures/meta_series.json")));
        let details = details(&transport, "series", "tt0944947").expect("the fixture has a meta");
        // The season 2 entry of the fixture carries no id: the standard video
        // id is what a stream addon expects.
        assert_eq!(details.episode_with_id("tt0944947:2:1").map(|episode| episode.name.as_str()), Some("The North Remembers"));
    }

    #[test]
    fn a_body_without_meta_is_not_an_answer() {
        let transport = Stub(Answer::Body(r#"{"meta":null}"#));
        assert_eq!(details(&transport, "movie", "tt1"), None);
        let transport = Stub(Answer::Body(r#"{"meta":{"id":"tt1","type":"movie"}}"#));
        assert_eq!(details(&transport, "movie", "tt1"), None, "a meta without a name says nothing");
    }

    #[test]
    fn one_unreadable_stream_does_not_cost_the_others() {
        let transport = Stub(Answer::Body(r#"{"streams":[{"title":"bad","fileIdx":"first"},7,{"title":"good","fileIdx":0}]}"#));
        let StreamAnswer::Streams(streams) = client(&transport).stream("movie", "tt1").unwrap() else {
            panic!("a list is a stream answer");
        };
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].description.as_deref(), Some("good"));
        let transport = Stub(Answer::Body(r#"{"streams":"none"}"#));
        assert!(client(&transport).stream("movie", "tt1").is_err(), "not a list at all is still a fault");
    }

    #[test]
    fn one_unreadable_catalogue_entry_does_not_cost_the_page() {
        let transport = Stub(Answer::Body(r#"{"metas":[{"name":"no id"},null,{"id":"tt1","genres":null}]}"#));
        let metas = client(&transport).catalog("movie", "top", &[]).unwrap();
        assert_eq!(metas.len(), 1);
        assert_eq!(metas[0].id, "tt1");
        let transport = Stub(Answer::Body(r#"{"metas":{}}"#));
        assert!(client(&transport).catalog("movie", "top", &[]).is_err());
    }

    #[test]
    fn one_unreadable_entry_does_not_cost_a_manifest_or_a_meta() {
        let manifest: Manifest = serde_json::from_str(r#"{"types":["movie",3],"catalogs":["odd",{"type":"movie","id":"top"}]}"#).unwrap();
        assert_eq!(manifest.types, ["movie"]);
        assert_eq!(manifest.catalogs.len(), 1);
        let body = r#"{"meta":{"name":"A Show","videos":[{"season":"one"},{"season":1,"number":1}],"trailers":[5]}}"#;
        let details = details(&Stub(Answer::Body(body)), "series", "tt1").expect("the meta answers");
        assert_eq!(details.episodes.len(), 1);
        assert!(details.trailers.is_empty());
    }

    #[test]
    fn a_404_on_meta_means_the_addon_does_not_know_the_title() {
        let transport = Stub(Answer::Status(404));
        assert_eq!(details(&transport, "movie", "tt1"), None);
    }

    #[test]
    fn a_500_on_meta_is_a_fault_with_its_status() {
        let transport = Stub(Answer::Status(500));
        let error = client(&transport).details("movie", "tt1").unwrap_err();
        assert_eq!(http_status(&error), Some(500));
    }

    #[test]
    fn the_meta_trailers_become_youtube_pages_and_https_addresses() {
        let body = r#"{"meta":{"id":"kitsu:12","type":"series","name":"One Piece","trailers":[
            {"source":"CmTeYj2FmRc","type":"Trailer"},
            {"source":"https://example.invalid/clip.mp4","type":"Teaser"},
            {"source":"http://example.invalid/insecure.mp4","type":"Clip"},
            {"source":"bad id!","type":"Trailer"},
            {"source":"","type":"Trailer"}
        ]}}"#;
        let transport = Stub(Answer::Body(body));
        let details = details(&transport, "series", "kitsu:12").expect("the meta answers");
        assert_eq!(details.trailers.len(), 2, "the insecure address and the two empty/bad ids are left out");
        let first = &details.trailers[0];
        assert_eq!(first.url, "https://www.youtube.com/watch?v=CmTeYj2FmRc");
        assert_eq!(first.kind, "trailer");
        assert_eq!(first.stills.len(), 3);
        assert!(first.stills[0].ends_with("/maxresdefault.jpg"));
        let second = &details.trailers[1];
        assert_eq!(second.url, "https://example.invalid/clip.mp4");
        assert_eq!(second.kind, "teaser");
        assert!(second.stills.is_empty());
    }
}
