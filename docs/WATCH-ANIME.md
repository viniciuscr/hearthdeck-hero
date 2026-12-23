# Watch → Anime: a tab, its sources and its trackers

Status: **built through A5 and A4's first step** (2026-12-07), with the anime
metadata and the Community / Similar rails added 2026-12-20; §8 and §9 say what
landed and what is left. `docs/WATCH.md` owns
the feature, `docs/WATCH-CRATES.md` the crate rules, `docs/WATCH-IMPORT.md` §15
reserved this as slice **S6** ("anime trackers"). This document is that slice,
widened to a tab of its own.

## 1. What is asked

An **Anime** tab in the Watch space with:

- its own catalogue (trending, this season, airing, search) and metadata;
- anime trackers: **AniList** first, **MyAnimeList** next, and Simkl's anime side
  (Simkl is already integrated);
- streams: reuse what the Stremio provider already does, and later let the
  person install anime stream sources, the way the **Shiru** app does.

**What this plan never does** (`docs/WATCH.md` rule 16): ship, name, link,
recommend or pre-configure a stream source. The app implements protocols and
legal services; stream sources are the person's own. This document therefore
names no torrent index, release list or stream addon, and neither will the code.

## 2. What the research found

Sources and dates are in the research notes of 2026-12-06; the points that
shape the design:

**Shiru** (a fork of Miru; license
**GPL-3.0-or-later**, compatible with this fork's GPL-3.0-only).

- Trackers: **AniList and MyAnimeList only**.
  - AniList: OAuth implicit grant, no client secret, redirect to an app URI
    scheme (`shiru://alauth`). The token lasts a year with no refresh. Progress is
    written with the `SaveMediaListEntry` GraphQL mutation.
  - MAL: authorization code + PKCE (`plain`, the only method MAL supports), an
    "Other" client with no secret, refresh tokens. Progress is
    `PUT /v2/anime/{id}/my_list_status`.
- Catalogue and metadata: AniList GraphQL, episodes and cross-ids from ani.zip
  and Kitsu's mappings.
- Streams: **none shipped**. The person adds "extensions" from repositories
  they choose: JS modules that answer `single / batch / movie(query)` with
  torrent results (`hash, seeders, size, type: batch|best|alt`). The query
  carries anilist/anidb/tvdb/imdb ids, titles, the episode and the episode
  count. Shiru plays the torrents with WebTorrent.
- Reuse: the design and the protocols, not the code (it is Svelte/JS). Its
  extension contract is the model for ours (D8), and its stance is the one we
  take: the app defines what a source looks like and ships none.

**Stremio already speaks anime.**

- The **Anime Kitsu** addon (<https://anime-kitsu.strem.fun/manifest.json>,
  Apache-2.0) serves **catalogues and metadata only** (trending, airing,
  popular, rating, search, last videos) for ids `kitsu:`, `mal:`, `anilist:`,
  `anidb:`. Episodes are `kitsu:ID:EP` (**absolute** numbers), each with its IMDb
  season/episode when one exists. It serves no streams, so it can be built in.
- Stream addons can declare anime ids (`kitsu:`, `anilist:`, `mal:`) in their
  manifest's `idPrefixes`.
- Our Stremio provider asks **every stream addon of the linked account** for the
  `(kind, id)` it is given (`crates/watch-stremio/src/provider.rs`). A title whose
  episodes carry `kitsu:` ids therefore gets whatever anime streams the person's
  own addons answer, with **no new stream code**, played by the same local
  service and mpv.

**Trackers.**

- AniList: free for non-commercial use, **no hoarding**. The rate limit is
  normally 90/min and **currently 30/min** ("degraded"). One redirect URL per
  client, a PIN page fallback (`https://anilist.co/api/v2/oauth/pin`).
- MAL: rate limit undocumented (about 1 request/s is safe).
- Kitsu: health uncertain; **not a tracker we build**.
- **Simkl has anime built in.** Its anime path takes `mal`/`anilist`/`anidb`/
  `kitsu` ids with absolute episode numbers, or TMDB/TVDB with
  `use_tvdb_anime_seasons`. The existing Simkl tracker can sync anime with a
  small change.

**Identity.** Anime often has **no IMDb id**, one AniList entry per cour where
TMDB has one season, and absolute episode numbers.

- **ARM** (`arm.haglund.dev`, an HTTP API, refreshed daily) maps anilist ↔ mal ↔
  kitsu ↔ anidb ↔ imdb ↔ tmdb, with TMDB/TVDB seasons.
- Fribb/anime-lists has episode offsets but **no license**: fetch at runtime,
  never bundle.
- Sources that look episodes up exactly want the **AniDB episode id** of an
  absolute episode. ARM gives the AniDB *anime* id only. The episode ids come
  from AniDB's data, or from ani.zip (`api.ani.zip/v1/episodes?anilist_id=`,
  which Shiru uses; undocumented, license unknown).

## 3. What the code has today

- **Tabs** are a theme's `TabSpec`s whose `source` picks a feed:
  `type:movie` / `type:series` → `watch_catalog::feed_kind`.
  `space_theme::present` adds what Watch needs.
  `MAX_TABS` is six (F-015), and Watch uses four, so an Anime tab fits.
- **Identity:** `TitleKey { kind: Movie|Series, id: TitleId { space: Imdb |
  Provider(..) } }`. IMDb is the canonical space.
- **Catalogue requests** know `kind` = `movie` | `series`.
  Sources: Cinemeta, TMDB, Simkl.
- **Metadata** sources: TMDB, Cinemeta, Simkl. Episodes carry the addon's video
  id, which is also what progress stores (`video_id`).
- **Trackers:** `WatchTracker::deliver(TrackEvent)`, with
  `TrackedTitle { imdb, kind, title, year }`. **IMDb-only**: an anime with no IMDb
  id cannot be sent today (WATCH-IMPORT §18.9.5 counts them as skips).
- **Streams:** `streams(provider, kind, id)` asks the account's addons; no
  `idPrefixes` filter.

## 4. Decisions

**D0. Four roles, kept apart.** Anime adds sources to each role and never mixes
them, exactly as the traits already separate them:

| Role | Trait | Anime fills it with |
|---|---|---|
| Catalogue: what there is to browse | `WatchCatalogSource` | Anime Kitsu addon (A1), AniList (A2) |
| Metadata: what a title is, its episodes | `WatchMetadataSource` | Anime Kitsu addon (A1), AniList (A2) |
| Tracker: where progress goes | `WatchTracker` | Simkl's anime path (A1), AniList (A2), MAL (A3) |
| Stream source: where to watch it | `WatchProvider` | **Stremio** (the addons the person installed in their account), and later sources the person installs in the app (A4) |

**Playback is not a role of its own.** A `WatchProvider` finds stream choices
and resolves the chosen one; for a torrent, resolving means handing the hash to
the playback engine. Every torrent, whichever source found it, is played by the installed Stremio streaming service and mpv
(`watch_service.rs`, `watch-stremio::streaming`). A provider only produces a hash
and a file index. Replacing that engine with an embedded one (for example
librqbit) would remove the Stremio dependency without touching any of the four
roles. It is possible later and not part of this plan.

**D1. Anime is a domain, not a third kind.** An anime series stays
`TitleKind::Series` and an anime film `Movie`, so the page, the picker, progress
and the projection keep working. The tab's feed is `anime` (`type:anime`), which
is also the Stremio addon type the Anime Kitsu addon declares.

**D2. Anime ids are AniList-canonical.**

- A new id space `IdSpace::Anilist`. The title carries its aliases (kitsu, mal,
  anidb, imdb, tmdb + season) in a new `Title.ids`.
- Why AniList: it is the tracker of record, actively maintained, and every
  mapping source covers it. Kitsu's health is uncertain, so it is only an
  **alias**, used to ask Stremio for streams.
- An anime that also has an IMDb id is still one title: the aliases are what
  `merge` matches on, so a title seen by TMDB (imdb) and by AniList is not shown
  twice. The rule is the same as for providers today: matching is a lookup,
  never a guess by name.

**D3. Episodes are absolute.**

- The anime page lists episodes by their absolute number (as Kitsu and AniList
  do). The stream id is `kitsu:<kitsu id>:<absolute>`.
- `TrackedView::Episode` gains `absolute`, which AniList (`progress`), MAL
  (`num_watched_episodes`) and Simkl's anime path all take.
- Season/episode is only shown where a source gives it (IMDb's numbers from the
  Kitsu meta).

**D4. Streams: the person's own sources, never ours.**

- Anime streams come from the stream addons in the linked Stremio account. The
  app asks them for `kitsu:ID:EP` and plays what they answer.
- An addon answers only for the ids it knows, so every ask goes out by all of the
  title's (`crates/watch/src/stream_ids.rs`, 2026-12-23): a film by `anilist:N`,
  `kitsu:ID` and `tt…`, an episode by `kitsu:ID:EP` and `tt…:season:episode`.
  Anime Kitsu's meta names them in one request; without it the page's own id is
  asked alone. Before, a film keyed `anilist:` found nothing.
- The app ships no stream source, pre-configures nothing, and names or links
  none: not in Settings, errors, docs or fixtures. When nothing answers, the
  message says that no installed source has the episode, and nothing more.
- Sources installed in the app itself (D8) are the next step, not a
  requirement.

**D5. Trackers are public clients with our own registrations.**

- AniList: implicit grant, PIN-page fallback.
- MAL: PKCE `plain`, refresh.
- Both need **our own** client ids (never Shiru's), carried like TMDB's key and
  Simkl's client id (build env + config file, F-018).

**D6. One watched event, every tracker.** A finished anime episode goes through
the existing outbox to AniList, MAL and Simkl. Each tracker picks the id it
understands from `TrackedTitle.ids`, and one that finds none answers `Unmatched`
(already a `Delivery` variant).

**D7. Respect the APIs.**

- AniList at ≤ 30 requests/min through a throttle, with the 7-day details cache
  and the catalogue page cache. No bulk fetching ("hoarding").
- MAL at about 1/s.
- Mapping answers (ARM) cached per id like TMDB→IMDb ids (`catalog_cache`): they
  never change.

**D8. Sources the person installs: a contract, not a list.**

We define what an anime stream source looks like; the person adds the ones they
choose, by URL, like Shiru's extension repositories or Stremio's addons. The app
contains no source and no parser written for a particular site. Two ways in,
both generic:

1. **Addon URLs in Settings → Watch** (first): the Stremio addon protocol the app
   already speaks (`watch-addon`), with addons added by URL in the app instead of
   only through a Stremio account. Anime works without a Stremio account; the
   streaming service is still the engine.
2. **An anime source contract on upstream's add-on system** (later, if 1 is not
   precise enough): a JS add-on exports Shiru-shaped handlers. The query carries
   the ids (anilist, anidb anime and episode, kitsu, mal, imdb), titles, the
   absolute episode and the episode count; each result has `hash`, `file_idx`,
   `seeders`, `size`, and `type: best | alt | batch`. Upstream's sandbox
   already applies: no native code, declared hosts only, size and time caps.
   The app calls the handlers through `ExtManager::invoke`. We publish the
   contract and an example source that answers from a local fixture, never a
   real one.

Either way the result is a `StreamChoice` with `info_hash` and `file_idx` (for an
episode inside a batch), played by the existing service and mpv.

**D9. "Best" is a field a source returns, not a list we keep.** A source that
knows a release is the recommended one marks it `best`; the picker sorts those
first and shows the mark. The app itself consults no release list.

## 5. Crates

| Crate | Change |
|---|---|
| `watch-core` | `IdSpace::Anilist`; `Title.ids` (`AnimeIds { anilist, mal, kitsu, anidb, imdb, tmdb, tmdb_season }`); `TrackedTitle.ids` and `TrackedView::Episode.absolute` (serde-default, so the outbox's old records still read); `CatalogRequest.kind` may be `anime`. |
| `watch-addon` | nothing: the Anime Kitsu addon is a plain catalogue/meta addon. |
| `watch-catalogs` | an **Anime Kitsu** catalogue source (like Cinemeta, built on `watch-addon`), kind `anime`. |
| `watch-metadata` | the Anime Kitsu meta source: absolute episodes with `kitsu:` video ids, IMDb season/episode when given. |
| **`watch-anilist`** (new) | AniList GraphQL: catalogue source (trending, season, popular, airing schedule, search), metadata source (synopsis, studios, score, next airing), tracker (`SaveMediaListEntry`), sign-in (implicit/PIN), and the import pull of its lists (WATCH-IMPORT S6). Pattern: `watch-simkl`. |
| **`watch-mal`** (new) | MyAnimeList v2: tracker (`my_list_status`), PKCE sign-in with refresh, list import. |
| **`watch-sources`** (new, A4) | D8: the person's own sources. Addon URLs kept in `watch-state` (as secrets: a URL can carry configuration), asked with `watch-addon`; later the add-on contract's types and the call through `ExtManager::invoke`. Implements `WatchProvider`; ships no source. |
| **`watch-animeids`** (new, small) | the ARM client: `anilist ↔ kitsu ↔ mal ↔ anidb ↔ imdb ↔ tmdb(+season)`, pure, behind `Transport`. Its cache lives in `watch-state` (`anime_ids/**`, like `catalog_cache`). |
| `watch-simkl` | `sync.rs`: the anime path (`"anime": [{ids: {anilist, mal, …}, episodes: [{number: absolute}]}]`) when the title has anime ids and no IMDb id. |
| `watch-state` | `anime_ids` cache; the projection writes `extra.anime` and the aliases. |
| `heronite-watch` | registry entries (catalogue, metadata, trackers, accounts); `anime` feed routing; mapping resolution in the refresh job (never in a load: see `watch_space.rs`). |

App side (fork-owned files only):

- `watch_catalog::feed_kind("type:anime")`;
- `space_theme::present` adds the Anime tab (validate keeps `type:anime`);
- Settings → Watch rows for AniList and MAL (sign-in, as Simkl's) and, with A4,
  the person's own source URLs (add, remove, turn off);
- the page's episode list by absolute number;
- the `watch.json` strings in the four complete languages.

Upstream files: the tab and filter edits sit in files already registered (F-008,
F-016). No new upstream seam is expected; `check-register.py` will say if one
appears.

## 6. Phases

| Phase | Delivers | Size |
|---|---|---|
| **A0 — spikes** (≤ 1 day) | Answers the open questions below with live calls and the TV box: AniList sign-in on the box; whether the Kitsu addon's meta for an `anilist:` id names episodes by `kitsu:` ids; ARM's latency and failure modes. | small |
| **A1 — the tab on Stremio's rails** | `type:anime` feed and tab; Anime Kitsu catalogue + metadata; `IdSpace::Anilist`, `Title.ids`, ARM mapping and cache; absolute episodes on the page; streams from the account's addons (`kitsu:ID:EP`); local progress; **Simkl's anime path** as the first anime tracker. *Browse, play and track anime end to end, no new sign-in.* | medium |
| **A2 — AniList** | `watch-anilist`: sign-in, tracker, catalogue (trending, this season, airing calendar, search), metadata enrichment, a throttled client. Becomes the tab's default catalogue; Kitsu's stays as a second source. | medium |
| **A3 — MAL and the lists** | `watch-mal` tracker and sign-in; import of AniList/MAL lists (Watching → Continue, Planning → Watchlist) under WATCH-IMPORT's rules (provenance, no echo, delivery log). | medium |
| **A5 — anime leaves Movies and Series** (last) | Once the Anime tab carries anime, the `type:movie` and `type:series` feeds drop the titles that are anime. Detection is a **list, not a guess**: the set of IMDb/TMDB ids that map to an anime entry, from a daily-refreshed mapping file, cached under the catalogue cache (built: Fribb's anime-lists, ~6,100 IMDb ids, fetched at runtime and never bundled; Kometa's MIT list held ~1,700 and missed most series). One download a day, then a set lookup per catalogue item, so no request per title. Not a genre heuristic ("Animation" + Japanese would catch Pixar's films in Japanese and miss Western-licensed anime). Home rails, Continue watching and the Shelf keep everything: they are the person's own, not a kind's. A page that loses titles to the filter is refilled by the feed's existing paging (`empty_pages`). Its own switch in Settings → Watch, on by default. | small |
| **A4 — the person's own sources** | D8: addon URLs added in the app (no Stremio account needed), then, if needed, the anime source contract on upstream's add-on system with its `best` mark (D9) and the AniDB episode id in the query. Optional if the account's addons are enough. | medium |

Each phase is shippable alone. A5 comes last: it hides anime from Movies and
Series only once the Anime tab can show it. A1 needs no new account and no new client
registration.

## 7. Open questions

1. **AniList sign-in on the TV box.**
   - A custom-scheme redirect (`hearthdeck://anilist`) needs a browser on the box,
     plus the app to handle the scheme. Upstream's `heronite://` handler is the
     place to look.
   - The PIN page shows the token where it was opened; typing a year-long token
     with a controller is not a flow.
   - Candidates: QR → phone → the PIN page → the clipboard on the box (as the TMDB
     key does), or a browser on the box with the scheme.
   - A0 decides.
   - **Answered:** a loopback listener (`http://localhost:47615/anilist`, `/mal`)
     catches the browser on the box; a browser elsewhere pastes the address or
     token from the clipboard. No custom scheme.
2. **Does the Kitsu addon map AniList ids?** It declares `anilist:` as an id
   prefix. If its meta for `anilist:N` names episodes as `kitsu:…:EP`, ARM is only
   needed for the catalogue's dedupe, not for streams.
   **Answered: yes.** Its meta for `anilist:N` lists `kitsu:ID:EP` videos, so
   the AniList tab plays through it; ARM maps ids only for AniList's metadata on
   `kitsu:`/`anidb:` titles.
3. **Which tracker is the source of truth for anime progress** when two disagree?
   WATCH-IMPORT's rules (newest wins, provenance) apply. Confirm they hold for
   absolute episodes.
4. **Adult titles**: AniList and Kitsu flag them. Follow the catalogue's existing
   adult filter (Hide by default).
5. **Legal surface**: settled by `docs/WATCH.md` rule 16. Every phase is
   checked against it before it lands: no source named, linked, bundled or
   pre-configured, in code, strings, docs or fixtures.
6. **The AniDB episode id** in D8's query: which source maps an absolute episode
   to it (AniDB's own data or ani.zip)? Only needed for the add-on contract.
7. **Stream coverage**: check how well the account's addons answer `kitsu:` ids
   for an airing show before deciding how much of A4 is needed.

## 8. What landed, and what is left

Built (fork/main, 2026-12-06/07; anime metadata and rails added 2026-12-20):

- **A1:** the `type:anime` feed and Anime tab; the Anime Kitsu catalogue and
  metadata; `AnimeIds` on `TrackedTitle`; Simkl's anime path (the `anime`
  bucket, by anime ids when there is no IMDb id). An anime page always asks the
  Kitsu metadata source for its episodes, even when it is off.
- **A2:** `watch-anilist`: sign-in (loopback or paste), tracker, catalogue
  (one, with every order and filter: see 2026-12-23), metadata for `anilist:`, `mal:`,
  `kitsu:` and `anidb:` ids. Simkl's free anime calendar is a third catalogue,
  filtered and sorted locally.
- **A3:** `watch-mal` (PKCE sign-in, tracker); AniList, MyAnimeList and Simkl
  anime lists imported (episodes up to the progress, Planning to the
  watchlist), keyed `anilist:`, else `kitsu:`, else `mal:`.
- **A5:** Movies and Series drop titles on the anime list once an anime
  catalogue is on (a Settings switch, on by default).
- **A4, first step:** the person's own stream addon URLs in Settings.
- **2026-12-23 — one catalogue per source:** AniList, Kitsu and Simkl are one
  catalogue each, and trending, popular, airing and top rated are its orders. All
  three take the `type` filter (All / Series / Movies): AniList by format, Simkl
  over its files, and Kitsu, which has no such filter, from up to five of its pages
  at a time. "This season" is a value of AniList's season filter. The same lists are
  rails Settings → Watch → Home can turn on (`watch-catalogs::anime_rails`), headed
  with their source's name.
- **2026-12-20 — anime metadata and the two rails:** AniList's metadata request
  asks `duration`, `source`, `season`, `trailer`, `recommendations` (twelve,
  best rated first) and `relations` in the one visit. `recommendations` fill
  **Community** (`rating` is the user count; a negative one is dropped);
  `relations` fill **Similar** (the anime nodes: sequels, prequels, side
  stories, spin-offs; manga/novel entries and adult titles are left out). Cards
  are keyed `anilist:N`, the id the Anime tab already keys by, and carry
  `Related.source = "anilist"`, which the library mark and the card's origin
  read (`anilist`, never `simkl`). `duration` becomes runtime (per episode on a
  series), AniList's `trailer` the L3 trailer, and `source`/`season` join the
  facts. An anime page always asks Kitsu then AniList when the metadata
  settings list neither (or either), the exception Kitsu already had for
  episodes: an anime catalogue turned on cannot open a page whose two rails are
  empty because a separate metadata switch was never touched. The Stremio addon
  protocol's `trailers` are read (`watch-addon`), so Anime Kitsu's trailer
  reaches the page too; an https address stands, a YouTube id becomes its page
  and wide stills, anything else is left out. The details cache shape is **6**,
  so an older cached anime answer is asked again once. The rail's empty,
  loading and failure copy no longer names Simkl.
- **2026-12-23 — anime described by the anime databases, together:** an anime
  page asks **AniList, then Kitsu**, always, and then whatever else is on; the
  person's order holds between those two. (It used to put them last, and Kitsu
  before AniList.) AniList's one request now also brings the voice cast with its
  characters, director, writers, original creator, music, country, themes (tags
  that fit at 60 or more, never a spoiler), all-time rankings and the original
  title; its `(Source: …)` credit is taken off the synopsis, and sequels and
  prequels lead **Similar**. Its `bannerImage` is a strip, so it is marked
  (`background_is_banner`) and gives way to any real background. **Simkl** is
  resolved by `anilist`, `kitsu`, `mal` and `anidb` (checked live) and adds the
  network, certification and more rail cards, keyed by AniList id because the
  seasons of a show share one IMDb id. Its numbered anime episodes name no
  season and were all dropped as specials; they are read now, as
  `kitsu:ID:EP`, and stand in when Kitsu does not answer. Two sources' records
  of one episode complete each other. **TMDB** gives an anime its stills and
  nothing else, only when it is turned on. A score says whose it is
  (`rating_source`): an AniList score was printed as IMDb's. The details cache
  shape is **9**.
- **2026-12-23 — one show, its seasons a switch:** the anime databases list each
  season (and each half of a split one) as a title of its own. A catalogue page
  now shows a show **once**, by whichever of its seasons the feed puts first
  (also against the feed's earlier pages), and the page's **Season** row lists
  them all (`Season 3 · Part 2`): ◀ ▶ turns the page to that title, the pad
  staying on the row. **Nothing is merged in the records**: AniList, MyAnimeList
  and Simkl count episodes per entry, and the import keys progress that way, so
  each season keeps its own episodes, progress and list status.
  The grouping is Fribb's list, already downloaded daily (`tvdb_id`,
  `season.tvdb`, `episode_offset.tvdb`): 731 shows of TV and ONA entries, checked
  on 2026-12-23, of which 17 with two entries in one place (*Da Capo*, *Haruhi*)
  are left apart rather than guessed at. AniBridge's mappings were not needed.
  Films, OVAs and specials stay titles of their own, under **Similar**. The
  cards come in AniList's one request (`TitleDetails.entries`); without AniList's
  answer there is no switch. Details cache shape **10**.
- **2026-12-23 — Kitsu's invented episodes:** its addon pads a running show with
  nameless episodes that repeat the last one's date (*One Piece*: 1180 real, 241
  invented). They are dropped, unless the season was released in one day.
- **2026-12-23 — going on:** any series opens on the episode left part-way, else
  the next one to watch (`continuing::opens_on`), also when it was watched
  elsewhere. When an episode ends, the page goes on to the next with the pad on
  Play. Once everything out is watched, an anime whose
  show has another season gets a **Next: Season N** row, which opens it.
  In Continue watching that season takes the watched one's place once an episode
  of it has aired (`continuing::bring_next_seasons`, in the rails job).
- **2026-12-23 — autoplay:** off by default; one switch, in Settings → Watch and
  on a series' page. The next episode counts down for 8 seconds on the launch
  screen, and B calls it off. After four in a row it waits for Play. A season
  never starts by itself.

Left:

- **Anime source map — the gaps still open:**
  - **AniList metadata** could still carry its streaming episodes. (Its licensed
    services are the page's "Where to watch" row, as text.)
  - **MyAnimeList is not a metadata source yet.** Its v2 anime record
    (`GET /v2/anime/{id}?fields=…`, public with the app's client id in
    `X-MAL-CLIENT-ID`) carries `recommendations` (with
    `num_recommendations`), `related_anime` (`relation_type`), `pictures`,
    `studios`, `statistics`, `broadcast`, `source`, `average_episode_duration`
    and `rating`. It has no episode list, so Kitsu stays the episode source;
    its cards would be `mal:N` until a mapping key exists.
  - **Kitsu's addon meta has no rails**; its own relationships are not in the
    meta response it sends.
- **Records played before the Anime tab keyed by AniList.** Anime-tab pages
  now key every title the anime list maps by its AniList id (Kitsu's
  `kitsu:12` becomes `anilist:21`), and import folds rows into any record that
  shares an id. A record under another id (`kitsu:12`, or the show's IMDb id) is
  read as the same anime everywhere since 2026-12-23
  (`docs/WATCH-SYNC-RULES.md`, "Identity"); titles the list does not map keep their
  own id.
- **AniList's sign-in has no `state`.** A token the listener catches is held
  until the person confirms the account it names; a page on the same machine
  can still offer one during the wait (it is then discarded by the person).
- **MyAnimeList's `nsfw=true`** follows the API reference but was not checked
  against the live API (it needs a signed-in client).
- **D8 step 2 and D9** (the add-on source contract and its `best` mark): not
  started; question 7 decides whether they are needed.
- Not yet checked on the TV box: the loopback sign-ins, the Confirm step, and
  controller focus on the new Settings rows. No signed-in AniList or MAL
  account has been pulled for real; the shapes come from the live schema
  (AniList) and the reference (MAL).

## 9. Anime source map — roles, ids and what each source knows

Status 2026-12-20. One table for the three roles, so a gap is visible where it
is, not discovered on a page with an empty card.

| Source | Catalogue | Metadata | Tracker | Import | Answers by |
|---|---|---|---|---|---|
| **AniList** | one: Trending / Popular / Airing / Rating / Newest / Title; type, genre, year, season (with This season), format, status; search | synopsis, score, genres, airing status, studio, format, season, episode count, source material, next airing, runtime, trailer, voice cast, staff, themes, rankings; **Community** = `recommendations`, **Similar** = `relations` | yes: `SaveMediaListEntry`, absolute episode progress, never lowers a count | whole list, status lists; Planning → watchlist, progress → watched episodes | `anilist:N`; `mal:N` by `idMal`; `kitsu:` / `anidb:` through ARM |
| **Anime Kitsu** (Stremio addon) | one: Trending / Popular / Airing / Rating; type, genre; search list (`kitsu-anime-list`) | name, year, rating, description, genres, art, episodes with `kitsu:ID:EP` video ids, trailers; no rails | no | no | `kitsu:`, `anilist:`, `mal:`, `anidb:` |
| **Simkl** | one, over the airing calendar (`calendar/v2/anime.json`) and what trends today (`discover/trending/anime/today_500.json`): Trending / Popular / Airing / Rating / Newest / Title; type, genre, year, country | by IMDb or anime id (`/redirect`): network, certification, art, both rails, episodes as `kitsu:ID:EP` | yes: `anime` bucket when no IMDb id, `ids` by `mal`/`anilist`/`anidb`/`kitsu`, flat absolute `episodes` | yes: all-items `anime` bucket | catalogue keyed `anilist:` → `kitsu:` → `mal:`; tracker/import take anime ids |
| **MyAnimeList** | no | no metadata source yet | yes: `my_list_status`, absolute `num_watched_episodes`, PKCE `plain` + refresh | yes: `/users/@me/animelist` | `mal:N`, else ARM |

**How the rails fill.** A rail card is `Related { id, kind, name, year, poster,
background, users?, source? }`; sources merge one card per id, first source's
order wins, and the card's `source` names the metadata source that gave it.
AniList's `recommendations` are the community list (the `rating` is the user
count; negative ratings are dropped); its `relations` are the related anime
(sequels, prequels, side stories, spin-offs, alternatives; manga and adult
nodes are dropped). Simkl's `similar` is the title's **Similar** rail and
`users_recommendations` its **Community** rail, an anime keyed by its AniList id
and anything else by its IMDb id. Cards are
kept in the library under `related:{page id}` with the card's source as the
mark source, and opening one adopts it as `{source}/opened`.

**Keying and identity.** The anime tab keys a title by its AniList id whenever
the anime list (Fribb's `anime-list-mini.json`, fetched daily and never
bundled) maps the catalogue's id to one: `kitsu:12` → `anilist:21`, `mal:21` →
`anilist:21`. AniList's `idMal` and ARM fill the gaps for metadata and
trackers; an anime that also has an IMDb id is still one title when the
mapping names both. Simkl's anime calendar already keys AniList → Kitsu → MAL.
A card whose id has no mapping keeps the id its source gave it.

**What is deliberately not here.** No stream source is shipped, named or
pre-configured (rule 16); episodes play through the person's own addons with
the `kitsu:ID:EP` ids Kitsu's metadata supplies. Kitsu's health is uncertain,
so it is only a catalogue and episode source, never a tracker. Adult titles
stay out of catalogs and rails.
