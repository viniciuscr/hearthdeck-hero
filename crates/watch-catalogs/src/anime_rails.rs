//! The anime rails the first page can show: saved queries of the anime catalogues,
//! each a switch in Settings → Watch → Home.

use anyhow::Result;
use heronite_watch_core::catalog::{CatalogCtx, CatalogRequest, CatalogSort, TYPE_FILTER, TYPE_MOVIE};
use heronite_watch_core::collections::{CollectionDescriptor, CollectionSourceDescriptor, WatchCollectionSource};

/// One rail: its id within the source, its name, its order and its filter.
type Rail = (&'static str, &'static str, CatalogSort, Option<(&'static str, &'static str)>);

/// One source's rails, answered by its `catalog`.
pub struct AnimeRails {
    descriptor: CollectionSourceDescriptor,
    catalog: &'static str,
    rails: &'static [Rail],
}

pub static ANILIST: AnimeRails = AnimeRails {
    descriptor: CollectionSourceDescriptor { id: "anilist", name: "AniList" },
    catalog: heronite_watch_anilist::catalog::CATALOG,
    rails: &[
        ("trending:anime", "Anime \u{b7} Trending", CatalogSort::Trending, None),
        ("season:anime", "Anime \u{b7} This season", CatalogSort::Popular, Some(("season", heronite_watch_anilist::catalog::THIS_SEASON))),
        ("popular:anime", "Anime \u{b7} Popular", CatalogSort::Popular, None),
        ("top-rated:anime", "Anime \u{b7} Top rated", CatalogSort::Rating, None),
        ("popular:anime-movie", "Anime movies \u{b7} Popular", CatalogSort::Popular, Some((TYPE_FILTER, TYPE_MOVIE))),
    ],
};

pub static KITSU: AnimeRails = AnimeRails {
    descriptor: CollectionSourceDescriptor { id: "kitsu", name: "Kitsu" },
    catalog: crate::kitsu::CATALOG,
    rails: &[
        ("trending:anime", "Anime \u{b7} Trending", CatalogSort::Trending, None),
        ("airing:anime", "Anime \u{b7} Airing", CatalogSort::Airing, None),
        ("popular:anime", "Anime \u{b7} Popular", CatalogSort::Popular, None),
        ("top-rated:anime", "Anime \u{b7} Top rated", CatalogSort::Rating, None),
    ],
};

pub static SIMKL: AnimeRails = AnimeRails {
    descriptor: CollectionSourceDescriptor { id: "simkl", name: "Simkl" },
    catalog: heronite_watch_simkl::catalog::AIRING_ANIME,
    rails: &[
        ("trending:anime", "Anime \u{b7} Trending", CatalogSort::Trending, None),
        ("airing:anime", "Anime \u{b7} Airing", CatalogSort::Airing, None),
    ],
};

impl WatchCollectionSource for AnimeRails {
    fn descriptor(&self) -> &CollectionSourceDescriptor {
        &self.descriptor
    }

    fn collections(&self, _: &CatalogCtx<'_>) -> Result<Vec<CollectionDescriptor>> {
        let rail = |(id, name, sort, filter): &Rail| CollectionDescriptor {
            id: format!("{}:{id}", self.descriptor.id),
            name: (*name).to_owned(),
            kind: "anime".to_owned(),
            rule: CatalogRequest {
                catalog: self.catalog.to_owned(),
                sort: *sort,
                filters: filter.iter().map(|(id, value)| ((*id).to_owned(), (*value).to_owned())).collect(),
                ..CatalogRequest::first("anime")
            },
        };
        Ok(self.rails.iter().map(rail).collect())
    }
}
