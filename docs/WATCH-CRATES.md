# Watch crates — package layout and provider contract

Status: accepted plan. `docs/WATCH.md` owns the feature's behaviour; this
document owns how it is packaged so more than one provider can exist.

## Why more than one crate

Watch began as one crate for one provider. It now holds three layers at once:
the Stremio addon protocol, the Stremio provider (account, datastore, Cinemeta,
the local service) and the app-facing playback and Collection projection.
Adding YouTube, OpenTV or anything later inside it repeats every seam.

Two things stay provider-neutral and must be reusable: the addon protocol (those
providers are Stremio-compatible addons) and the mpv player. One thing must stay
independent of every provider: the local state and the Collection projection.

## Crates

```
app
└── heronite-watch              composition root: registry, space availability,
    │                           browse → Collection, playback orchestration
    ├── heronite-watch-stremio  the Stremio provider
    │   └── heronite-watch-addon
    │       └── heronite-watch-core
    ├── heronite-watch-metadata the metadata sources: TMDB, Cinemeta, Simkl,
    │   │                       Anime Kitsu, AniList
    │   ├── heronite-watch-tmdb   TMDB's own ids and records
    │   ├── heronite-watch-simkl  Simkl's catalog records
    │   ├── heronite-watch-anilist AniList's records
    │   └── heronite-watch-addon  Cinemeta's and Anime Kitsu's meta resource
    │       └── heronite-watch-core
    ├── heronite-watch-catalogs what there is to browse: the sources, in order
    │   ├── heronite-watch-tmdb   TMDB discover
    │   ├── heronite-watch-simkl  Simkl's free airing calendar
    │   ├── heronite-watch-anilist AniList's anime catalogue
    │   └── heronite-watch-addon  Cinemeta's and Anime Kitsu's catalogs
    │       └── heronite-watch-core
    ├── heronite-watch-simkl    Simkl: the client id, the device/PIN flow and
    │   │                       the tracker that sends the history
    │   └── heronite-watch-core
    ├── heronite-watch-anilist  AniList: catalogue, metadata, tracker, sign-in
    ├── heronite-watch-mal      MyAnimeList: PKCE sign-in and the tracker
    ├── heronite-watch-youtube  YouTube: device sign-in, subscriptions, newest videos
    │   └── heronite-watch-animeids  one anime's ids (ARM), the anime list
    │       └── heronite-watch-core
    ├── heronite-watch-state    local files + Collection projection
    ├── heronite-watch-stats    the recap's numbers (sessions in, buckets out)
    ├── heronite-watch-player   mpv
    └── heronite-watch-core     domain types and ports
```

| Crate | Responsibility | May depend on | Must not |
|---|---|---|---|
| `heronite-watch` | provider registry (and the accounts registry), `available()`, browse → synthetic `Library`, the single post-session progress write, TMDB's, Simkl's, AniList's and MyAnimeList's sign-ins (the loopback listener the browser comes back to), the person's own stream addon URLs, hiding anime from Movies and Series, the trackers' outbox orchestration, the app's import surface | `heronite-watch-{core,state,player,stremio,tmdb,simkl,anilist,mal,animeids,catalogs,metadata}`, `heronite-data` | GPUI, provider protocol code, file formats of its own |
| `heronite-watch-core` | `Title` (the item), `StreamChoice`, `MovieProgress`, `PosterShape`, `AuthKey`, `WatchProvider`, `WatchCatalogSource`, `Ctx`, `CatalogCtx`, `Transport`, `Credentials`, `Throttle`, `finished` | serde, serde_json, anyhow, url, chrono, ureq | `heronite-*`, files, processes, provider names |
| `heronite-watch-addon` | Stremio addon protocol: manifest, catalog, meta, stream, `AddonClient`, size and seeders parsing | `heronite-watch-core` | account, datastore, endpoints, Cinemeta constants |
| `heronite-watch-player` | mpv discovery, argument construction, IPC supervision, `PlaybackOutcome`, stream-origin policy | `heronite-data` (`proc`), url, serde_json, anyhow | protocol or provider types |
| `heronite-watch-state` | `store` (movies, per-provider credentials), `sessions` (`watch-sessions.json`, one record per playback), `tracking` (the tracker outbox) and `collection` (the Heroic-format projection) | `heronite-watch-core`, `heronite-data` | network, providers, GPUI |
| `heronite-watch-metadata` | the metadata sources: `WatchMetadataSource`, the ordered registry, and TMDB + Cinemeta + Simkl + Anime Kitsu + AniList | `heronite-watch-{core,addon,tmdb,simkl,anilist}` | media providers, accounts, playback, files, GPUI |
| `heronite-watch-stremio` | endpoints, link code, `addonCollectionGet`, datastore and merge, streaming server, `impl WatchProvider` | `heronite-watch-{core,addon}` | files, processes, `heronite-data`, catalogs |
| `heronite-watch-catalogs` | the catalog sources' registry (`sources`, `enabled`, `find`), Cinemeta's catalogue and the Anime Kitsu addon's | `heronite-watch-{core,addon,tmdb,simkl,anilist}` | media providers, accounts, playback, GPUI |
| `heronite-watch-stats` | the recap's numbers: sessions in, days/titles/totals out, over a week, month, year or everything (pure, no files, no GPUI) | `heronite-watch-state` (the session record), chrono | the app's screens, network, providers |
| `heronite-watch-tmdb` | TMDB discover, genres and external ids as a catalog source; the key from the credential store; the sign-in (request token → session, no password) | `heronite-watch-core` | accounts, playback, files, GPUI |
| `heronite-watch-simkl` | the client id from the build or the credential store; the AUTH V2 device/PIN flow (device code → poll → tokens); the tokens' shape; the tracker (`/sync/history`, its removal, `/scrobble/stop`); the metadata source (`/redirect`, movie/tv/anime records, episodes); the catalog source (the free `data.simkl.in` airing calendar — no token, no quota) | `heronite-watch-core` | media providers, accounts of its own, playback, files, GPUI |
| `heronite-watch-anilist` | AniList's GraphQL behind a 2 s throttle (30 requests a minute): the anime catalogue source (trending, popular, top rated, this season), the metadata source for anime ids (synopsis, studio, score, runtime, trailer, recommendations as Community and relations as Similar), the tracker (`SaveMediaListEntry`, never lowering progress), the implicit-grant helpers (`authorize_url`, `token_from`, `viewer`) | `heronite-watch-{core,animeids}` | media providers, stream sources, files, GPUI |
| `heronite-watch-mal` | MyAnimeList v2: PKCE (`plain`) sign-in helpers with refresh, the client id from the build or a file, the tracker (`my_list_status`) | `heronite-watch-{core,animeids}` | catalogues, media providers, files, GPUI |
| `heronite-watch-youtube` | Google's device sign-in with refresh (read-only scope, the machine's own client from `google-client.json`, never the build's), the account's subscriptions and each channel's newest videos without its Shorts | `heronite-watch-core` | catalogues, playback |
| `heronite-watch-animeids` | one anime's ids across the databases through ARM (`resolve`), and the daily list of IMDb/TMDB ids that are anime, with each anime's AniList id by its other ids (`list`, from Fribb's anime-lists, fetched at runtime, never bundled) | `heronite-watch-core` | providers, accounts, GPUI |

A provider crate takes everything it needs from `Ctx`; it never opens a file or
spawns a process. That is what keeps a provider testable on fixtures alone.

The item type is `Title` (`heronite-watch-core::title`): a film or a series,
identified by `(kind, id)`, carrying the stream providers that can play it as a
set — never as identity. The projection in `heronite-watch-state::collection`
adapts it into the Collection shapes upstream reads; the renderer never sees a
`Title`. `MovieProgress` keeps its name: a progress record belongs to one title
and one provider, and outlives a provider's own ids. `docs/WATCH-TITLES.md` owns
the transition and the `MovieItem` → `Title` rename.

## Contracts

```rust
pub trait WatchProvider: Send + Sync {
    fn id(&self) -> &'static str;                  // "stremio"; also GameInfo.runner/source
    fn name(&self) -> &'static str;                // what an error or a log line calls it
    fn browse(&self, ctx: &Ctx<'_>) -> Result<Vec<Rail>>;  // every rail, in display order
    fn streams(&self, ctx: &Ctx<'_>, kind: &str, id: &str) -> Result<Vec<StreamChoice>>;
    fn resolve(&self, ctx: &Ctx<'_>, stream: &StreamChoice) -> Result<ResolvedStream>; // URL + origin
    fn write_progress(&self, _: &Ctx<'_>, _: &MovieProgress) -> Result<()> { Ok(()) }
}

pub struct Ctx<'a> { pub http: &'a dyn Transport, pub credentials: &'a dyn Credentials }

/// Browsing: what there is to browse, never how to play it.
pub trait WatchCatalogSource: Send + Sync {
    fn descriptor(&self) -> &CatalogSourceDescriptor;                     // id, name: what Settings lists
    fn catalogs(&self, ctx: &CatalogCtx<'_>) -> Result<Vec<CatalogDescriptor>>;
    fn catalog(&self, ctx: &CatalogCtx<'_>, request: &CatalogRequest) -> Result<CatalogPage>; // a page, and `more`
}

/// What a source may keep between runs: TMDB's ids resolved to IMDb ids once.
pub trait CatalogCache: Send + Sync {
    fn imdb_id(&self, source: &str, kind: &str, id: u64) -> Option<Option<String>>; // Some(None): asked, has none
    fn keep_imdb_id(&self, source: &str, kind: &str, id: u64, imdb: Option<&str>);
}

/// A catalog source's own transport, credentials and cache (TMDB's key; Cinemeta's nothing).
pub struct CatalogCtx<'a> {
    pub http: &'a dyn Transport,
    pub credentials: &'a dyn Credentials,
    pub cache: Option<&'a dyn CatalogCache>,
}

/// Opaque to core: each provider decodes its own credential type.
pub trait Credentials: Send + Sync {
    fn get(&self, provider: &str) -> Result<Option<Secret>>;
    fn set(&self, provider: &str, secret: &Secret) -> Result<()>;
    fn clear(&self, provider: &str) -> Result<()>;
}

/// What describes a title: a different trait from `WatchProvider` on purpose.
/// A media provider (Stremio, YouTube) is never asked what a title *is*.
pub trait WatchMetadataSource: Send + Sync {
    fn descriptor(&self) -> &MetaDescriptor;      // id, name, the providers it covers
    fn details(&self, ctx: &MetaCtx<'_>, title: &TitleRef) -> Result<Option<TitleDetails>>; // None: it does not know the title
}

pub struct MetaCtx<'a> { pub http: &'a dyn Transport }
```

- `browse` returns every rail in one call, each with its kind and items: a
  provider's rails differ in kind and order, and a live provider (OpenTV) has no
  catalogue of its own. The facade assembles them in order and keeps the first
  copy of a title, so Continue Watching keeps its placement and a title in two
  rails is not marked Top.
- `resolve` keeps the provider's own work (the torrent → local Stremio service)
  inside its crate and returns the URL with its origin. The player refuses a URL
  that does not fit: `Remote` must be https, `LocalService` must be loopback.
- `read_progress` is how another device's position resumes here: `play` asks the
  provider when the local `movies.json` has no record for the title.
- Credentials are per provider and opaque, so YouTube's OAuth tokens and a
  provider's endpoint list do not have to become `AuthKey`.

### Keys

- `movies.json` progress records carry `provider` and `id`, and `progress_for` /
  `upsert_progress` match both. A record written before providers existed has an
  empty provider and is read as Stremio's.
- The projection names an item `provider:id` (`app_name`) and keeps the
  provider's raw id in `extra.watchId`. `local_library/local.json` and
  `store/timestamp.json` are keyed by `app_name`, and `metadata.json` /
  `art.json` by `runner:appName` — the keys `Library` looks up. Two providers may
  therefore share an id without sharing a record.

### App-facing surface

The app imports these paths and no others; the facade keeps them stable. The
integration test imports the crates directly, so the facade publishes only what
the app uses.

| Path | Items |
|---|---|
| `heronite_watch` | `available`, `Endpoints`, `UreqTransport`, `AuthKey`, `Transport`, `Result` |
| `heronite_watch::account` | `create_link`, `read_link`, `LinkOffer`, `LinkPoll` |
| `heronite_watch::store` | `read_auth`, `write_auth`, `clear_auth`, `read_tmdb_key`, `write_tmdb_key`, `clear_tmdb_key`, `read_simkl_client_id`, `write_simkl_client_id`, `clear_simkl_client_id` |
| `heronite_watch::simkl_sign_in` | `start`, `poll`, `session`, `sign_out`, `configured`, `adopt_client_id_file`, `key_rejected`, `DeviceCode`, `Step`, `Session`, `Tokens`, `SLOW_DOWN` |
| `heronite_watch::registry` | `providers`, `find`, `ACCOUNTS` (a provider that is only an account, e.g. Simkl) |
| `heronite_watch::library` | `ROOT`, `library` (the projection the app loads; files only, no network), `refresh_if_due` (the rails job: network, off the UI thread), `Titles` (the model, insertion-ordered), `Parts` + `Titles::from_parts` (the pure build), `Titles::from_projection` and `title_of_game` (the read-back adapter) |
| `heronite_watch::playback` | `streams`, `play`, `PlaybackRequest` (with the episode's `video_id`) |
| `heronite_watch::progress` | `local` (a title's record from `movies.json`, no provider), `set_watched` with `Mark`/`MarkTarget` (a mark by hand), `WatchedState` |
| `heronite_watch::trackers` | `available`, `enabled`, `pending`, `record_playback`, `record_manual`, `drain`, `backfill`, `Report`, `Pending` |
| `heronite_watch::catalog` | `sources`, `enabled`, `catalogs`, `catalogs_with`, `page`, `page_with`, `more_with`, `replace_with`, `feed_key`, `CatalogRequest`, `CatalogSort`, `CatalogDescriptor`, `WatchCatalogSource` |
| `heronite_watch::settings` | `read`, `write`, `Settings` (`catalogSources`, `metadataSources`, the service stop, Settings → Watch) |
| `heronite_watch::service` | `launches`, `Launch` (headless runtime or launcher, each with its `command`), `is_up`, `PROBE`, `ATTEMPT`, `LAUNCHER_ENV` |
| `heronite_watch::personal` | `read`, `write`, `toggle_watchlist`, `toggle_favourite`, `PersonalLibrary`, `PersonalList`, `same_title` (the person keeps it; TMDB mirrors it later) |
| `heronite_watch::metadata` | `details`, `details_with`, `sources`, `enabled`, `TitleDetails` (with open `Fact` extras), `TitleRef` |
| `heronite_watch::player` | `PlaybackOutcome` |
| `heronite_watch::types` | `StreamChoice` |

The facade re-exports items, never whole crates: a `pub use … as module` would
publish `MpvSession`, `DatastoreClient` and the file stores as app API, and a
module and a re-export cannot share a name (`collection` is the case).

## Data ownership

- `heronite-data` is upstream and depend-only. Watch adds no module, key,
  `SOURCE_IDS` entry, `Feature` variant or table to it. It uses `json_store`,
  `paths`, `temps`, `proc` and `Library`.
- `heronite-watch-state` owns `<config>/movies.json` and
  `<config>/<provider>-auth.json`. The credential file is `0600`; its directory
  is created as today, because it is shared configuration. A 0700 secret-only
  directory is a separate hardening change.
- `heronite-watch-state::collection` owns `<cache>/watch-library/**`, written
  through `DataPaths` accessors and read with `Library::load_with`. It is
  regenerated on every load and never merged with the game library. `append`
  merges a catalog page (its items carry the feed in `watchCatalog`), `replace`
  swaps a whole kind's catalog pages in one rewrite, and `refresh` keeps those
  pages across a rails sync.
- `heronite-watch-state::settings` owns `<config>/watch-settings.json`: the
  choices that are neither theme, account nor rails (today: whether the service
  this app started is stopped when a session ends). Unknown fields are kept.
- `heronite-watch-state::personal` owns `<config>/watch-personal.json`: the
  person's watchlist, favourites and lists. **User data**, not cache — a library
  refresh never touches it, a cache wipe never loses it, it is hand-editable, its
  writes are atomic, unknown fields are kept, and an unreadable file is an empty
  shelf warned about once.
- `heronite-watch-state::catalog_cache` owns `<cache>/watch-catalog/ids/**`: the
  IMDb id TMDB holds for its own ids, one file each, kept between runs because
  they never change. Safe to delete; the source asks again.
- `heronite-watch-state::details` owns `<cache>/watch-details/**`: one file per
  `(provider, kind, id)` **and set of sources** holding a fetch time and the
  merged `TitleDetails`. Keying by the set is what keeps a toggled source from
  serving the old merge for a week. Fresh for seven days, served stale when no
  source can be reached, and safe to delete.
- There is no watch data crate: it would duplicate atomic and secret-safe writes
  that `heronite-data` already owns (`docs/WATCH.md` rule 10).
- An upstream change to those primitives fails the fork's gate at compile time,
  which is the intended failure mode.

## Provider routing

The provider name is the `GameInfo.runner`/`source` value the projection already
writes. Playback takes it from the game: `PlaybackRequest.provider` and the
provider argument of `streams`. No screen learns a provider's name.

The Stremio service is not the provider's either: the app finds and starts it
(`heronite_watch::service`, `app/src/collection/watch_service.rs`) and owns that
process — `heronite-data::proc` and `heronite-platform::process` are the app's
to use, and no watch crate spawns a process. A series
adds two things that are not the provider's: `PlaybackRequest.video_id` (the
episode the addons named, also what `movies.json` stores as the pointer) and
the picker's season/episode selection, which is the page's own state.

## Invariants the refactor preserves

These are behaviour, not style; the move must keep all of them.

1. No write throttle is introduced. `play` writes once locally and once remotely
   after mpv exits. `Throttle` stays a pure predicate with no production caller.
2. The feed is built continue-watching first, then the provider's top catalogs,
   deduplicated by kind and id keeping the first copy, so a title in both rails
   is not marked top. An unlinked account shows the catalogues only.
3. The projection's JSON keeps its shape: `app_name` is `<provider>:<id>` (the
   raw id stays in `extra.watchId`), the local and timestamp maps are keyed by
   `app_name`, metadata and art by `runner:appName` (so
   `<provider>:<provider>:<id>`), and the explicit `null`s, the bare timestamps
   object and the insertion order stay.
4. `finished` has one definition. Error messages, including
   "Playback is only available on Linux.", keep their text.
5. Progress is keyed by `(provider, id)`; a record written before the provider
   was recorded is Stremio's.

## Change requests

Committed directly to `fork/main` (`docs/FORK.md`, Change requests). The gate is
`scripts/fork/sync-upstream.sh --verify`, and `fork-ci.yml` runs it again on the
push (Windows included). Providers are
cargo features, so `fork-ci.yml` also checks `-p heronite-watch` with
`--all-features` and with `--no-default-features`: the default build alone never
proves the façade's wiring.

| CR | Type | Content |
|---|---|---|
| CR-1 | `refactor(watch)` | pure moves: crate skeletons, then core + state, addon, player, projection, Stremio provider. No public API change. |
| CR-2 | `feat(watch)` | provider registry, provider routing in `streams`/`PlaybackRequest`, removal of dead code, curated facade. |
| CR-3a | `feat(watch)` | provider-scoped projection keys, `(provider, id)` progress records with a legacy fallback, and `read_progress` from the Stremio datastore. |
| CR-3b | `feat(watch)` | resolved-stream origin policy, per-catalog rails when a provider needs them, and provider cargo features with the CI `--all-features` / `--no-default-features` matrix. |

CR-1, CR-2, CR-3a and CR-3b have landed. The next provider needs a crate, a
feature entry and a line in the registry; nothing else in the layout changes.
Per-catalog rails stay unbuilt until a provider needs them (the current
`browse` returns every rail in one call).

Dead code is removed in its own commit: `deep_link` (no caller since the
Stremio-app handoff was dropped), `progress::{Throttle, record}` (no production
caller) and `MoviesFile::{addons, cinemeta}` (never read; removing them changes
the bytes of the next `movies.json` write and that delta is recorded).

### Phases of CR-1

| Phase | Move | Acceptance |
|---|---|---|
| R0 | six manifests and empty crate roots; `[lints] workspace = true`, `workspace.package` fields | gate |
| R1 | `core` (types, auth, http, throttle, finished) and `state::store`; its callers move in the same phase | files and bytes unchanged; store tests |
| R2 | `addon`; the integration test's fixtures stay where they are | `tests/protocol.rs` passes |
| R3 | `player`; all types target-independent, only discovery and start are `cfg(unix)` | argument tests; Windows job |
| R4 | `state::collection`; the five `json!` builders move literally | golden-file test |
| R5 | `stremio`; the facade composes providers, store and player | fake-transport tests |

## Adding a provider

1. A crate `crates/watch-<provider>` implementing `WatchProvider`; it receives
   `Ctx` and never touches files or processes.
2. Its credential type and save path, a `static` in `registry`, and a cargo
   feature added to the facade's `default` set.
3. `read_progress`/`write_progress`, or the defaults for a provider without
   history.
4. Its catalogs, and the item fields the screens filter on.
5. Provider-scoped keys already come from the projection (`provider:id`) and
   from `MovieProgress.provider`; nothing else is needed.
6. Fixtures and a fake transport; no test reaches the network.

`docs/WATCH.md` and the crate map in `docs/ARCHITECTURE.md` change in the same
request, and the deviation register gains only upstream files.
