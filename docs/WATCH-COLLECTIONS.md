# Watch — Shelf: collections, watchlist and favourites (design)

> **Revision 2026-12-25 — one Continue watching, whoever the plays came from.**
> Every source is merged into the local records and the screens draw the result, so
> no rail is split by service any more (owner rule: `docs/WATCH-SYNC-RULES.md`,
> "One local truth"). This replaces "one rail per provider" wherever it is written
> below. The settings id stays `continue:<provider>`; whatever it names, it draws
> the one rail, once.

Status: **spec, revised after a design review.** Fork-owned. Read alongside
`docs/WATCH.md` (the contracts) and `docs/WATCH-CRATES.md` (the crates). This
document owns the vocabulary and the rules; the implementation must not widen them
without updating it.

> **Revision 2026-11-15, after review, and named.** The tab is **Shelf** (source
> `shelf`): it holds the person's things and a few curated rails, and a *collection*
> is one of those rails — a provider-declared list or rule ("Top rated", a franchise).
> Naming the tab "Collections" would have named it after one of its contents and
> echoed the games' Collection screen; "Library" is the data model and a Settings
> section already. Settings keeps the section name **Collections**, because that is
> what it toggles.
>
> **Revision 2026-11-15, after review.** Three things changed the shape: a personal
> rail draws from its own snapshot (the projection cannot draw a title it does not
> hold), the collection contract carries the source and the media kind (a rule is
> only valid for the source that declared it), and rule rails get a real
> replacement primitive and a real freshness key instead of borrowing the catalogue
> epoch. Findings from the review are folded in below; §12 lists them.

## 1. The words, and who owns each

| Thing | What it is | Owner | Needs |
|---|---|---|---|
| **Continue watching** | where the person stopped | Stremio, the media provider (`CONTINUE_WATCHING` rail) | the linked account |
| **Watchlist** | titles the person means to watch | **local** (TMDB account later, §9) | nothing |
| **Favourites** | titles the person likes | **local** (TMDB account later) | nothing |
| **Collection** | a named rail of titles: a *rule* ("Top rated", "Popular") or a *fixed list* (a franchise's parts) | **a provider** declares it, the person turns it on | that provider's key, when it has one |

TMDB's `/collection/{id}` is a **franchise** — a fixed list, not something a person
curates. TMDB's *lists*, *watchlist* and *favourites* are account state and need a
session (§9). "Most played" does not exist anywhere in our vocabulary: a catalogue
sorts by `Popular | Rating | Newest | Title`, so the rail is called **Popular**.

> **Revision 2026-11-16 (later) — the first page is a settings list.** Every rail
> the first page draws is one row on **Settings → Watch → Home**, labelled with
> the provider it comes from ("Continue watching · Stremio", "Movies · Recommended
> for you · TMDB"), and the list order is the drawing order. A row is either
> `continue:<provider>` (that provider's Continue watching, derived from the local
> progress, never from a request) or a collection a source declared. No theme
> supplies rails in Watch any more. The old `collections` key in
> `watch-settings.json` still reads (`homeRails` is its name now).
>
> **Revision 2026-11-16 — the collections are the first page's, the Shelf is the
> person's.** The enabled provider collections are no longer drawn in the Shelf
> tab: the **first page** (the `all` tab) appends one rail per enabled collection,
> after the theme's own rails and in the order Settings → Watch → Collections
> lists them. The Shelf keeps what the person owns — **Continue watching**
> (one rail *per provider* that has progress, the most recently watched first,
> each named after its provider when there is more than one), **Watchlist** and
> **Favourites**. The theme no longer carries them: `provider:*` shelf kinds are
> not theme shelves (an old theme's are dropped on load), and the two fixed
> "Top movies" / "Top series" switches are gone — the collections list is the one
> switch list, whatever provider declared the rail.

> **Revision 2026-12-25 — Home and My list.** The two tabs did almost the same
> job, so each has one now. The first tab is **Home** (it was "Watch"): one
> **Continue watching**, then **From your list** (the watchlist's titles not
> started yet, the last added first, at most 20, ending in "View all"), then the
> collections Settings → Watch → Home lists. The first two are on from the start
> (`homeRails`: `continue:stremio`, `list:watchlist`); a file from before gets
> them once (`homeOffered`), and a row turned off after that stays off. The other
> is **My list** (it was "Shelf"; the source is still `shelf`), right after Home:
> a **grid**, with the list (Watchlist, Favourites, Watched), the media type, the
> order, the genre and the provider as its filters, and the search. It has **no**
> Continue watching. The page keeps the lists chosen in Customize, and their
> order, **in every layout**: Carousel has them as its pills, over the same
> search, order and filters as the grid; a layout of rows has one row per list,
> the first of them as its main row; Wheel goes through them with left and right.
> **Movies, Series and Anime** in a layout of rows have the home's rows, each with
> that page's titles alone, and then all of them. The rules are in `app/src/fork/watch/my_list.rs`. A saved
> theme takes the new names, layout and order once (`watchHomeTabs` in
> `console-watch.json`), and only for tabs still carrying the space's own old
> names. Where §2 and §6 say otherwise, this holds.

> **Revision 2026-12-26 — the catalogues are grids.** Movies, Series and Anime open
> as a **Grid** (`space_theme::made_for`): they are where one searches and explores.
> 2.12.0 gave each a look of its own (Spotlight, Shelves, Cinema), and all three read
> as another home; a file that has those as *the theme's* layout goes back to the grid,
> and a layout the person picked in Customize stays. In the other layouts the whole
> catalogue is one press away: the last tile ("All titles", "View all") and Y open its
> grid. My list stays a **Carousel**. The facts are **chips and genres** in our own
> theme, in the grid's panel too. **R3** on My list takes the title off the list shown
> (watchlist or favourites), here and on the trackers that keep one.

> **Revision 2026-12-26 — what was watched wears a check.** A white check in the
> top-left corner of the cover, in every layout and theme (as the bar of a title left
> part way): a film played to its end or marked, and a series with nothing left to
> watch (`continuing::finished`: every episode out, or a tracker's "completed" when its
> episodes are not known). It goes when a new episode airs. The episode lists of series
> watched whose page nobody opened are loaded behind the screen, six at a time. My
> list's Watched list follows the same rule, so it has series now.

## 2. What replaces the Favourites tab

The Watch space gets a tab with source `"shelf"` (name **Shelf**). A
theme that carries a `favourites` tab has it replaced — source *and* layout
(`presets::cinema` carries one as `Layout::Cinema`), so the projection forces
`Layout::Shelves`; a theme with none gets the tab added. The theme's `favourites`
**shelf** is dropped for Watch (nothing ever sets `favourite` on a Watch title, so
it draws nothing).

Rails, top to bottom (revised 2026-11-16: the collections moved to the first
page):

1. **Continue watching** — one rail, the title watched last first. It lists what has **something left to play**
   (`heronite_watch::continuing`, 2026-12-23; it used to list whatever had a
   last-watched date): a film leaves at its credits (90 %, Stremio's threshold,
   which is also where a play stops resuming) or when marked watched; a series
   leaves when no unwatched episode is out after the last one watched, and comes
   back when one airs. The episodes are the details cache's. A series whose episodes
   nobody has loaded stays when it was watched here; one that only an import knows
   is listed when a tracker files it as being watched. What a tracker has on hold or
   dropped is left out until it is watched again. A play that ends tells the account the same: a film's
   position is cleared and marked watched there, a series moves to its next
   episode. A mark made by hand is not sent to the account.
2. **Watchlist** — the local list.
3. **Favourites** — the local list.

The **enabled provider collections** are the first page's: one rail each, in
settings order, after the theme's own rails.

Rules:

- A rail with nothing in it is hidden, not drawn empty.
- A rail whose provider failed draws **one fixed line** ("Could not load"); the
  reason goes to the log only, because a transport URL can carry a debrid key.
- The tab with nothing at all shows one hint: where to add a title, where to turn a
  collection on.
- Continue watching and the local rails work with no network at all: they draw from
  the provider's rail and from `watch-personal.json`, never from the projection.

## 3. The model (`heronite-watch-core`)

```rust
// A title as a personal rail remembers it: the card's fields and the key the rest
// of Watch resolves it by. Deliberately `ShelfTitle` — one card model, not two
// (`docs/WATCH-TITLES.md` §3.1); the provider is provenance, so kind and id are
// the identity.

/// What the person owns: one file, one struct.
pub struct PersonalLibrary {
    pub watchlist: Vec<ShelfTitle>,
    pub favourites: Vec<ShelfTitle>,
    pub lists: Vec<PersonalList>,             // reserved: a local list is written the same way
}

/// A local list. `remote` is reserved for TMDB's list id, so the account slice
/// does not force a migration.
pub struct PersonalList { pub id: String, pub name: String, pub items: Vec<ShelfTitle>, pub remote: Option<String> }

/// A rail a provider declares for the Collections tab.
pub struct CollectionDescriptor {
    pub id: String, pub name: String,
    /// `movie` or `series`: a rule answers for one kind, so a provider wanting both
    /// declares two.
    pub kind: String,
    pub kind_of: CollectionKind,
}

pub enum CollectionKind {
    /// A saved query, **with its source**: two sources may name a catalog alike, and
    /// a stored rule is only valid for the source that declared it (a genre name is
    /// "Sci-Fi" in Cinemeta and "Science Fiction" in TMDB).
    Rule { source: String, request: CatalogRequest },
    /// A franchise's parts, or any fixed list a provider hands over.
    Items(Vec<Title>),
}

pub trait WatchCollectionSource: Send + Sync {
    fn descriptor(&self) -> &CollectionSourceDescriptor;                 // id, name — Settings lists it
    /// `CatalogCtx`, not `MetaCtx`: listing and resolving both need the provider's
    /// key, and resolving needs the id cache.
    fn collections(&self, ctx: &CatalogCtx<'_>) -> Result<Vec<CollectionDescriptor>>;
}
```

**Identity.** A personal title is keyed `provider:kind:id`. The projection's own key
is `provider:id` (`app_name`) and cannot express kind, so nothing in a personal rail
may lean on it.

**Ordering.** Insertion order; `add` appends; a title already present is a no-op
whose snapshot is refreshed in place. Provider rails are ordered by the settings
list; reordering UI is out of scope for the first pass (the list is hand-editable).

## 4. Storage (`heronite-watch-state`)

- `<config>/watch-personal.json` — the `PersonalLibrary`. **User data**: never in the
  cache, never rewritten by a library sync, hand-editable, ready for backups and
  device sync.
  - Writes go through `json_store` (already atomic: temp file + rename).
  - **Every struct in the file carries `#[serde(flatten)] extra: Map<String, Value>`**
    — that, and only that, is what "unknown fields are kept" means. An unreadable
    file is the default value and is warned about **once per path** (a `OnceLock`),
    because the file is read on every refresh. A file that is there but does not
    parse is copied to `watch-personal.json.bak` before the first write replaces
    it: the file is hand-editable, so a typo must be recoverable.
- `<config>/watch-settings.json` gains `collections: Vec<String>` — the enabled
  provider collection ids, in rail order.
- `<cache>/watch-collections/<provider>-<kind>-<id>.json` — one disposable file per
  rule rail: `{ "fetched_at": …, "items": [...] }`. It is the rail's only freshness
  key (§5); it is deleted when the rail is turned off.
- **One writer for the projection.** `write_root` writes four files in sequence and
  `append`/`replace` are read-modify-write; today two writers exist and a rule rail
  would be a third. The facade serialises every projection write behind one
  process-wide mutex.

## 5. Resolution and freshness

A **rule** rail is resolved like a tab page: `catalog::page(source, request)` for
page 0, then merged into the projection so every card can open. Two corrections to
the first draft:

- The projection gets a **per-rail primitive**: `collection::replace_feed(root,
  feed_key, items)` plus `collection::remove_feed(root, feed_key)`, and the key is
  `collection:<kind>:<source>:<catalog>-<sort>[;filters]`. `replace(kind, …)` (which
  drops by the `"<kind>:"` prefix) is **not** usable for this: it would take the
  tabs' pages with it, and a `collection:` key never matches it, so rails could only
  grow.
- Freshness lives in the rail's cache file, not in the app's catalogue epoch (that
  is a session counter, never persisted, and shared by an unrelated setting): a rail
  is refetched when its file is older than an hour, when it is missing, or when the
  collections setting changed. Turning a rail off calls `remove_feed`.

A personal rail needs none of this: it renders from the snapshot.

## 6. The page (`app/src/collection/console/watch_shelf.rs`, fork-owned)

> **As built (slice 2b, revised while implementing).** There is no `watch_shelf.rs`
> and no new seam: `console_shelves("shelf")` (`app/src/collection/console/sources.rs`
> → `personal_shelves`) returns the tab's rails — Continue watching, Watchlist,
> Favourites and the enabled collections — and the existing Shelves layout draws
> them, cuts and hints included. So there is no `ShelfEntry`, no `Failed` variant
> (a rail that cannot be resolved is absent, not empty: §10), no F-015, and one
> `Shelf` type named for the tab (`sources::Shelf`, not the provider's `Rail`). The
> titles come from the projection, which is where the shelf and the rails ride
> (§13), so cards draw through the cover chains like every other card. What follows
> is the design as first written, kept for the day a page of its own is needed.

Dispatched from the console's Shelves path — **three arms, not one**:
`render_shelves` → here, `shelf_pad` → here (navigation, activation), `shelves_hints`
→ here. That is a new deviation row (**F-015**) covering
`app/src/collection/console/layouts/{mod,shelves}.rs`, listed in `docs/FORK.md` and
in `docs/WATCH.md`'s editable-upstream list. The page never calls `console_shelves`:
`console_in_source` has no `"collections"` case and falls through to "everything".

The page draws a small enum, named `ShelfEntry` so neither `Shelf` (the tab) nor
`Rail` (the provider contract) is reused:

```rust
pub enum ShelfEntry { Continue(…), Personal { title: String, items: Vec<ShelfTitle> },
                      Provider { source: String, descriptor: CollectionDescriptor, items: Vec<Title> },
                      Failed { title: String } }
```

**Drawing and opening.** Cards come from the item's own art (`ImageRef::Url` +
`images.get_or_request`, as `episode_still` already does), not from the projection's
cover chains. Opening a title that the projection does not hold works because the
film page and the stream path are widened (both fork-owned): `watch_ensure_details`
and `watch_ensure_streams` take a `TitleRef` plus what the snapshot shows, and the
header/`watched_line` tolerate a missing `CollectionGame` (no minutes, no
last-watched). Without that, a watchlist entry for a title the last refresh dropped
would open as "This title is gone".

## 7. Actions

On the **film page**, rows 2 and 3 of the list are toggles (the row model already
supports them: `Row::toggle`/`Value::Toggle`):

- **Add to watch** / **In watchlist**
- **Favourite** / **In favourites**

`A` flips; the label swap *is* the state. Both are local writes: instant, offline.

**Removal** is not `X`: on the Shelves layout `X` is already the second of A's
actions, and on the film page it is Play with a hint that says so. Inside the
Collections tab, removal comes from A's second action opening the existing
confirmation dialog, and the tab's hint bar says which key that is.

## 8. Settings

Settings → Watch → **Collections**: one toggle per provider-declared collection, in
rail order. Two dependencies the UI must state:

- A collection can only be resolved while the **catalog source that answers its
  rule** is enabled (`catalogSources`); a rail whose source is off is absent, and
  the row says why.
- A provider that cannot list its collections (no key) makes listing *fail*, not
  return nothing: the row shows "add the key", not an empty list.

## 9. Deferred, each a slice of its own

1. **TMDB account** — the **sign-in and the account's own rails are built**
   (2026-11-16: request token → the person approves it in their own browser →
   `/authentication/session/new` → `session_id` and `/account`'s id beside the
   key; no password is ever asked for, see `crates/watch-tmdb/src/auth.rs`).
   `/account/{id}/movie/recommendations` and `/tv/recommendations` are rails the
   person turns on in Settings → Watch → Collections, like the catalogue rails:
   they are declared only while a session exists, marked `account` on their rule
   (`CatalogRequest::account`), and drawn on the first page. What remains
   deferred is the **write side**: `POST /account/{id}/watchlist`, `/favorite`,
   `/list`, and the sync below. Deferred by decision: requiring a TMDB account
   for "Add to watch" would make the button dead for most people, so the local
   file stays the truth until the remote is worth having.
   **Sync policy, corrected:** the local file is the offline truth; each write marks
   the title **dirty with a time**; a push resolves the IMDb id to TMDB's media id
   (`/find`, the reverse of the metadata source's use) and titles TMDB does not know
   stay local; a pull never clears the local file; a **removal writes a tombstone**
   (`removed_at`) so the next pull cannot resurrect it, and a tombstone is dropped
   once a pull confirms the absence. With no remote modification time available, the
   order is: push dirty first, then pull; a dirty title the pull lacks is re-pushed.
2. **TMDB franchises** — `belongs_to_collection` from the details we already fetch,
   then `/collection/{id}` for the other parts, declared as `CollectionKind::Items`.
3. **Local named lists** — `lists` exists in the model from the start, with `remote`
   reserved, so "Add to a list…" and a "Your lists" rail need no migration.

## 10. Failure modes

| Situation | Behaviour |
|---|---|
| No provider key (TMDB) | its listing fails and is caught: the Settings row says where the key goes, the rail is absent |
| A provider errors while a rail is resolved | that rail draws the fixed line; the rest draw |
| Offline | continue watching and local rails work; rule rails keep their cached file, or are absent |
| A personal title left the projection | the rail draws the snapshot; opening it asks the details layer by id |
| Library refreshed | `watch-personal.json` is untouched; only the projection changes |
| Two writers on the projection | impossible: the facade owns the only lock |

The facade's rule that a **failed provider aborts the library refresh and keeps the
last good library** is unchanged for the home; the tab resolves its own rails and
isolates their failures. That difference is deliberate and stated here.

## 11. Tests

- `watch-core`: `PersonalLibrary` round-trip; `add` idempotence and insertion order;
  `remove`; the key is `provider:kind:id`.
- `watch-state`: `watch-personal.json` round-trip **with unknown fields kept**; a
  corrupt file is the default and is warned once; the rail cache file's `fetched_at`;
  `replace_feed`/`remove_feed` touch only their key (a tab page and another rail
  survive).
- `watch-catalogs`/`watch-tmdb`: descriptors from a fixture (id, name, kind, the
  rule's source and media kind); a rule resolved through a fake transport; a source
  without a key making listing *fail*.
- `heronite-watch::collections`: `shelves(app)` order (continue watching, local,
  then enabled providers), empty rails hidden, a failed provider becoming
  `Shelf::Failed` without touching the others, a rail whose catalog source is off
  absent.
- App: the page draws the shelves in order and hides empties; a failure draws one
  line; removal goes through the dialog; the film page's toggles flip and persist;
  a snapshot title with no projection record still opens.

## 12. What the review changed

1. Personal rails draw from the snapshot and open through a widened film page — the
   projection cannot draw or open a title it does not hold. Rule rails still go into
   the projection, and `replace_feed` is what keeps them from growing forever.
2. The contract carries the source, the media kind and a `CatalogCtx`; a provider
   without a key fails its listing rather than declaring nothing.
3. Freshness is a per-rail file with a time, not the app's catalogue epoch; one
   writer owns the projection; `PersonalTitle` *is* `ShelfTitle`; the page enum is
   `ShelfEntry`; the seam is three arms and a new F-015; `X` keeps its existing
   meaning; and the tab is called **Shelf**, with *collection* kept for a rail.

## 13. Status (2026-11-15)

Landed, each its own commit:

| Commit | Step |
|---|---|
| `f4dc5c3e`, `69c50925` | the design, revised after review, and named **Shelf** |
| `bbc74a9f` | slice 1: `PersonalLibrary`, `<config>/watch-personal.json`, facade toggles |
| `492df34e` | slice 2a: *Add to watch* / *Favourite* rows on the film page |
| `c333357c` | slice 2b: the Shelf tab — Continue watching, Watchlist, Favourites; empty rails hidden |
| `8bd02c1a` | slice 2c: the shelf rides with the projection, so a kept title opens |
| `cf046b82` | slice 3a: `WatchCollectionSource`, TMDB's “Top rated”/“Popular” rails, the registry, `heronite_watch::collections::{descriptors,enabled,rail_with}`, `settings.collections` |
| `5c3cc9b1` | this status table |
| `7ebcb33b` | slice 3b-1: the enabled rails are resolved with the library, marked `collection:<id>`, and drawn after Favourites in the settings order; `fork/watch/rails::title` names a rule |
| `aaff2d9b` | slice 3b-2: the Settings → Watch → Catalog providers rows (desktop and console), writing `settings.collections` |
| `e4523e2b` | slice 3b-3: the four locales for those rows |
| `9a338ac2` | slice 3b-4: `a_rail_is_its_rules_page`, end to end through a fake that answers `/discover` and `/external_ids` |
| `40ed43d6`, `4a709b66` | the two reviews' fixes: a rail turned off (or no longer holding a title) leaves the library with it, nothing builds a transport on a render path, a corrupt `watch-personal.json` is kept as `.bak` |
| `9723587e` | **fix:** pressing *Add to watch* / *Add to favourites* on the film page wrote nothing — the page's handler swallowed `Outcome::Changed`, and the `watch-` arm it was believed to reach belonged to the games' page. The row id now lives in one `Flag` (drawn by the page, read back by the press), and a test walks row → A → flag → write |

**Slice 3b is landed.** What the implementation settles, for the next slice:

- **Where a rail is resolved.** In `heronite_watch::library`, i.e. the
  library refresh: the tab never asks a provider anything, and `enabled(app)` —
  declaring a rail — is free by contract (`descriptors` makes no request). The
  mark the refresh leaves (`collection:<id>` in `extra.watchCatalog`) is the rail's
  membership, read back by `fork/watch/sources::rail_marker`.
- **One mark per title.** A projection record carries one `catalog`, so a title in
  two enabled rails is drawn in the first (settings order) and the rail a person
  turned on outranks a catalogue page's feed key (a page can be replaced, a rail
  cannot). The per-rail primitive of §5 (`replace_feed`/`remove_feed`, key
  `collection:<kind>:<source>:<catalog>-<sort>`) is what lifts this.
- **Not done, and intended:** the per-rail cache file of §4 and its freshness
  rule (§5) — a rail is refetched whenever the library is, which is the same cost
  as the tabs' browsing rails. The `watch-collections/` files are still unbuilt.
- **Membership follows the rail's own page.** `collection::refresh` is handed the
  enabled rail ids and the ids whose source answered, which is the whole rule: a
  rail turned off keeps nothing, a rail that answered keeps only what it brought
  back (a title off its page leaves the rail, and the library unless another rail
  marks it), and a rail that could not be asked — offline, no key — keeps its last
  good titles instead of emptying. `remove_feed` (§5) is still unbuilt, so clearing
  a rail's titles waits for the next refresh rather than happening on the toggle.
- **Continue watching on the Shelf is not the theme's rail toggle.** The Settings →
  Watch → *Home rails* switch for "Continue watching" turns the theme's rail off on
  the Watch home; §2 makes it the Shelf's first rail whenever there is progress,
  and it hides itself when there is none.
- **`settings.collections` order.** A rail turned on joins the end (`toggled`),
  and reordering remains hand-editing the file, as §3 says.

Slice 4 (TMDB account, franchises, local named lists) is **out of scope** by
decision, and so is the `remove_feed`/per-rail-cache refinement above.

Each provider offers its own collections by implementing `WatchCollectionSource`
and joining `heronite-watch-catalogs::collection_sources()`: the tab, the refresh
and the Settings rows all ask that registry, and an id a build does not have is
skipped like every other settings list. The one place the app names a source is
the row that says whether its key is set (`fork/watch/settings::source_keyed`) —
the same place that already names TMDB's key.

### The account's recommendations are on v4

`/account/{id}/movie/recommendations` exists only on the **v4** root
(`api.themoviedb.org/4/account/{account_object_id}/movie/recommendations`); v3
answers 404, which is what the log showed. v4 takes `Authorization: Bearer
<v4 read access token>`, so:

- `Transport` gained `get_bearer` (`heronite-watch-core`), and `UreqTransport`
  sends the header; a transport that cannot send one says so instead of making an
  unauthenticated request.
- the token is a **second** value on TMDB's API page ("API Read Access Token (v4)")
  kept in the `tmdb` credential beside the key and the session, and written to
  `~/.config/hearthdeck/tmdb-access-token` by the bootstrap (optional).
- the two rails are declared only when a session **and** the token are both there,
  so there is no dead switch; they resolve on `/4`, and every other call stays on
  v3 with the key.
