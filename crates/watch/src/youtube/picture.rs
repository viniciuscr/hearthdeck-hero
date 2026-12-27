//! Where a video's picture is. An account's answer names one address, and that one can
//! stop working (a stream's own picture goes when the stream ends), while the sizes
//! YouTube makes of every video stay where they are: those are asked for when it does.

use super::Video;

/// The sizes YouTube makes, the best first. Not every video has the first two; every
/// one has the last. The wide ones only: `sddefault` and `hqdefault` have black bars.
const SIZES: [&str; 3] = ["maxresdefault", "hq720", "mqdefault"];

fn at(id: &str, size: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/{size}.jpg")
}

/// The address to ask for a video's picture first.
pub fn picture(video: &Video) -> String {
    if video.picture.is_empty() {
        at(&video.id, SIZES[0])
    } else {
        video.picture.clone()
    }
}

/// The video a YouTube picture is of.
fn video_of(url: &str) -> Option<&str> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    if host != "ytimg.com" && !host.ends_with(".ytimg.com") {
        return None;
    }
    let id = path.strip_prefix("vi/").or_else(|| path.strip_prefix("vi_webp/"))?.split('/').next()?;
    (!id.is_empty()).then_some(id)
}

/// The other addresses of the picture at `url`, in the order to try them. None for a
/// picture that is not YouTube's.
pub fn other_pictures(url: &str) -> Vec<String> {
    let Some(id) = video_of(url) else { return Vec::new() };
    SIZES.iter().map(|size| at(id, size)).filter(|other| other != url).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_is_gone_has_others_to_try() {
        let others = other_pictures("https://i9.ytimg.com/vi/abc_-1/maxresdefault_live.jpg?sqp=x");
        assert_eq!(others[0], "https://i.ytimg.com/vi/abc_-1/maxresdefault.jpg");
        assert_eq!(others.len(), SIZES.len());
        assert_eq!(other_pictures("https://i.ytimg.com/vi/abc/mqdefault.jpg").len(), SIZES.len() - 1, "never the same one twice");
        assert_eq!(other_pictures("https://i.ytimg.com/vi_webp/abc/hqdefault.webp").len(), SIZES.len());
        for not in ["https://img.invalid/vi/abc/a.jpg", "https://notytimg.com/vi/abc/a.jpg", "https://i.ytimg.com/an/abc.jpg", ""] {
            assert!(other_pictures(not).is_empty(), "{not}");
        }
    }
}
