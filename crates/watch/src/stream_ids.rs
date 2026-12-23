//! Every id an anime's streams can be asked by.
//!
//! The Anime tab keys a title by its AniList id and an episode by its Kitsu one,
//! but a stream addon answers only for the ids it knows: some take `kitsu:`, many
//! take IMDb ids alone, and few take `anilist:`. Anime Kitsu names all three, so
//! one request to it turns the page's id into the ones to ask by. Without its
//! answer the page's own id is asked alone.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use heronite_watch_core::http::Transport;
use heronite_watch_core::tracker::AnimeIds;
use heronite_watch_metadata::kitsu::{Kitsu, StreamIds};

/// The last title looked up, by its kind and id: a person going through a show's
/// episodes asks for the same list each time.
type Memo = Option<(String, Arc<StreamIds>)>;
static LAST: Mutex<Memo> = Mutex::new(None);

/// The ids to ask `id`'s streams by, its own first.
pub(crate) fn of(http: &dyn Transport, kind: &str, id: &str) -> Vec<String> {
    of_in(&LAST, http, kind, id)
}

fn of_in(memo: &Mutex<Memo>, http: &dyn Transport, kind: &str, id: &str) -> Vec<String> {
    let mut ids = vec![id.to_owned()];
    // An episode (`kitsu:12:5`) is looked up by its show, a film by itself.
    let title = match kind {
        "movie" => id,
        _ => id.rsplit_once(':').map_or("", |(title, _)| title),
    };
    if AnimeIds::of_id(title).is_none() {
        return ids;
    }
    match known(memo, http, kind, title) {
        Ok(known) if kind == "movie" => ids.extend(known.title.iter().filter(|other| *other != id).cloned()),
        Ok(known) => ids.extend(known.episodes.get(id).cloned()),
        Err(error) => log::warn!("watch streams: the other ids of {title}: {error:#}"),
    }
    ids
}

fn known(memo: &Mutex<Memo>, http: &dyn Transport, kind: &str, title: &str) -> Result<Arc<StreamIds>> {
    let key = format!("{kind}:{title}");
    let last = || memo.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, ids)) = last().as_ref().filter(|(of, _)| *of == key) {
        return Ok(ids.clone());
    }
    let ids = Arc::new(Kitsu::builtin().stream_ids(http, kind, title)?);
    *last() = Some((key, ids.clone()));
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use serde_json::Value;
    use url::Url;

    /// Anime Kitsu with one film and one show, or down.
    struct Fake {
        up: bool,
        asked: Mutex<usize>,
    }

    impl Transport for Fake {
        fn get(&self, url: &Url) -> Result<Vec<u8>> {
            *self.asked.lock().unwrap() += 1;
            if !self.up {
                bail!("down");
            }
            Ok(match url.path() {
                "/meta/movie/anilist:114129.json" => br#"{"meta":{"id":"kitsu:43683","name":"A Film","imdb_id":"tt10766468"}}"#.to_vec(),
                "/meta/series/kitsu:41982.json" => br#"{"meta":{"id":"kitsu:41982","name":"A Show","imdb_id":"tt2560140","videos":[
                    {"id":"kitsu:41982:1","season":1,"episode":1,"imdb_id":"tt2560140","imdbSeason":3,"imdbEpisode":13},
                    {"id":"kitsu:41982:2","season":1,"episode":2}]}}"#
                    .to_vec(),
                other => bail!("unexpected {other}"),
            })
        }
        fn post_json(&self, _: &Url, _: &Value) -> Result<Vec<u8>> {
            bail!("unexpected POST")
        }
    }

    fn fake(up: bool) -> (Fake, Mutex<Memo>) {
        (Fake { up, asked: Mutex::new(0) }, Mutex::new(None))
    }

    #[test]
    fn a_film_keyed_by_anilist_is_asked_by_kitsu_and_imdb_too() {
        let (http, memo) = fake(true);
        assert_eq!(of_in(&memo, &http, "movie", "anilist:114129"), ["anilist:114129", "kitsu:43683", "tt10766468"]);
    }

    #[test]
    fn an_episode_is_asked_by_its_imdb_season_and_number_with_one_lookup_a_show() {
        let (http, memo) = fake(true);
        assert_eq!(of_in(&memo, &http, "series", "kitsu:41982:1"), ["kitsu:41982:1", "tt2560140:3:13"]);
        assert_eq!(of_in(&memo, &http, "series", "kitsu:41982:2"), ["kitsu:41982:2"], "one IMDb does not number");
        assert_eq!(*http.asked.lock().unwrap(), 1);
    }

    #[test]
    fn an_imdb_title_costs_no_lookup_and_a_failed_one_keeps_the_own_id() {
        let (http, memo) = fake(false);
        assert_eq!(of_in(&memo, &http, "movie", "tt0133093"), ["tt0133093"]);
        assert_eq!(of_in(&memo, &http, "series", "tt0944947:1:1"), ["tt0944947:1:1"]);
        assert_eq!(*http.asked.lock().unwrap(), 0);
        assert_eq!(of_in(&memo, &http, "movie", "anilist:114129"), ["anilist:114129"]);
        assert!(memo.lock().unwrap().is_none(), "a failure is asked again next time");
    }
}
