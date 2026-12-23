//! The Shelf tab's provider rails, as the app names them.
//!
//! A source declares a rail's name in its own English (`Films · Top rated`);
//! the header is drawn in the person's language instead. A rule says what it is
//! — the kind it answers and the order it asks — so that is what names it, and a
//! rule that is more than that (a filter, a search) keeps the source's words.

use heronite_i18n::tr;
use heronite_watch::catalog::{CatalogRequest, CatalogSort};
use heronite_watch::collections::CollectionDescriptor;

/// What the first page calls the rail: its title, and for an anime one its source
/// too, since several have the same orders.
pub fn header(descriptor: &CollectionDescriptor) -> String {
    let source = descriptor.id.split(':').next().unwrap_or_default();
    match descriptor.kind.as_str() {
        "anime" => format!("{} · {}", title(descriptor), heronite_watch::collections::source_name(source)),
        _ => title(descriptor),
    }
}

/// An anime rail's order, or the season it is about; `None` for a filter the app
/// does not know.
fn anime_title(rule: &CatalogRequest) -> Option<String> {
    let mut kind = tr!("Anime");
    let mut season = false;
    for (id, value) in &rule.filters {
        match (id.as_str(), value.as_str()) {
            ("type", "Movie") => kind = tr!("Anime movies"),
            ("season", "This season") => season = true,
            _ => return None,
        }
    }
    let order = if season { tr!("This season").to_string() } else { order(rule.sort) };
    Some(format!("{kind} · {order}"))
}

/// What the rail is called beside its source's name.
pub fn title(descriptor: &CollectionDescriptor) -> String {
    if descriptor.kind == "anime" && descriptor.rule.search.is_none() {
        return anime_title(&descriptor.rule).unwrap_or_else(|| descriptor.name.clone());
    }
    let kind = match descriptor.kind.as_str() {
        "movie" => tr!("Movies"),
        "series" => tr!("Series"),
        _ => return descriptor.name.clone(),
    };
    // The account's own suggestions: a rule with no order to name, so the screen
    // says what it is instead of the sort it happens to carry.
    if descriptor.rule.catalog == "recommended" {
        return format!("{kind} · {}", tr!("Recommended for you"));
    }
    if descriptor.rule.search.is_some() || !descriptor.rule.filters.is_empty() {
        return descriptor.name.clone();
    }
    format!("{kind} · {}", order(descriptor.rule.sort))
}

fn order(sort: CatalogSort) -> String {
    match sort {
        CatalogSort::Popular => tr!("Popular"),
        CatalogSort::Rating => tr!("Top rated"),
        CatalogSort::Newest => tr!("Newest"),
        CatalogSort::Title => tr!("Title"),
        CatalogSort::Trending => tr!("Trending"),
        CatalogSort::Airing => tr!("Airing"),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rail(name: &str, kind: &str, sort: CatalogSort) -> CollectionDescriptor {
        CollectionDescriptor {
            id: format!("test:{kind}"),
            name: name.to_owned(),
            kind: kind.to_owned(),
            rule: CatalogRequest { sort, ..CatalogRequest::first(kind) },
        }
    }

    #[test]
    fn a_rule_is_named_after_the_kind_and_the_order() {
        let named = |kind: &str, order: &str| format!("{kind} · {order}");
        assert_eq!(title(&rail("Films · Top rated", "movie", CatalogSort::Rating)), named(tr!("Movies"), tr!("Top rated")));
        assert_eq!(title(&rail("Series · Popular", "series", CatalogSort::Popular)), named(tr!("Series"), tr!("Popular")));
        assert_eq!(title(&rail("Films · Newest", "movie", CatalogSort::Newest)), named(tr!("Movies"), tr!("Newest")));
    }

    #[test]
    fn an_account_rail_is_named_for_what_it_is() {
        let mut recommended = rail("Films · Recommended for you", "movie", CatalogSort::Popular);
        recommended.rule.catalog = "recommended".to_owned();
        assert_eq!(title(&recommended), format!("{} · {}", tr!("Movies"), tr!("Recommended for you")));
        let mut series = rail("Series · Recommended for you", "series", CatalogSort::Popular);
        series.rule.catalog = "recommended".to_owned();
        assert_eq!(title(&series), format!("{} · {}", tr!("Series"), tr!("Recommended for you")));
    }

    #[test]
    fn an_anime_rail_is_named_by_its_order_or_season_and_its_source() {
        let mut anime = rail("Anime · Trending", "anime", CatalogSort::Trending);
        anime.id = "anilist:trending:anime".to_owned();
        assert_eq!(title(&anime), format!("{} · {}", tr!("Anime"), tr!("Trending")));
        assert_eq!(header(&anime), format!("{} · {} · AniList", tr!("Anime"), tr!("Trending")));
        anime.rule.filters = vec![("season".to_owned(), "This season".to_owned())];
        assert_eq!(title(&anime), format!("{} · {}", tr!("Anime"), tr!("This season")));
        anime.rule.filters = vec![("type".to_owned(), "Movie".to_owned())];
        assert_eq!(title(&anime), format!("{} · {}", tr!("Anime movies"), tr!("Trending")));
        anime.rule.filters = vec![("genre".to_owned(), "Action".to_owned())];
        assert_eq!(title(&anime), "Anime · Trending", "a filter is the source's to name");
    }

    #[test]
    fn a_rule_the_app_cannot_name_keeps_the_sources_words() {
        let mut filtered = rail("Films · Sci-Fi", "movie", CatalogSort::Popular);
        filtered.rule.filters = vec![("genre".to_owned(), "Science Fiction".to_owned())];
        assert_eq!(title(&filtered), "Films · Sci-Fi", "a filter is the source's to name");

        let mut searched = rail("Films · In cinemas", "movie", CatalogSort::Newest);
        searched.rule.search = Some("matrix".to_owned());
        assert_eq!(title(&searched), "Films · In cinemas");

        assert_eq!(title(&rail("Books · Top rated", "book", CatalogSort::Rating)), "Books · Top rated");
    }
}
