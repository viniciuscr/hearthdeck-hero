//! Which of a title's streams Play starts: the order the picker lists them in.
//!
//! A source that has nobody to send it goes last; the one that last worked for
//! the title goes first; then a filmed-off-a-screen copy goes under the others, a
//! direct link over a torrent, and the picture closest to the one the person
//! asked for. What is equal keeps the order it came in (the provider's: most
//! peers first).

use serde_json::Value;

use crate::types::StreamChoice;

/// What is known about the person's choice of a source.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taste {
    /// The picture asked for, in lines; `0` is the best there is.
    pub lines: u32,
    /// What last played this title.
    pub last: Option<Trait>,
}

/// What makes two streams of a title, or of two of its episodes, the same kind
/// of source.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trait {
    pub addon: String,
    pub lines: Option<u32>,
    pub direct: bool,
}

impl Trait {
    pub fn of(stream: &StreamChoice) -> Self {
        Self { addon: stream.addon.clone(), lines: lines(stream), direct: is_direct(stream) }
    }
}

/// Orders `streams`, best first.
pub fn order(streams: &mut [StreamChoice], taste: &Taste) {
    streams.sort_by_cached_key(|stream| {
        let known = Trait::of(stream);
        let distance = distance(known.lines, taste.lines);
        (abandoned(stream), taste.last.as_ref() != Some(&known), off_a_screen(stream), !known.direct, distance)
    });
}

/// A link the player opens by itself: no peers to find, no service to start.
fn is_direct(stream: &StreamChoice) -> bool {
    stream.url.is_some()
}

/// A torrent whose addon counted nobody sharing it.
fn abandoned(stream: &StreamChoice) -> bool {
    !is_direct(stream) && stream.seeders == Some(0)
}

/// How far a picture is from the one asked for. Less is nearer than more: a
/// smaller file plays anywhere, a larger one may not. An unnamed picture stands
/// between the named good ones and the poor ones.
fn distance(lines: Option<u32>, asked: u32) -> u32 {
    const UNNAMED: u32 = 600;
    const OVER: u32 = 10_000;
    let lines = lines.unwrap_or(UNNAMED);
    match asked {
        0 => OVER.saturating_sub(lines),
        _ if lines <= asked => asked - lines,
        _ => OVER + (lines - asked),
    }
}

/// The picture's height, as the addon's text or the file's name says it.
pub fn lines(stream: &StreamChoice) -> Option<u32> {
    words(stream).iter().find_map(|word| match word.as_str() {
        "2160p" | "4k" | "uhd" => Some(2160),
        "1440p" | "2k" => Some(1440),
        "1080p" | "1080i" | "fhd" => Some(1080),
        "720p" => Some(720),
        "576p" => Some(576),
        "480p" => Some(480),
        "360p" => Some(360),
        _ => None,
    })
}

fn off_a_screen(stream: &StreamChoice) -> bool {
    words(stream).iter().any(|word| matches!(word.as_str(), "cam" | "hdcam" | "camrip" | "hdts" | "tsrip" | "telesync" | "telecine"))
}

fn words(stream: &StreamChoice) -> Vec<String> {
    let file = stream.behavior_hints.get("filename").and_then(Value::as_str);
    [stream.name.as_deref(), stream.description.as_deref(), file]
        .into_iter()
        .flatten()
        .flat_map(|text| text.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(text: &str) -> StreamChoice {
        StreamChoice { addon: "Example Streams".into(), description: Some(text.into()), ..Default::default() }
    }

    fn torrent(text: &str, seeders: u32) -> StreamChoice {
        StreamChoice { info_hash: Some("a".repeat(40)), seeders: Some(seeders), ..stream(text) }
    }

    fn direct(text: &str) -> StreamChoice {
        StreamChoice { url: Some("https://files.example.invalid/1".into()), ..stream(text) }
    }

    fn ordered(mut streams: Vec<StreamChoice>, taste: &Taste) -> Vec<String> {
        order(&mut streams, taste);
        streams.into_iter().filter_map(|stream| stream.description).collect()
    }

    fn at(lines: u32) -> Taste {
        Taste { lines, last: None }
    }

    #[test]
    fn a_direct_link_comes_before_any_torrent_and_a_dead_torrent_last() {
        let streams = vec![torrent("1080p dead", 0), torrent("1080p", 900), direct("720p link")];
        assert_eq!(ordered(streams, &at(1080)), ["720p link", "1080p", "1080p dead"]);
    }

    #[test]
    fn the_picture_asked_for_then_the_smaller_ones_then_the_larger() {
        let streams = || vec![torrent("2160p", 9), torrent("480p", 8), torrent("some file", 7), torrent("720p", 6), torrent("1080p", 5)];
        assert_eq!(ordered(streams(), &at(1080)), ["1080p", "720p", "some file", "480p", "2160p"]);
        assert_eq!(ordered(streams(), &at(720)), ["720p", "some file", "480p", "1080p", "2160p"]);
        assert_eq!(ordered(streams(), &at(0)), ["2160p", "1080p", "720p", "some file", "480p"], "the best there is");
    }

    #[test]
    fn equal_ones_keep_their_order() {
        let streams = vec![torrent("1080p a", 50), torrent("1080p b", 40)];
        assert_eq!(ordered(streams, &at(1080)), ["1080p a", "1080p b"]);
    }

    #[test]
    fn what_last_worked_comes_first_while_it_can_play() {
        let last = Some(Trait::of(&torrent("720p", 3)));
        let streams = vec![direct("1080p link"), torrent("720p", 3)];
        assert_eq!(ordered(streams, &Taste { lines: 1080, last: last.clone() }), ["720p", "1080p link"]);
        let streams = vec![torrent("720p", 0), direct("1080p link")];
        assert_eq!(ordered(streams, &Taste { lines: 1080, last }), ["1080p link", "720p"], "nobody shares it any more");
    }

    #[test]
    fn a_copy_filmed_off_a_screen_goes_under_the_others() {
        let streams = vec![torrent("Film.2026.HDCAM.1080p", 900), torrent("Film.2026.720p", 10)];
        assert_eq!(ordered(streams, &at(1080)), ["Film.2026.720p", "Film.2026.HDCAM.1080p"]);
    }

    #[test]
    fn the_picture_is_read_from_the_text_or_the_files_name() {
        assert_eq!(lines(&stream("Example\n4K HDR")), Some(2160));
        assert_eq!(lines(&stream("nothing said")), None);
        let named = StreamChoice { behavior_hints: serde_json::json!({ "filename": "Film.720p.mkv" }), ..stream("a file") };
        assert_eq!(lines(&named), Some(720));
    }
}
