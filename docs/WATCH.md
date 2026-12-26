# Watch (Stremio first) — implementation contract

Status: specification for Phases 0–5. `docs/FORK.md` owns the fork's
change-control rules; this document owns the Watch feature's definitions and
the rules that apply while building it.

> **Revision 2026-12-25 — Play goes on with the series.** Play (and X, and Play on a
> cover) starts the episode the series goes on with, and its button names it:
> "Continue S2E5", or "Play S1E1" for a series nobody started and for one watched to
> its end. The rule is `continuing::goes_on`: the episode left part-way, else the
> next one out, here or on the account, whichever was later. The episode the list is
> on is only what the card shows; A on an episode still plays that one. A play that
> ends and a mark both ask the rule again. A series nobody started opens on its first
> season, not on the specials.

> **Revision 2026-12-20 — the anime tab's details gain their two rails and the
> anime sources' metadata.**
> An anime page's **Community** and **Similar** cards were empty: AniList, the
> anime tab's main metadata source, did not read its `recommendations` or
> `relations`, and an anime page only asked AniList when a separate Metadata
> switch was on. AniList's one-title request now also asks `recommendations`
> (up to twelve, best rated first; its `rating` is the user count and a negative
> one is dropped) and `relations`; recommendations fill **Community** and the
> anime entries of relations — sequels, prequels, side stories, spin-offs — fill
> **Similar**. Cards are keyed `anilist:N` (the id the Anime tab keys by) and
> carry the source that gave them; the rail's library mark and its opened mark
> read `anilist`, not `simkl`. The same answer adds the episode length
> (`duration`) as runtime, the trailer as the L3 trailer, and the season and
> source as facts. An anime page always asks Kitsu then AniList (in that order
> when the settings list neither), the same exception Kitsu already had for
> episodes, so an anime catalogue's page is never left with empty rails. The
> addon protocol's `trailers` are now read too (Anime Kitsu's trailer reaches the
> page; an https address stands, a YouTube id becomes its page and wide stills,
> anything else is ignored). Details cache shape 6 refetches old answers once.
> Simkl's film rails are unchanged; the rail copy no longer names Simkl.
>
> **Revision 2026-11-29 — a screen keeps the order it was drawn in while pages
> land.**
> A catalogue tab asks for a page whenever the person nears the end of what is
> loaded, and every page landing reloads the whole library (the catalogue's
> records have to become `CollectionGame`s). Sorting the list from scratch on
> each of those loads moved every cover that sorted after a title that had just
> arrived — measured on one real session: fourteen reloads in twenty seconds
> while scrolling, the grid reshuffling under the person each time, so the
> controls felt like they fought the hand. The console layouts now draw through
> `layouts::DrawnOrder` (`app/src/collection/console/layouts/mod.rs`): the list
> is **append-only** for as long as its view is — a title already on screen
> keeps its place, what the reload brought joins at the end, and the sort is
> applied in full only when the person changes the view (sort, filter, search,
> tab) or a kept title's sort value moved it (something was played). Every
> layout draws through it — Grid, Cinema, Carousel, Spotlight, Wheel, Shelves,
> Xbox and the Dashboard — and the shelf rows through it too
> (`console/sources.rs`), because a catalogue page lands in all of them. The
> focus follows the **title**, never the index, in every layout
> (`layouts::FocusAnchor`), each shelf's focused cover included. A drawn order
> that shrank only clamps; it never re-sorts. The grid's "Loading more…" pill
> is gone: pages append silently instead of a notice pulsing over the covers.
>
> **Revision 2026-11-28 — the library's order is the backend's, and it is
> append-only.**
> The grid's default order (**Popular**) *is* the projection's order: the front
> end sorts only the explicit A–Z / Newest / Recently watched
> (`fork::watch::filters::retain_and_sort`). The defect was on the backend side of
> that rule — the projection's order was "whatever the last fetch happened to
> append". `collection::refresh` let a stored title keep its place only when a
> catalogue **page** or an **unreachable** collection rail marked it, so every
> title a live rail brought (the home shelves, Simkl's airing, the account's
> Continue watching) — or an *answered* collection rail — was dropped from the
> kept set and re-appended at the end of the library, in the feed's own order,
> which changes between two fetches. Measured on one real library: **100 of 468
> titles (65 of 305 series)** moved on every refresh, and a refresh runs at least
> every two minutes while the app loads the library.
>
> Now a title **the answer still carries keeps its place** (`kept` is given the
> answer's keys); only a title new to the answer appends, and a title the answer
> no longer carries leaves. The refresh says the three counts at `debug`
> (`kept in place`, `appended`, `left`), so a report of "the grid is shuffling
> itself" has a number to look at.
>
> **Revision 2026-11-28 — a cover is a picture a source gave, not a URL guessed
> from the id.**
> `art: c:stremio_stremio:tt33270279:540x810 could not be loaded: … images.metahub.space/poster/medium/tt33270279/img: recently failed` was not a
> malformed fetch: the shape (`images.metahub.space/poster/{size}/{imdb}/img`) is
> Stremio's own, and the host answers 307 to `live.metahub.space`, which returns
> **404** for an id Cinemeta lists but has no picture for — an unreleased show.
> The writer had fallen back to that id-derived URL because the catalogue preview
> had no poster (TMDB has none yet), while the metadata source's answer — Simkl's
> poster, or TMDB's backdrop — did. Three changes:
>
> - **A real backdrop is a cover.** `poster_of` now asks the poster, then the
>   backdrop, and only then the addon host's id guess — a 16:9 picture cropped
>   into a card beats a grey square. `art_background` keeps its own fallback.
> - **The metadata answer's pictures reach the card.** The library's build folds
>   the week-long details cache into each title (`Titles::fold_cached_art`: poster
>   and backdrop; a poster the catalogue gave always wins), and a page that has
>   just cached an answer writes it into the projection itself
>   (`library::adopt_cached_art` → `collection::adopt_art`, one read-modify-write
>   under the projection's lock, once per title) and asks the app to reload, so
>   the card stops drawing the guess without waiting for the rails' next refresh.
>   A field that equals the id-derived guess is treated as missing, which is what
>   lets a real picture replace it.
> - **A missing picture is not a failure.** The image loader now tells them apart
>   (`ImageError::AllFailed { missing }`): a 404, a page where an image should be
>   or bytes no decoder accepts is logged at `info` ("has no picture at its
>   source"), while offline, a timeout or a 5xx stays a `warn`. "recently failed"
>   in a message is the thumbnail cache's negative mark, not a stale URL.
>
> **Revision 2026-11-28 — a title kept from a tracker's list is a title to play,
> and every stream search says what it found.**
> A watchlist Simkl brought arrives as a bare snapshot (the shelf keeps the
> provider as provenance, and a list entry has none). The projection read "no
> provider" as "no source here has it", so the title was written as an
> `imported` placeholder — greyed, and refusing to play with "Not currently
> present in any available stream source" — although the stream addons have it.
> That is how **Stranger Things** (tt4574334) showed no stream while an older
> series was certainly there. The production projection now stamps the build's
> stream provider on every kept title whose id is an IMDb id, the same stamp a
> catalogue puts on everything it lists (`metadata::related_title`); a
> placeholder stays bare, because it *is* the import saying the library lacks the
> title. An id in another provider's space (`kitsu:42`) is left alone: only that
> provider's API can ask for it.
>
> The search is also visible in the log now. `watch::playback::streams` logs one
> line per ask — **info** with the count when addons answer, **warning** when
> none offered a stream, and **warning** when the provider refused or could not
> be asked — and the Stremio provider adds `debug` detail per addon (asked, does
> not serve the kind, does not serve the id, no transport, how many streams) plus
> a summary of offered versus playable after the picker's filter. A placeholder's
> page no longer asks its `imported` runner at all (it said "turned off in
> Settings → Watch → Sources", which was not what was wrong with it); its
> streams tab says "No streams found for this title."
>
> Two logging defects were why none of that could be seen. The found line was
> written only for films. And `log_enabled` counted a target as ours when it
> began with `heronite`, while this binary's own records are `hearthdeck_hero::…`
> (the fork's name): every `info!` and `debug!` the app crate writes — the stream
> search's, a detail fetch's, an image load's — was filtered as third-party
> chatter, leaving only the hand-named `target: "heronite_app"` records and the
> warnings. The binary's crate name is now ours too (`APP_CRATE`, from
> `module_path!`), so its records reach `hearthdeck-<date>.log` at the chosen
> level.
>
> **Revision 2026-11-28 — a catalog page no longer moves the grid, and a Watch
> filter is kept by name.**
> Three causes behind the grid jumping while a catalog pages in, all in the
> console's own code. The "Loading more…" caption took a row of room from the
> scroller and gave it back **twice per page**, so the scroll area resized under
> the person; it now floats over the grid and takes no room. The focus was kept
> by index, so any rebuild could re-point it; it is kept by **title key** — a
> title that survives the rebuild keeps its highlight (a fresh filter still
> starts at the top). And the Watch grid's genre and provider were indices into
> a list that grows as pages land, so a page could silently change the chosen
> genre and the grid's contents with it; both are kept and applied **by value**
> now. The chips also name the order they apply again — the Watch row still had
> the older, shifted labels (Popular missing, "Year"/"Recently watched" against
> A–Z/Newest) — and cycle the Watch filters instead of the games' hidden ones, so
> a press on Genre or Provider does what its label says.
>
> **Revision 2026-12-23 — every arrangement scrolls, the stills open, and a
> related title says its name.**
> In **Tabs** the details card stood in a plain block, so it grew to its content
> and nothing in it scrolled; it is now as tall as the page leaves it. The wheel
> and the right stick also move the stream list, the episodes beside it and the
> sheet's rows. On **Hero**, and past the last row of a **Sheet**, scrolling down
> opens the Full page, and B there goes back to the arrangement instead of
> leaving the title. In Tabs ◀ walks a grid's cards (it always jumped to Streams)
> and ↑ from the top reaches the marks.
> The stills are always the **Images** card, however few they are: no row in the
> details any more. The pad walks the grid and A (or a click) opens the still
> over the window, where ◀ ▶, the bumpers, the wheel or the two arrows browse and
> A, B or a click closes. TMDB's are asked for at `w1280`, so an enlarged one is
> sharp, and the details cache shape is **8**.
> A card of **Community** and **Similar** always carries its name, also in a
> theme that hides its tiles' names. The grid measures the room its own
> arrangement gives it (it used Stage's everywhere, which ran out of the panel in
> Stage Wide and left Tabs half empty) and the cards take the whole row, up to a
> quarter wider than the theme's. A click acts on the card or mark itself instead
> of replaying the presses that lead there.
>
> **Revision 2026-11-28 — the film page's stills: a row in the details, a card
> of their own when there are many.**
> Metadata now carries a gallery: `TitleDetails::images`, filled from TMDB's
> backdrop set (`w780`, English and untagged, twelve at most) and merged as one
> source's set. The film page draws one to three stills under the overview in
> **Details**; with four or more an **Images** card joins the tab bar
> (Details · Streams · Images · Community · Similar), a grid of two columns
> (one on a narrow panel) that scrolls with the right stick and ↑ ↓ as the
> details do, while LB / RB skips it entirely on a title with three or fewer.
> The details cache shape is **5**, so an answer from before the gallery asks
> again instead of staying pictureless for a week. Cinemeta and Simkl carry one backdrop, not a set, so they add none.
>
> **Revision 2026-11-28 — an empty picture is no picture, and a name that is
> only the id is no name.**
> Two records from Stremio's datastore produced cards that read
> `stremio:tt35538033` with the details and the backdrop but no cover. The
> datastore item carried `poster: ""` — not `null` — so `Title::merge` kept it
> as art and the addon-host fallback in `record_of` never ran; the same record
> spelled the id as its name, so the first non-empty name won and the
> catalogue's and Simkl's real names never filled it. `Art::fill_from` now
> treats the empty string as missing (a later source's poster and backdrop fill
> it), `Title::merge` treats a name equal to the id as missing, `record_of`
> filters empty art before the metahub fallback, and Stremio's progress write
> names its record from the library's title (`WatchProvider::write_progress`
> takes it), repairing an existing record whose name is its id. Existing
> projections heal on the next refresh; no re-import or re-play is needed.
>
> **Revision 2026-11-28 — Simkl's access token is refreshed before it expires,
> on every path.**
> Simkl's access tokens live seven days. Only the **tracker** asked for a fresh
> pair; the **import** (`SimklPull`) sent the stored token as it was, so a week
> after signing in every scheduled pull failed with `HTTP 401`
> (`simkl: the pull failed: Simkl activities: … HTTP 401`). The rule now lives
> once, in `heronite_watch_simkl::auth::session_tokens`: a token within 24 hours
> of its `expiresAt` is traded for a new pair through `/oauth2/token`, and the
> pair is written back beside the client id, so the pull, the tracker and the
> next start all take it. `WatchSync` also gained `reauthenticate` (`false` by
> default): the import replaces the session once when a call is refused with a
> 401 and asks again, because a token can be revoked before its stamp says it
> ran out. A refresh Simkl refuses surfaces as "sign in again", never as a bare
> 401. The app's `simkl_sign_in::tokens_fresh` delegates to the same function,
> so the two paths cannot drift apart again.
>
> **Revision 2026-11-28 — a theme brings one tab of everything, not a Library
> grid beside it.**
> Every preset that ships with the console carries two tabs at `all`: `Home`
> (or `Games`) and `Library`, a grid of the whole library. Presented in Watch,
> both survived: the theme's home drew the space's rails and the Library tab
> drew the same titles as a grid, beside the `Movies` and `Series` tabs
> `present` adds — a page nobody pages. Taking a theme in Watch now keeps only
> the **first** tab of everything (the theme's home) and lets the catalogues
> fill the rest. It lives in `space_theme::present`, so a theme is still taken
> whole when it is chosen, and `validate` is unchanged — it only removes what
> the space cannot draw, so a second "everything" tab a person adds by hand
> survives the next load; only the one a preset brings is dropped as the theme
> is taken. No upstream file is touched: `present` is fork-owned, and a preset
> itself keeps its two tabs for the Games space.
>
> **Revision 2026-11-21 — the rails' grid is measured from the panel, and
> centred in it.**
> A rail measured its columns from the window and then subtracted the page's
> margins, so it never took off the space a theme's menu Rail keeps on screen
> (`MenuStyle::Rail`, as Hub draws it): the panel was believed wider than it is
> and the grid claimed a column the panel could not hold, so the last column ran
> over its right edge and a focused card grew out of the panel with it. The room
> now comes from `layouts::body_width` (the body's width, the Rail taken off),
> the same measure every other layout uses; a row holds the tiles that fit it
> and comes down to one rather than running over, and every row is the width of
> a full one and centred — a short last row included — so the covers sit in the
> middle with room on both sides for the focus's growth.
>
> **Revision 2026-11-20 — the film page gains Simkl's two lists: Community and
> Similar.**
> Simkl's detail record carries two lists the page had nowhere to put:
> `similar` (what its catalog calls alike — nine titles) and
> `users_recommendations` (what people recommend alongside it — up to twelve).
> Both now ride the metadata answer as `TitleDetails::similar` /
> `recommended`: cards keyed by the IMDb id the rest of Watch resolves titles by,
> with the name, the kind, the year, the poster (`_m`, portrait) and the fanart
> (`_medium`). Two sources' lists merge one card per title in source order, so a
> second source can only add. The film page shows them as two more cards in its
> tab bar, beside Details and Streams. LB / RB walk all four cards and wrap; each
> card opens at the top of the panel it shares.
> A rail is a **page, not a shelf**: the tiles fill the panel row under row and
> the panel scrolls (the right stick, or the pad moving between rows), which is
> what a twelve-title list needs — a single strip showing three of them was a
> strip that hid nine. The grid's shape comes from the panel's width and the
> tile's, and one function holds the arithmetic both the drawing and the presses
> use (`rail_step`): ◀ ▶ walk a row, ▲ ▼ a row at a time, ◀ on the first card or
> ▲ on the top row goes back to the title's list, B as anywhere does the same,
> and A opens the title under the pad. A click routes through exactly those
> presses.
> Each card is **the app's own tile** (`console/tile.rs`, `console_tile`), not a
> card this page invented: the theme's shape and size (`console_tile_size`, so a
> portrait, square or wide tile all work), its corners, its focus effect (ring,
> glow, lift or underline), its title placement (below, in a bar, or only while
> focused) and its badges. A tile is drawn by a **library key** — its art comes
> from the library's cover chains, its name and state from the `CollectionGame` —
> so a rail's titles are **kept in the library**, exactly as a catalogue page's
> titles land, and the page reloads once, which is what gives every card its art.
> The keep is **lazy and scoped**: it runs the first time a rail is shown (a
> person who never opens Community or Similar never pays for its titles, and a
> trailer press on a cover adds nothing), and the set wears the mark
> `simkl` / `related:{imdb of the page}`. The next page's keep **replaces** the
> previous page's set (`collection::replace_scoped`), so the library holds one
> page's recommendations at a time instead of growing with every page ever
> looked at; a title that also carries another feed's mark is left alone, because
> it belongs to that feed.
> The mark is not decoration: the library's refresh **drops** a title no mark
> names (no mark means "what the sources answered just now", which these are not),
> and a catalogue page's replacement only removes the feed keys of its own kind.
> The mark is also what the card's origin line reads ("Simkl"). Until the reload
> lands a rail says "Loading titles…" rather than drawing empty boxes; the keep is
> asked once, not once per frame, and the page waits for the load it asked for
> (`rails_waiting_reload`, cleared by `apply_loaded`, which logs how many of the
> rails' titles came back).
> Two rules keep a title from vanishing under the person. The scoped replacement
> **never** drops the title the page is open on (it is usually one of the last
> page's recommendations), and pressing a rail's card **adopts** it: its mark
> becomes `simkl / opened`, which no replacement owns — not the page's scratch
> feed, not a catalogue's — so a title the person opened stays in the library
> (`collection::adopt`, `catalog::adopt_related`). Without those two, opening a
> recommendation marked it for deletion by its own page's keep and the screen read
> "This title is gone".
> `heronite_watch_state` and `catalog::keep_related` are tested for all three
> rules: the keep outlives a refresh, a catalogue page leaves it alone, and the
> next page's keep takes it away — and that the kept titles come back as games
> from the load the screens use, which is the line that fails when a rail can only
> say "Loading titles…".
> Everything on the way is logged under the `heronite_app` target at **info**
> (stderr and the app's `hearthdeck-<date>.log`, `RUST_LOG=debug` for more): what
> the details answered (how many similar / recommended), that a keep was asked for
> and how many new titles it wrote and where, that the press opened a title (or
> had to keep it first), and a **warning** when the keep fails or a pressed title
> never reaches the library. `RUST_LOG=debug` adds the per-step detail (the keep's
> latch, how many keys a render is still missing, the tile size and columns); the
> file is the launcher log under the data folder's `logs/launcher/`.
> Two things the source decides. A title with no IMDb id cannot be a card (it
> could not be opened here), so those rows are left out. And Simkl answers
> `users_count: 0` and `users_percent: null` on **every** recommendation it
> sends today: the count is parsed and kept with the card, but nothing is drawn
> from it — a tile's own line is the theme's (the year is in the title's data,
> the count would have been a caption of this page's invention). Both kinds get
> both lists; a list that is empty says so in words rather than drawing an empty
> grid.
>
> **Revision 2026-11-20 — Simkl as a catalog: what airs, and the pictures fixed.**
> Simkl is a **catalog source** beside Cinemeta and TMDB, and it is the one that
> needs neither a key nor an account: it browses `data.simkl.in/calendar/v2/
> tv.json`, the rolling schedule behind `simkl.com/tv/airing/`. That file is
> exempt from both of Simkl's limits (the daily allowance and the per-second
> rate), so browsing it spends nothing of the person's quota and works signed out.
> The live endpoints that page calls were deliberately **not** used: `/tv/airing`
> is uncached and needs the person's token under AUTH V2 — Simkl's own reference
> sends high-traffic clients to this calendar file — and `/genres`, `/best` and
> `/search` are counted per user, the genre ones answering a thin row.
> **One catalog**: "Airing on Simkl" on the Series tab, with the filters the airing
> page has (`network`, `country`, `genre`, `year`), search across a show's name,
> network, country or genre, and four orders (what airs next, IMDb rating with a
> 50-vote floor, premiere year, name). Settings → Watch → Sources → **Catalogs**
> gained a `Simkl` switch (off, like every source, until chosen). The
> Most-Watched, by-genre and DVD catalogs this source first shipped with are gone:
> the airing page is what it is for. One page can be a whole ~2.5 MB file, so the
> catalog transport keeps up to 8 MiB — and the screens now ask the catalog facade
> (`catalog::replace` / `catalog::more`), which builds that transport itself: they
> used to hand it the app's default one, where such a file was cut at a megabyte.
>
> The airing catalog's shape comes from the file. It keeps the schedule apart from
> the shows (`calendar` lists every airing, `metadata` describes each show once),
> so the rows are the shows, joined on the nearest airing. The filter row offers
> the busiest thirty of Simkl's 415 networks and 60 countries — a row the panel
> cycles cannot hold hundreds — and the rest are reached by search; genres are
> all of them, minus the adult and gameplay ones a general-audience app leaves
> out. Two properties of the source show here: the window is about a month, so
> this is "what is on now", not every show a network ever made; and a row without
> an IMDb id cannot be played, so it is dropped — 325 of the 1,572 shows today,
> about a fifth. The calendar carries no `overview`, so a card's description comes
> from the metadata source, like every other listing. One download of ~2.5 MB,
> kept by the source for the run.
>
> Two corrections ride along, both from reading the providers' own references.
> **Simkl's images**: the cover was `_w`, which is a **600 × 338 landscape crop**
> meant for banners — a poster stretched into a portrait tile. A cover is now
> `_m` (340 × *, medium portrait) and a background is fanart `_medium`
> (1920 × 1080), in the catalog and the metadata source alike; episode stills stay
> `_w`, which is right for 16:9. **TMDB's adult row**: `include_adult` is a yes/no,
> so the row is one too — **Hide** (the default, and what a missing choice means)
> or **Show**, never an "All" that would be a second name for Hide. The panel's
> **required** filters lost their empty step to make that visible: a required
> filter shows one of its values, and its arrows appear only when there is more
> than one to pick (Cinemeta's `year` reads the same way now). Measured against
> the live API, Show admits nine more titles out of fifteen thousand, so the row
> is a switch for the people who want it rather than something that changes a
> page's character.
>
> **Revision 2026-11-20 — the catalog stops moving under the person scrolling.**
> Loading a page reloaded the library, and loading the library re-fetched every
> rail: a live rail answers in another order seconds later, so titles already on
> screen moved while the person read them. Two changes, both in the space's own
> code. A page landing still reloads the file, but the rails refresh at most every
> two minutes — at once when the set the person turned on changes — so scrolling
> costs a page request, not a rail refresh per page. And a refresh now keeps the
> order the file already has: a title on screen holds its place, the fresh
> observation only updates its card, and what is new is appended. The sort chip
> also starts saying what it does: the Watch grid's orders are **Popular** (the
> order the feed sent), **A–Z**, **Newest** and **Last played** — it had lost
> "Popular" and slid the other three labels by one.
>
> **Revision 2026-12-06 — a library load never asks the network.** The load
> (`heronite_watch::library::library`) only reads the projection, after folding
> in the person's own marks when `movies.json` changed — a mark no longer
> re-fetches every rail to show itself on the grid. The rails refresh is a job of
> its own (`refresh_if_due`, run by `app/src/collection/watch_jobs.rs` with the
> import pull): asked every few seconds while Watch is on screen, it fetches when
> the two-minute window passed or the rails turned on changed, and reloads when
> it wrote. Catalogue pages that land together cost one reload (a 250 ms settle in
> `watch_catalog.rs`), and so do titles adopting their art.
>
> **Revision 2026-11-20 — a card says where a title comes from, and dims what
> cannot be played.** A catalogue stamps every title it lists with the provider
> that would resolve a stream (Stremio), so every film read "Stremio" — in the
> film page's facts, the Grid's fact line and the tile's strip — and none was
> ever dimmed, because the record looked installed. The listing source now
> travels in the projection (`extra.watchSource`) and is what those places read:
> a film says **Cinemeta** (or **TMDB**) and gains **Stremio** only once a stream
> is known to exist; a title Stremio's own account brought says Stremio alone.
> The stream answer is the only proof, so the page's own probe — the fetch it
> already makes when a film opens, and Play again — is recorded in `streams.json`
> beside the projection: empty is `Unavailable`, anything else `Available`,
> trusted for a week. A film the probe found empty is dimmed whatever "Grey
> uninstalled games" says ("no source here can play it" is information, not
> decoration) and its facts line loses the provider. Series are judged per
> episode, so only films are marked from a probe. **No extra request is made**:
> the grid catches up on its next load, and the open page updates at once from
> the answer it just received.>
> **Revision 2026-11-20 — what a Watch card says, and what "New" means.** The
> chip under a cover was the games' playtime: it read "Not Played" under a film
> whose provider counted no minute (`timeWatched` stays 0 until Stremio counts
> one) while the same record said "Last watched 3 days ago". The chip is Watch's
> now — the watched time when there is one, else "Watched", "In progress · 40%"
> or "Not watched" — and it reads the provider's position and flag
> (`timeOffset`, `duration`, `flaggedWatched`), which the projection keeps in
> each record's `extra` beside the release day and the runtime.
>
> "New" no longer means "the first load saw it" (on a catalogue that is every
> title at once): it means a release from the last **week**, from the date the
> source gives. The console layouts follow — in Watch the Grid's side panel, the
> Spotlight cards, the Dashboard pick and the Wheel say **Last watched**, the
> watched time and the length instead of a game's "Last played" and How Long To
> Beat, which is not even asked for a film. The length is named for what the
> sources give: a film's **Runtime**, and for a show its **Episode runtime** —
> sources never give a whole show's. A series also gets **Time to binge**, every
> episode it lists at that length (the count is the merged metadata's, so it
> arrives with that answer). They ask the **merged metadata** for the title they
> rest on — the same week-long cache the page uses, debounced with the background
> art — and print its genres and length when the answer arrives; until then the
> catalogue's own values stand, so a card is never empty while the sources are
> being asked. Genres are back: a catalogue entry spells the list `genre` as
> often as `genres`, and only the second was read, so every film arrived bare.
>
> The mark icons now say what they are: the focused one draws its label beside
> the row (it leaves with the focus, the icons do not move), and the watched
> mark names the episode the card shows ("Mark S1E2 as watched"). The trailer's
> hint reads **`L3 · Play trailer`**: it plays it, and "watch" was the
> collection's word for a film.
>
> **Revision 2026-11-19 — the details panel reaches the page's top edge, and the
> marks are icons.** The page's right column was 65 % of the screen: the cover
> and the title took a band *across the whole page* above both columns, and a
> 1080p window left the details card ~710 px tall, so the facts scrolled. The
> header no longer spans the page: it keeps the top of the left column (cover,
> title, facts, watched line — 560 px), and the details panel, alone in the
> right column, now runs **from the page's top edge to its bottom** — ~1000 px
> at 1080p and ~640 at 720p, against ~710 and ~350 before. Nothing else about
> the page changes shape: the list still sits under the title over the art, the
> backdrop is the same, and the panel is the card it always was.
>
> The watched / watch later / favourite controls are no longer text rows in the
> list: they are a **row of round icon buttons** under the title (a tick, a
> bookmark, a heart): the two flags fill theirs while on, the tick stays a tick
> and its tint says which way — the good green, the console's accent, the games'
> star. ◀ ▶ move along the row, A presses one, ↑ from the
> first row of the list reaches it and ↓ (or B) goes back; a click on one makes
> exactly those presses (`mark_route`, tested per pane), so a click and a press
> cannot disagree. The label each mark shows is still the state itself (`Add to
> watch` / `In watchlist`), as a tooltip, and A's mark writes through the same
> `Flag` the shelf file owns.
>
> **Watch later gets a shortcut: R3 (the click of the right stick)**, from
> anywhere on the page. L3 was already the trailer's, so the right stick's click
> is the free one — `watch_later_hint` names it (`R3 · Watch later`) and
> `watch_later_press` takes it, one function per direction. An imported title has
> no local record to mark: it has no hint, and the press says why
> (`Not currently present in any available stream source.`) instead of writing
> nowhere. The press is a console one in the whole input stack: SDL and gilrs
> report the right thumb click, `Pad::R3` carries it, `R` is its keyboard key,
> and `Btn::R3` draws `RS` / `R3` in the hint bar.
>
> **Revision 2026-11-27 — the console's own notification, not a fork-made
> alert.** The page's messages ("Opening the trailer…", "Starting the Stremio
> service…", "No streams found for this title.", its refusals) went through the
> collection's desktop toast — a card at the bottom of the window that console
> mode inherited rather than chose. Upstream's console mode has its own
> notification: the top-right corner card a background task's toast uses
> (`collection/console/activity.rs`: a queue of three, an icon disc per tone, a
> life of 3.5 / 5 / 8 s for started / done / failed). Every Watch message now goes
> through `watch_notify`, which hands it to that card while console mode is on
> (`console_notify`) and keeps the desktop toast on the desk, where a window puts
> one. A message never says "started" — it has no progress — so it takes the
> informative or the failing card; the two are the same ones a task ends on, and
> they share the queue, so a burst cannot fill the corner.
>
> **Revision 2026-11-27 — the no-source grey shows, and a coverless card gets a
> cover.** The grey never appeared because four of the five F-019 sites ANDed the
> fork's rule with upstream's "not installed" gate: a film whose stream probe came
> back empty is `is_installed: true` (its record is fine, it just has no stream),
> so `dimmed && !installed` was always false. All five sites now call one rule,
> `sources::greyed(theme_switch, installed, dimmed)` — the theme's switch only
> decides the *not installed* reason (`docs/FORK.md` F-019) — and a title with no
> art at all fades instead of greying a picture it has not got. Only movies whose
> page was opened or played are probed (`streams::note`), and a series' answer is
> one episode's, so most cards stay `Unknown`: the probe is recorded where it
> runs, and every search says what it found since the 2026-11-28 revision below
> (`info` with the count, `warn` when no addon offered a stream).
>
> The coverless cards were records named without art: Stremio's list entries and
> Simkl's watchlist placeholders arrive bare. `record_of` now falls back to the
> addon's own host, `https://images.metahub.space/poster/medium/{imdb}/img`, so
> every record with an IMDb id draws a cover; a source's own poster still wins.
> Every image failure is now logged at `warn` (it was `debug`, invisible at the
> default level) with the loader's per-candidate reason, once per picture.
>
> **Revision 2026-11-27 — the two shelf flags work on every title, and a press
> reaches the providers.** Two bugs met here. The first was in the pull: Simkl's
> `date_from` narrows `/sync/all-items` to the rows whose activity moved, and the
> reconcile read that delta as if it were the list — so a watchlisted title with
> no recent activity on the account was "removed there" and taken off the shelf,
> which is how a full watchlist emptied itself on 2026-11-19 (`docs/WATCH-SYNC-RULES.md`
> now states the precondition). The second was that a press wrote the list and
> nothing else: no decision, so the reconciler could not tell the person's add
> from the pull's stale `out`, and nothing was ever sent.
>
> Now: a press writes the list **and** the decision (`origin: Local`) in one
> `watch-personal.json` write, and a forced pull a moment later
> (`import::tick_now`) derives the `PushAdd` / `PushRemove` from that ledger and
> delivers it to the provider it was found against (since 2026-12-22; never to the
> other trackers, `docs/WATCH-IMPORT.md` §10) — local first, then the provider,
> with no second outbox. Presses are never lost and never pile up: two pulls for one
> provider never run at once, and the presses made during a pull share the one
> that waits behind it. A tracker
> that cannot answer now reads the same ledger next tick. The pull also asks for
> the **whole** listing whenever a list's own activity stamp moved, so a removal
> there is still found; `CURSOR_SCHEMA` is 2, so every existing cursor refetches a
> baseline once and the emptied lists come back.
>
> And the two flags no longer need a local record: **a title only a provider
> knows** (a greyed placeholder) draws the bookmark and the heart, and R3 keeps
> it. Only the watched tick stays off — it writes a progress record, and there is
> none to write. The row's shape is now decided by one function, `watched_mark`,
> that the render and the pad both call, so a press lands on the icon it shows
> even when the watched mark is not drawn.
>
> **Revision 2026-11-19 — the trailer moves to L3, on every screen.** Y was the
> trailer's on the film page, but Y is the list's search: one press cannot be two
> things, and a person who learned the trailer on the page could not play it
> from the grid. The trailer now answers to **L3 (the click of the left stick)**
> everywhere — the film page's hint bar reads `L3 · Play trailer`, and the
> covers of every layout in the Watch space carry the same hint and play the
> focused title's trailer. A cover never opened the page, so the press asks the
> metadata sources for the title's details first and plays the trailer with the
> answer; a title without one says `No trailer for this title.` X keeps starting
> the title, and Y keeps the search.
>
> Also: **TMDB's sign-in on a TV no longer opens a browser.** The settings page
> opened the approval page on the host *and* showed its QR, which took the
> screen away from the panel the person was looking at. Console mode shows only
> the panel; a desk still opens the browser, having no panel over the page.
>
> **Revision 2026-11-18 — the Trailer tab is gone; Y is the trailer.** A third
> card was the wrong shape for a thirty-second video, so the film page is back to
> two (Details, Streams) and the trailer moved to the **hint bar**: while a
> metadata source has a trailer for the title, the bar reads `Y · Watch trailer`
> and **Y (the triangle)** plays it in mpv (nothing recorded — no progress, no
> session, no tracker event). **X keeps the list's meaning**: it starts the title,
> as the list's X does. The press and the label come from one function,
> `trailer_hint`, so they cannot disagree.
>
> A trailer is resolved at **full HD at most** (`PlayRequest.quality`,
> `Quality::AtMost(1080)`): mpv hands the page to yt-dlp with a format that takes
> **H.264 first** (`bestvideo[height<=1080][vcodec^=avc1]+bestaudio`, then its
> best at that height, then anything). H.264 is the 1080p codec nearly every GPU
> decodes in hardware; the page's own pick for that height is VP9 or AV1, which
> a machine without those decoders plays in software and stutters on. A film
> keeps `Quality::Best`.
>
> Two fixes for the stutter that came with the resolution cap: **every session
> now passes `--hwdec=auto-safe`** — mpv's own default is `--hwdec=no`, so all
> decoding ran on the CPU — and the trailer format is H.264 first, as above.
> Starting a trailer now **says so** (`Opening the trailer…`): yt-dlp resolves
> the page before the first frame, and a silent press looked like a missed one.
>
> **Revision 2026-11-18 — a trailer's still is wide, and never cut.** The card
> shows the trailer's picture whole: the sources offer **wide (16:9) stills, best
> first** (`Trailer::stills`, e.g. YouTube's `maxresdefault` → `hq720` →
> `mqdefault`), the loader takes the first that arrives with `Fit` (no crop) and
> the page draws it with `Contain`. The old `hqdefault` is 4:3 with black bars
> baked in, so cropping it to a banner cut the picture — that was the "broken"
> look. The details cache schema is 3, so a week-old answer with the 4:3 URL is
> fetched again.
>
> **Revision 2026-11-18 — Simkl metadata resolves through `/redirect`, and
> nothing is on by default.** `/search/id` is Simkl's *search*, and AUTH V2 puts
> search behind the account's token — a signed-out machine got **401** and the
> merge silently lost the source. The docs' own recommendation is cheaper and
> token-free: `GET /redirect?to=simkl&imdb=…` answers a `301` whose `Location` is
> the Simkl page (`simkl.com/tv/17465/…`); read the header (never follow it), take
> the id and the catalog from the path, then ask the Cloudflare-cached record
> endpoint. That needs one new transport primitive, `Transport::get_location`,
> implemented by `UreqTransport` with `max_redirects(0)`. Search is gone from the
> metadata source entirely.
>
> Also: **the sources start empty.** Catalogues, metadata and trackers are all
> `[]` on a fresh profile — the person turns on what they want in Sources, and
> some, all or none are all valid states. The one exception is the media provider
> (`stremio`), because it *is* the space: its account, its rails and its streams.
> And a manual mark now confirms itself with a toast ("Marked as watched"),
> because a row that flips silently leaves a person pressing it twice.
>
> **Revision 2026-11-18 — a trailer tab, from any metadata source.** The details
> card gained a third side: **Trailer**, offered only while a metadata source
> brought one — the page asks the merged `TitleDetails`, never a particular
> service, so TMDB or Cinemeta can supply it the day they fetch videos. The field
> is neutral (`trailers: [{ name, kind, url, thumbnail }]`); one source's list
> wins as a whole, no half-lists stitched. Simkl supplies them today: its
> `trailers` array (YouTube ids, in its own order — English first, trailers
> before teasers) becomes a page (`youtube.com/watch?v=…`) with the video's still.
> LB / RB cycle Details → Streams → Trailer; **X plays it in mpv**, the same
> player a title uses (and A does the same for a couch), leaving nothing behind —
> no progress, no session, no tracker event. mpv resolves the YouTube page through
> `yt-dlp`, which the bootstrap installs (`pacman -S yt-dlp`); pressing X again
> stops it, and a stream already playing has to stop first. The addon protocol's
> meta still reports none, and a title with no trailer simply has two tabs.
> Three things make the tab reliable: the cached details carry a **schema**
> (`details::SCHEMA`, 2 as of the trailers), so an answer written before the field
> existed is fetched again instead of hiding the tab for a week; the machine's
> own credentials (`tmdb-api-key`, `simkl-client-id`) are **adopted when details
> are asked**, not only when Settings opens, so a page is not left without the
> source just because nobody visited that page; and a metadata source that cannot
> answer now says so in the log instead of vanishing from the merge.
>
> **Revision 2026-11-18 — the settings split: Accounts and Sources.** The
> Providers page had grown into two pages' worth of questions — *"who am I signed
> in as?"* and *"what feeds the tabs and the film page?"* — so it is now two
> sections. **Accounts** is sign-in and nothing else: Stremio's link, TMDB's
> session, Simkl's sign-in, each with Sign out (and no "Forget": clearing the
> app's credential is the bootstrap's or the file's job, not a button a person
> presses by accident). Cinemeta has no account, so it has no card. **Sources**
> is four short groups, one switch per thing, named after the thing itself:
> **Streams** (`Stremio`, plus "Stop the service after watching"), **Catalogs**
> (`Cinemeta`, `TMDB`), **Metadata** and **Trackers** (`Simkl`). A metadata
> source's switch *is* its priority — one value per source, `Off` or `1`..`n`,
> changed with ◀ ▶ in console mode and a select on the desktop; the list order is
> what the details page follows, no move rows, no second "not used" list. The
> details cache keys include that order, so changing a place refetches. Switching
> a **tracker** on is its first sync: the finished history already on the machine
> goes over (with its own timestamps) and only what happens afterwards is sent;
> its line under the switch says what is waiting, or the last fault, and the
> titles Simkl could not match. The file gained `streamProviders` (default
> `["stremio"]`): off refuses that provider's streams and nothing else — its
> account and rails stay. The section answers to `sources`, `streams`, `catalogs`
> and `catalog`; the last one no longer opens Providers.
>
> **Revision 2026-11-18 — trackers: what is watched leaves the machine, after the
> fact.** Watch's history is local and stays local: `movies.json` and
> `watch-sessions.json` are written first, and a **tracker** (Simkl, the only one
> so far) is a follower told about it afterwards. `docs/WATCH-TRACKERS.md` owns
> the contract; the shape is: an event (`watched`, `in progress`, `un watched`)
> about a title or one episode goes into the **outbox** (`watch-tracking.json`)
> when a tracker is enabled, and a background drain delivers it when the network
> lets it — at the end of a playback, after a mark, at sign-in, when Settings →
> Watch → Providers opens, or from **Sync now**. The outbox folds the newest
> state of the same title/episode, retries a temporary fault on a 1/5/30-minute
> schedule, stops retrying a title Simkl cannot match (and says which), and is
> pruned once every enabled tracker has it. A tracker never blocks a playback.
>
> What a screen shows about progress gained a third state: **unwatched**,
> **in progress** (the half mark, and "In progress · 40 %") and **watched** (the
> tick), derived from the position, the length and the `finished` flag — 70 % is
> watched, one minute is the line where watching starts. A series counts its
> episodes ("3 of 8 episodes watched") instead of claiming to be watched when its
> few records are finished, and each episode record keeps its `season` and
> `number` so a tracker is never handed a provider-shaped id. A mark can be made
> by hand — on a film, and on the picked episode — writing the same record a
> playback would and queueing the same event.
>
> Simkl receives a finished film or episode as `POST /sync/history` stamped with
> **when it was watched**; an un-marked one as `/sync/history/remove`; a title
> left part-way as `POST /scrobble/stop` with its progress — a **paused
> playback**, which is Simkl's own "continue watching", because its history has
> no notion of half a film. Every request carries `client_id`, `app-name` and
> `app-version`, and the person's token as a bearer — and **no id is looked up
> first**: Simkl resolves `imdb` (with `title`/`year` as the fallback) on every
> write, so a `/search/id` round-trip would only double the quota. Requests go
> one at a time, because of Simkl's 20-second per-user lock. Simkl is also a
> **metadata source**, and only when the person asks: it joins the registry last
> and `metadataSources` does not list it, so Settings → Watch → Providers shows a
> **Describe titles** switch on its card (off until turned on; the details cache
> keys include the source set, so turning it on refetches). Catalog lookups are
> the one thing Simkl exempts from the user token, so its answer needs only the
> app's client id: the IMDb id is resolved through `/search/id`, `/movies` or
> `/tv`/`/anime` answers the card (title, year or year span, release, runtime,
> IMDb score, overview, genres, director, country, poster and fanart through
> Simkl's image proxy, certification, network, budget, original language), and a
> series adds `/tv/episodes` for the picker. It is never a catalog: no tab pages
> through it, and trailers and the rest of its catalog are a later slice. The
> pull slice is
> pinned to the guide's two-phase model in `docs/WATCH-TRACKERS.md`: one snapshot
> of `/sync/activities` before a sequential full pull, then `date_from` deltas —
> never a timer without the person doing something. **Send my history** posts
> the sessions already on the machine, with their own timestamps, so a library
> that predates the tracker appears there. One way only for now: nothing Simkl
> knows is pulled back (that is its own slice), and real-time scrobbling
> (`/start`, `/pause`, the 80 % auto-mark) needs a mid-playback hook and comes
> later with it.
>
> **Revision 2026-11-18 — Simkl is the second account, and the phone approves the
> TV.** Simkl is a **tracker**: it keeps what a person watched in step across
> devices, and it plays nothing. It therefore joins Settings → Watch → Providers
> as an **account** card (a third group, after the sources; its registry entry is
> `heronite_watch::registry::ACCOUNTS`, and it gains a proper one the day it
> serves titles). The credential is the application's — a **client id**, asked
> for once by `scripts/bootstrap.sh` into `~/.config/hearthdeck/simkl-client-id`
> (0600) and adopted into the credential store when Settings opens, or compiled
> in through `HEARTHDECK_SIMKL_CLIENT_ID` — and the person's part is the
> **device/PIN flow** of AUTH V2, the flow a TV can actually do. **One button,
> and it does the whole flow**: **Connect Simkl** asks `POST /oauth2/device` for a
> code and opens a **pairing panel** over the settings — the eight-character code
> at the top, `https://simkl.com/pin?user_code=…` as a QR under it, and the wait
> under that — so the menu carries no rows of its own for the code or the wait.
> While the panel is up the app polls `POST /oauth2/token` every interval Simkl
> returned (five seconds), adding five seconds when it answers `slow_down`, and
> **the approval closes the panel by itself**; the code's fifteen minutes end the
> wait (Simkl records no refusal, so that deadline is the only other way out).
> A network fault does not end it — the person is mid-scan — and only a refused
> client id does, with the sentence that says so. The tokens (`accessToken`,
> `refreshToken`, `scope`, `expiresAt`) are kept in `simkl-auth.json` (0600)
> beside the client id; **sign out** drops them and keeps the id, **forget**
> drops both from the credential store (a `simkl-client-id` file the bootstrap
> wrote is adopted again on the next start, exactly like TMDB's key file).
> Nothing consumes the tokens yet — the calls they unlock are the next slice — so
> a failed sign-in degrades to "not signed in" exactly like TMDB's.
>
> The same shape applies to the other two: **Stremio's link code** and **TMDB's
> approval page** also open the panel from the one button, are polled every five
> seconds, and close it when the phone approves. The old "Check" / "I approved
> it" / "Show the code as a QR" buttons and rows are gone: the poll rides out a
> network fault on its own. The panel closes with `Layer::close_with`, so a task
> that finishes later never dismisses a keyboard the person opened meanwhile.
>
> The TMDB step of `scripts/bootstrap.sh` was half-implemented and is now whole:
> the plan lists it outside `--lockdown`, and the key and the optional v4 read
> token are asked for independently — an existing `tmdb-api-key` no longer
> skipped a missing `tmdb-access-token`.
>
> **Revision 2026-11-16 — themes are presented per space, and Watch edits its
> own.** The Watch theme is no longer a frozen copy of a game preset, and a
> theme's structure is no longer rewritten on every load. Two steps, named in
> `app/src/fork/watch/space_theme.rs`:
>
> - **`validate`** runs on every load and after every change. It only *removes*
>   what the space cannot draw — a Games menu entry, a `shelf` tab or a
>   `provider:` rail in Games; `installed`, `pc`, `emulated`, `status:*`,
>   `category:*`, `smart:*` and `platform:*` tab sources in Watch — so it is
>   idempotent and can never undo an edit.
> - **`present`** runs when a theme is *taken* (chosen in the Theme row,
>   imported, reset, or a space's first run). It validates, then adds the tabs
>   and rails Watch needs (Movies, Series, Shelf, Continue watching), fitted to
>   `MAX_TABS` (`F-015`: six, because the canonical four
>   left no room for a theme's own tab). It never renames or reorders what the
>   theme brought, and only the upstream home words "All games" / "Games" are
>   read as **Watch**.
>
> Consequences, all intended: a preset's layouts reach Watch (Living room's
> **Series X** home is a Series X screen there), a theme taken in Watch keeps
> **one** tab of everything — its home — so Classic's Library grid does not
> follow it (Revision 2026-11-28), a fresh Watch starts from
> **Hearthdeck**, the space's own theme (upstream's base under a name the
> Theme row can show), and Customize → **Tabs**, **Shelves** and **Hero** are editable
> in Watch while **Menu** and **Game page** stay locked (their entries and
> styles are the games').
>
> The editors follow the space: a tab's source picker offers `all`,
> `type:movie`, `type:series`, `shelf`, `genre:*`, `store:*` and the catalog
> rails in Watch; the shelf picker offers Continue watching, the catalog rails,
> genres and providers; and `isEdited` compares a theme with the presentation of
> its base, so taking a preset is not an edit while a renamed tab is.
> `MAX_TABS` is six (`F-015`). A catalogue tab pages its feeds in **any**
> layout, not only the Grid, or a Series X "Movies" tab would draw nothing.
>
> The hero speaks watch: **facts** are the provider it streams from ("Stremio"
> today, "Netflix" or "YouTube" when those providers exist) and the year — never
> "Installed" or a playtime — and **stats** are the watched time, when it was
> last watched and the genre. Both come from the library's own records
> (`last_played`, `playtime_minutes` from Stremio's timestamps, release date and
> genres from the metadata projection): the home screen asks no metadata source
> anything, so runtime and the IMDb score stay on the film page, which already
> loads `TitleDetails`.
>
> **Backups carry Watch** (2026-11-16): a backup's rule is *everything that is not
> left out is in*, so Watch's files were already inside `Part::Settings` — the
> history (`movies.json`), the session log (`watch-sessions.json`), the shelves
> (`watch-personal.json`), the settings and the Watch console theme. That is now
> pinned by name in the catalog's tests instead of riding the default. The one
> change is the credentials: `stremio-auth.json`, `tmdb-auth.json` (and the next
> provider's) are **`Part::Logins`**, so a backup can exclude them and the cloud
> sync — which uploads only `Collection` and `Settings` — never sends an account
> key anywhere. A restore without them keeps every record: progress, sessions and
> shelf snapshots are keyed by provider and id, so they come back the moment the
> account is linked again.
>
> **Watched is local, per episode** (2026-11-16): a title's record
> (`movies.json`) keeps **one state per episode finish** — `episodes: { videoId →
> { positionMs, durationMs, updatedAt, finished } }` — beside the resume pointer
> (`video_id`), which only says where playback starts. Before this the page
> ticked the *pointer's* episode whether or not it had been finished, so opening
> the next episode un-ticked the one just watched and an unfinished episode
> looked complete; those were the same bug. Now a tick means finished, a row says
> "Resume from here" when it is the pointer and unfinished, a film says
> **Watched** only once its own record crossed the threshold, and finishing an
> episode never un-watches the one before it. The IMDb id (`tt…`, the id Watch
> already resolves titles by) is stored **with** the record (`imdb`), so a record
> survives a provider that renames its own ids. Stremio's remote write is
> unchanged and still best effort: the local file is the truth, and another
> provider can sync to it later. Stremio's own per-episode `watched` bitfield
> remains unread — our ticks no longer depend on it, which is why they are
> consistent.
>
> **A recap, from a session log** (2026-11-16): every playback appends one record
> to `watch-sessions.json` (`crates/watch-state`): provider, kind, title, episode,
> start and end, the time the picture *moved* (counted by the player since
> 2026-12-22: a skip ahead or a pause adds nothing, a rewatch adds all of it), the length
> and whether it reached the finished threshold. Under 45 s is not recorded; a
> title keeps its newest 2000; the file is never read to play anything, so it can
> be deleted without losing a position. `heronite-watch-stats` turns the log into
> a window — week, month, year, everything — of day buckets, titles, totals,
> streaks, binge days and the early/evening split, and `☰ → Statistics` (the sidebar's Statistics on the
> desktop) is **space-aware**: in the Watch space it is the recap, drawn by
> `app/src/fork/watch/stats_page.rs` with LB / RB switching the window, and the
> games' page in the Games space. The Watch space's menu keeps the `statistics`
> item for exactly that reason — `space_theme::validate` used to drop it. History
> before this shipped exists only as Stremio's lifetime `totalPlayed`, which the
> recap deliberately does not fold in. Since 2026-12-23 what a service reports is in
> it too, by the length of what was watched (`docs/WATCH-SYNC-RULES.md`, "The recap").
>
> **The recap wears the games' layout** (2026-11-29): `app/src/fork/watch/stats_page.rs`
> now draws the same Overview as the games' Statistics — a hero with the window's
> total and the comparison against the same part of the window before, the
> day/month/year chart, the most watched titles with their posters (from the
> Watch projection, read once in the background), when you watch (a weekday ×
> hour grid, the parts of the day and the weekend's share), the records, the
> year's calendar and the providers. The numbers stay in `heronite-watch-stats`
> (chart buckets, heat, records and the like-for-like previous window are
> computed there), the page computes them off the UI thread, and LB / RB still
> switch the window. Console mode keeps the same numbers as tiles, a chart and
> rows. Settings → Watch → Recap, a list of the same numbers, was removed on 2026-12-26.
>
> **Settings are grouped by provider** (2026-11-16): **Watch** (the theme and its
> reset) / **Providers** (a card per registered provider, streaming services
> first, then the sources: name, what it gives, its account or key and status,
> and the one switch that turns it on — generated from the registries, so a new
> provider needs no Settings code) / **Home** (every rail the first page draws,
> each labelled with its provider and toggled there). `settings.homeRails` is the
> list and the drawing order; it holds `continue:<provider>` for a media
> provider's Continue watching and collection ids for the rest, and it is what
> `collections` was called while the rails lived on the Shelf (the old key still
> reads). In Watch the first page is **only** that list: a theme brings no
> shelves, `validate` empties them and the Shelves card is locked again. Deferred:
> a Defaults page choosing which provider owns a new watchlist/favourite entry,
> until more than one provider can own a list.
>
> The desktop theme editor only ever writes the **Games** prefs; the Watch theme
> is edited from the Watch space (Customize, or Settings → Console mode while
> Watch is on screen). A `shelf` tab cannot reach Games any more: `validate`
> drops it, and the shelf source draws nothing outside the Watch space.
>
> Signing in to TMDB exists as of this revision, and **asks for no password**.
> The API key stays the application's credential — every call, the sign-in
> included, is authenticated with it — and a **session** is the person's:
> Settings → Watch → Catalogs has **one** entry point, "Connect TMDB": it reads
> the API key **from the clipboard** (a 32-character key is not typed, least of
> all with a controller) and then asks TMDB for a request token, opens
> `themoviedb.org/authenticate/{token}` in the person's own browser (through
> `open_url`, so luakit, Firefox or whatever they use), and exchanges the
> approved token for a session id, kept beside the key in the same `tmdb`
> credential (`sessionId`, `username`). There are no separate "paste / type /
> remove the key" rows any more: once connected, the section shows
> "Signed in as …", "Sign out" (which keeps the key) and "Forget TMDB" (which
> clears both). While the approval is pending the same link is drawn as a **QR
> code**, so a phone approves it without the host's browser; console mode opens
> that code as an overlay (the same element the desktop draws). TMDB reports the
> approval only through step 3 (`/authentication/session/new`), and a phone is a
> different device — a `redirect_to=127.0.0.1` would land on the *phone's*
> loopback — so the app **asks step 3 again every five seconds** for ten minutes:
> scan, log in, approve, and the card turns into "Signed in as …" on its own.
> "I approved it" stays as the instant path. A 401 on the exchange means "not
> approved yet", not a bad key: the key was accepted a moment earlier. Nothing
> is used by the first rails of the person's own: `/account/{id}/{movie,tv}/
> recommendations` are offered in Settings → Watch → Collections **only while a
> session exists** (`CatalogRequest::account` routes them, `rails::title` names
> them "Movies · Recommended for you"), drawn on the first page like any other
> collection. Writing to the account (watchlist, favourites, rated — §9 of
> `docs/WATCH-COLLECTIONS.md`) is still deferred, and signing out keeps the key,
> so the catalogs keep working.

> **Revision 2026-11-15 — metadata sources you choose, merged field by field.**
> What describes a title is a **metadata source**, and which ones answer is the
> person's choice: `metadataSources` in `watch-settings.json` (Settings → Watch →
> Metadata providers), in priority order, with **TMDB first and Cinemeta as the
> fallback** — nothing is built around Cinemeta being the one that answers, and it
> can be turned off. The sources are asked in that order and the answers are
> **merged**: the first to fill a field keeps it, a later one fills only what is
> still empty, and the open facts (`extras`: a tagline, a budget, a network,
> where to watch) are joined with the first of each id winning. `TitleDetails`
> therefore renders as "everything the chosen sources know": a source that knows
> more adds rows to the card, one that knows less cannot take away what another
> gave. The cache remembers the set that answered, so toggling a source never
> serves the old merge for a week.
>
> **Revision 2026-11-14 — catalog sources, and TMDB as the second one.**
> Browsing is its own contract. A **catalog source** (`WatchCatalogSource`)
> declares the catalogs the Movies and Series tabs may page through — a name, a
> kind, the orders it can serve, its filters, whether it takes a search and
> `skip` — and answers a page; it plays nothing, owns no library and is never
> asked for a stream, so `WatchProvider` no longer carries catalog methods.
> Cinemeta became a catalog source of its own (`heronite-watch-catalogs`) and
> TMDB (`heronite-watch-tmdb`) is the second: `discover` for films and series
> with TMDB's real sorts and genres, every result resolved to its IMDb id
> through `/external_ids`, and a title TMDB holds no IMDb id for is left out
> because it could not be played. Settings → Watch → Catalogs turns sources on
> and off and keeps the TMDB API key (credential store, 0600); a catalog decides
> what is listed and never what plays. TMDB's own "watch providers" (Netflix, …)
> are availability, not our streams: they belong to the metadata layer.
>
> **Revision 2026-11-14 — a film page of its own, and metadata sources.**
> Films and series get a page built for them (`app/src/collection/console/
> watch_page.rs`) instead of the games' page: provider, year, runtime, rating,
> what was watched, the description and the cast and crew. What describes a
> title is a **metadata source** (Cinemeta today), a different contract, crate
> and registry from the **media provider** (Stremio: titles, streams, progress);
> a provider is never asked to describe a title, and `details()` is not on
> `WatchProvider`. A series reports its status, seasons and episodes, and the
> film page carries the picker: a season row moved with ◀ ▶ and one row per
> episode, with the card following the focused episode. The card has two tabs,
> LB / RB: **Details** (what the film or the picked episode is) and **Streams**
> (where it can be played from), for films and series alike — the streams are no
> longer rows of the list. ◀ ▶ move the focus between the list and the card; the
> side holding it takes ↑ ↓ and A, and the details card scrolls with ↑ ↓ when it
> has the focus (the right stick scrolls it either way). A on an episode, and the
> Play button, start the best stream at once. Watched marks follow the stored episode pointer (`video_id`);
> Stremio's per-episode `watched` bitfield is still out. HowLongToBeat is no
> longer asked about titles in the Watch space.

> **Revision 2026-11-12 — native playback only, films first.**
> The Stremio desktop app is no longer required and is no longer used for
> playback. Play resolves the film's streams from the `stream` addons installed
> on the linked account (whichever the person installed), asks the installed Stremio
> Service to fetch the chosen torrent, and hands its HTTP stream to `mpv`. The
> desktop Focus panel and the console game page both list the streams inline;
> picking one starts playback. Series, seasons and episodes remain out of scope
> for this revision.

> **Revision 2026-11-11 — the Watch space is the Collection.**
> The separate page was removed. `crates/watch::library` writes Stremio
> films and series into a synthetic Heroic-format root, and `CollectionView`
> loads it under `Space::Watch`. The same grid, Focus panel, shelves, filters,
> game page and console layout render it; only the `Library` behind them
> changes. Console mode is the primary target; the desktop menu carries the
> same switch. The 2026-11-12 revision replaces the old Play handoff.

> **Revision 2026-11-11 — series and providers.**
> Watch covers films and series. Stremio is the first provider: it fills the
> same `Library` through `crates/watch`. Future providers (YouTube, HBO Max,
> Prime Video, Netflix) are adapters that produce the same records; they must
> not require changes to the Collection or console screens. The provider name
> travels in `GameInfo.runner` / `source` and in `MovieItem.provider`.

> **Revision 2026-11-11 — Watch settings and migration** (superseded by
> 2026-11-16: the backup and the one-time replacement are gone — `validate`
> turns a game-shaped file into a watch theme in place, and the theme is
> presented from Classic, not copied into `app/src/console/watch_theme.rs`).
> Settings → Watch owns the Stremio account, its rails and the collections; console
> Customize edits the same Watch theme. A game-shaped `console-watch.json` or
> `watch-ui-state.json` was backed up as `*.json.bak` and replaced once with the
> Watch defaults: Home / Movies / Series, and Continue watching / Top movies /
> Top series.

## Scope

**In:** Linux/CachyOS, films and series, a Stremio account linked by code,
discovery through Cinemeta, a film page fed by metadata sources (Cinemeta's
`meta` resource), streams from the account's `stream` addons (the ones the
person installed), playback through the installed Stremio Service and a
supervised `mpv`, and watch-progress read/write through Stremio's datastore.

**Out (v1):** per-episode watched state from Stremio's `watched` bitfield,
season 0 (the specials) in the picker, Windows playback, an in-app video
renderer, any plugin/addon host, and any change to the game catalog, its data
files or its launch paths.

**Non-negotiable:** a gamepad must control every playback path we ship, either
directly or through a documented handoff. No secret may reach a log, an error
string or a crash report. No write may delete or un-watch an account record.

## Boundaries

| Unit | Responsibility | May depend on | Must not |
|---|---|---|---|
| `crates/watch` (`heronite-watch`) | composition root: provider registry, browse → proxy `Library`, playback orchestration, the app's import surface | `crates/watch-{core,state,player,stremio}`, `heronite-data` | GPUI, provider protocol code |
| `crates/watch-core` | domain types, `WatchProvider`, the `Transport` and `Credentials` ports | serde, url, chrono, ureq | `heronite-*`, files, processes |
| `crates/watch-addon` | the Stremio addon protocol: manifest, catalog, meta, stream | `crates/watch-core` | accounts, datastore, Cinemeta |
| `crates/watch-player` | mpv discovery, arguments, IPC supervision | `crates/watch-core`, `heronite-data` | protocol and provider types |
| `crates/watch-state` | local files and the Heroic-format projection | `crates/watch-core`, `heronite-data` | network, providers |
| `crates/watch-stremio` | the Stremio provider | `crates/watch-{core,addon}` | files, processes, `heronite-data` |
| `app/src/collection/` (`Space::Watch`) | The same Collection/console screens, loading the proxy `Library` | `crates/watch`, `heronite-data` | A second grid, Focus panel or shelves implementation |
| `app/src/collection/nav.rs`, `collection/console/*`, `collection/palette/*` | Navigation and shell route entries | — | Feature logic |

`docs/WATCH-CRATES.md` owns the crate map, the provider contract and the rules
for adding a provider.

**Composition rule.** New behavior lives in the new crate and is imported by
the app. Extend upstream types with extension traits; wrap them in newtypes
only when every call site is under our control. Do **not** patch an upstream
crate, add inherent methods to its types, or assume a wrapper intercepts calls
made by code that still names the original type.

**Editable upstream files.** Only the closed enums and exhaustive matches that
cannot be extended from outside: the console `Screen` route in
`app/src/collection/console/mod.rs`, the sidebar `Item::parse` in
`app/src/collection/console/sidebar.rs`, and the Collection header/menu rows.
Each edit is one arm, carries `Fork-Seam: F-006`, and is listed in
`docs/FORK.md`.

**Forbidden shortcut.** Do not add a `Feature::Watch` variant. Route the
space's availability through `heronite_watch::available()`; the `Feature` enum
is an upstream closed enum and would widen the deviation surface for no
benefit.

## Definitions

These are the types Phase 1 creates, with the wire shapes they map to.

```rust
/// Injected everywhere; tests never reach a real host.
pub struct Endpoints {
    pub api: Url,                 // https://api.strem.io/api/
    pub link: Url,                // https://link.stremio.com
    pub cinemeta: Url,            // https://v3-cinemeta.strem.io
    pub streaming_server: Url,    // http://127.0.0.1:11470
}

/// The session key. Debug/Display redact it; it is never serialized.
pub struct AuthKey(String);

/// The Stremio library record, as stored in datastore `libraryItem`.
pub struct LibraryItem {
    pub id: String,               // JSON `_id`, e.g. "tt26657236"
    pub name: String,
    pub kind: String,             // JSON `type`: "movie", "series", "channel"
    pub poster: Option<Url>,
    pub poster_shape: PosterShape,
    pub removed: bool,
    pub temp: bool,
    pub ctime: Option<DateTime<Utc>>,   // JSON `_ctime`
    pub mtime: DateTime<Utc>,           // JSON `_mtime`
    pub state: LibraryItemState,
    #[serde(flatten)] pub extra: serde_json::Map<String, Value>,
}

/// Milliseconds, as Stremio stores them.
pub struct LibraryItemState {
    pub last_watched: Option<DateTime<Utc>>,
    pub time_watched: u64,
    pub time_offset: u64,
    pub overall_time_watched: u64,
    pub times_watched: u32,
    pub flagged_watched: u32,
    pub duration: u64,
    pub video_id: Option<String>,       // `tt<id>` or `tt<id>:<season>:<episode>`
    pub watched: Option<String>,        // opaque base64 bitfield
    pub last_vid_released: Option<DateTime<Utc>>,
    pub no_notif: bool,
    #[serde(flatten)] pub extra: serde_json::Map<String, Value>,
}

/// A catalog/meta item from Cinemeta or an installed addon.
pub struct MovieItem {
    pub id: String,
    pub kind: String,                   // "movie" in v1
    pub name: String,
    pub year: Option<String>,           // may be "2021–2025"
    pub poster: Option<Url>,
    pub background: Option<Url>,
    pub logo: Option<Url>,
    pub description: Option<String>,
    pub runtime: Option<String>,
    /// The day it came out (`1999-03-31`): a catalogue has no added date, so
    /// this is what "New" measures.
    pub released: Option<String>,
    pub genres: Vec<String>,
    pub addon: String,                  // addon id, for provenance
}

/// One entry of a `stream` response, normalized.
pub struct StreamChoice {
    pub addon: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub info_hash: Option<String>,      // torrent
    pub file_idx: Option<u16>,          // torrent file index
    pub url: Option<Url>,               // direct/debrid
    pub behavior_hints: Value,
    pub size_bytes: Option<u64>,        // parsed from the description when present
    pub seeders: Option<u32>,
}

/// Local, non-secret state (`movies.json`).
pub struct MovieProgress {
    pub id: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub updated_at: DateTime<Utc>,
    pub finished: bool,
}
```

**Secret storage.** `stremio-auth.json` is written with
`heronite_data::temps::write_atomic(path, bytes, Some(0o600))`, in a directory
created `0700`. `json_store::write` uses the process umask and is not used for
this file. `crates/platform/src/secret.rs` is Windows DPAPI only and is not
used on Linux.

## Contracts

### 1. Account link (verified locally)

- `GET {link}/api/create` → `{success, code, link, qrcode, result, error}`.
- `GET {link}/api/read?code=XXXX` → pending and expired both answer an error;
  a linked code answers `{result:{authKey, success:true}}`.
- A code is single-use and short-lived; request a fresh code per attempt.
- `authKey` is opaque (about 44 characters). No user object and no refresh
  token are returned; re-linking is the only recovery.
- Never log the key, the code, or a full link URL.

### 2. Datastore (read verified; write **PROBE REQUIRED**)

Envelope, source `stremio-core`:

```json
{"authKey":"…","collection":"libraryItem","ids":[],"all":true}   // datastoreGet
{"authKey":"…","collection":"libraryItem"}                        // datastoreMeta
{"authKey":"…","collection":"libraryItem","changes":[LibraryItem]} // datastorePut
```

- One title (its resume point, or the record a write merges into) is read with
  `"ids":["tt…"],"all":false`. That form is **not** checked against a real account
  yet, so an answer without the record is never proof there is none: before
  creating one, the write reads the whole library.
- Read path: `datastoreGet` with `all:true`; `datastoreMeta` is the cheap change
  detector (`[id, epoch_ms]` pairs).
- Continue Watching predicate: `(!removed || temp) && time_offset > 0`.
- `timeOffset`/`duration` are milliseconds; season/episode come from
  `video_id`, never from `state.season`/`state.episode`.
- Write path: read → merge into the **full** item → send the full item. Preserve
  `removed`, `temp`, `_ctime`, unknown keys and untouched state fields. Update
  only `state.time_offset`, `state.duration`, `state.last_watched`,
  `state.video_id` and `_mtime`.
- Before the first write: a no-op probe (send the current item unchanged) to
  prove the envelope; keep a local backup of the item.
- Writes are throttled (≥30 s) and idempotent; on failure keep local progress
  and retry later. Never write while offline; never delete a record.

### 3. Addons (request shape verified locally)

- `GET {transport}/manifest.json`.
- `GET {transport}/catalog/{type}/{id}.json?…` for catalogs.
- `GET {transport}/meta/{type}/{id}.json` for details.
- `GET {transport}/stream/{type}/{id}.json` for streams; a missing `streams`
  list is an error, an empty array is a valid "nothing to play".
- A series asks per episode, with the episode's own video id as the id:
  `stream/series/{tt-id}:{season}:{episode}.json`. Its `meta` `videos[]` names
  those ids (`tt0944947:1:1`); one without an id is named that way here.
- Cinemeta is the catalog/meta source and declares no `stream` resource.
- Stream addons are the person's own; **PROBE REQUIRED** for their actual fields
  (`infoHash`/`fileIdx` vs `url`, `behaviorHints`, size/seeders text).
- Cap response bodies (1 MiB), set timeouts, and name addons by host in errors;
  a transport URL may carry the user's debrid credentials in its path.

### 4. Local streaming server (**PROBE REQUIRED**)

- Base URL: `http://127.0.0.1:11470` (the installed Stremio service).
- `GET /settings` → `{baseUrl, values}`; `baseUrl` is what clients stream from.
- `POST /{infoHash}/create` with
  `{"torrent":{"infoHash":"…"},"peerSearch":{"sources":["dht:…", …],"min":40,"max":200}}`.
- Stream URL: `{baseUrl}/{infoHash}/{fileIdx}` (confirm the exact shape).
- An addon may name no `fileIdx`. Then `create` also sends `guessFileIdx`
  (`{season, episode}`, or `{}` for a film) and the answer's `guessedFileIdx` is the
  episode's file, or the largest video. Read in the installed `server.js`,
  2026-12-25; `-1` or no answer plays file 0 as before.
- A direct `url` stream bypasses the service.
- Health: probe `/settings` before playback. When the service is down the app
  starts it and waits (8 s per attempt) for it to answer, trying the headless
  `stremio-runtime <server.js>` first and the `stremio-service` launcher after
  it: the launcher builds a tray icon, so it exits at once without a desktop
  session. Both are found through `STREMIO_SERVICE`, then `PATH`, then
  `/usr/share/stremio-service` and `/opt/stremio`. A launch that exits or never
  answers contributes its last error lines to the report.
- The service's `baseUrl` names the machine's **LAN** address (for other
  devices); the player always fetches from loopback, keeping only the answered
  port, so the stream stays inside the loopback trust boundary.
- The app owns only the process it started: Settings → Watch decides whether it
  is stopped when the session ends (default on, to free its memory); a service
  that was already running belongs to the person's desktop session and is never
  touched.
- Never assume "localhost" is trusted: the service is a separate process, not
  our code.

### 3a. Browse-all catalogs (probed 2026-11-14)

- A **catalog source** declares the catalogs the Movies and Series tabs browse
  (`WatchCatalogSource`): each with a name, its kind, the orders it can page by
  (a closed set: Popular, Rating, Newest, Title, Trending, Airing), its filters (id, label,
  values, required) and whether it takes a search and `skip`. The panel draws
  what the enabled sources declare; with none enabled the tabs keep what the
  rails carry. `WatchProvider` (titles, streams, playback) carries no catalog
  method at all, so a catalogue that plays nothing cannot pretend to be one.
- Cinemeta declares three per kind: `top` ("Popular"; filter `genre`; search;
  paging), `imdbRating` ("Featured"; order Rating; filter `genre`; paging) and
  `year` ("New"; order Newest; a **required** filter whose values are years and
  which travels in the protocol's `genre` slot).
- TMDB declares one `discover` catalog per kind: sorts Popular
  (`popularity.desc`), Rating (`vote_average.desc`, with a vote floor), Newest
  (`primary_release_date.desc` / `first_air_date.desc`) and Title
  (`original_title.asc` / `original_name.asc`), its genres from
  `/genre/{movie,tv}/list` (remembered for the process) and a year; `search` uses
  `/search/{movie,tv}`, and paging is TMDB's own `page` (twenty a page, so `skip`
  becomes a page number). The API key is read from the credential store under
  `tmdb` and sent as `api_key` (the transport carries no headers); without one
  the source says where to put it. Its chip is called **TMDB**: `discover` is the
  endpoint, not the catalogue.
- TMDB answers TMDB ids, and the rest of Watch keys everything by IMDb id, so
  each discover result costs one `/external_ids`. An id never changes, so
  they are kept under `<cache>/watch-catalog/ids/` (delete-safe), and the misses
  of a page go out four at a time instead of twenty in a row; a title TMDB has no
  IMDb id for is remembered as such for three days, then asked again.
- The **discover fields** the panel offers are one choice each (◀ ▶ cycles,
  "All" = unset, for the optional ones): `genre` and `year` for both kinds, a
  **rating floor** (`vote_average.gte` 9+/8+/7+/6+, always with
  `vote_count.gte=200` so one ten-vote title cannot win), a **length** bucket
  (`with_runtime.lte=89`, `gte/lte=90/120`, `gte=121` — a show's episode length,
  which is what TMDB measures), an **original language** (`with_original_language`,
  offered in the language's own words, the machine's first), **adult content** and, for series only, a
  **production status** (`with_status`: returning 0, ended 3, canceled 4). Values
  are stable ids where the words are ours and TMDB's own names otherwise; the
  panel localizes the labels and the length/adult/status words
  (`console/watch_panel.rs`). Cinemeta can offer nothing more — the addon
  protocol's only extras are `genre`, `year`, `skip` and `search`.
- **Adult content is a yes/no, and it is off.** `include_adult` takes true or
  false, so the row offers exactly those two — **Hide** (first, and what a
  missing choice means) and **Show** — and is declared **required**, which is what
  keeps "All" out of it. A required filter has no empty step in the panel: it
  shows one of its values and its arrows appear only when there is more than one
  (`watch_catalog::filter_steps` / `filter_at`, used by both the row and the
  cycling, and covered by a test). Measured against the live API with this app's
  key, `include_adult=true` answers 15,211 films where `false` answers 15,202 —
  nine more in fifteen thousand, and the same first page — because the flag only
  admits titles TMDB itself marks `adult`. So the row is honest about what it
  switches: it is for the people who ask for it, and it cannot reshape a page.
  `/search` is asked without the flag (TMDB's default, adult left out), and a
  search hides the row anyway.
- **A search hides the browse controls.** TMDB's `/search` takes no discover
  filters (year and adult only), so the panel shows the search field alone while
  one is typed instead of controls that would not apply; clearing it brings the
  catalog, the order and the fields back. The list scrolls when a source declares
  more fields than the panel's height holds.
- Simkl declares **one catalog**, `airing` (series): `data.simkl.in/calendar/v2/
  tv.json`, the rolling ~33-day schedule, joined per show and ordered by when it
  next airs. Filters `network` (the busiest 30 of 415), `country` (the busiest 30
  of 60), `genre` (all, adult and gameplay genres left out) and `year` (premiere
  years, newest first, 30); sorts Popular (the schedule's own order), Rating
  (IMDb, else Simkl, with a 50-vote floor), Newest (premiere year, shown as
  "Year") and Title. Search matches a show's name, network, country or genre —
  how a network outside the busiest thirty is reached — and is one page, like
  every search. It is the free route to the choices `simkl.com/tv/airing/`
  offers: that page's endpoint needs the person's token under AUTH V2, is
  uncached, and Simkl's own reference sends high-traffic clients to this file
  instead. A show with no IMDb id is dropped (325 of 1,572 today), and the file
  carries no overview. A page is a hundred shows, served from one ~2.5 MB
  download kept in the source (which is why the catalog transport's ceiling is
  8 MiB); `skip` walks the joined list and `consumed` counts the rows walked,
  IMDb-less ones included. The catalog id is also the chip's label key: "Airing on
  Simkl", the attribution Simkl's terms ask for, and the reason a chip already
  naming its source does not get "Simkl · " in front when several sources are on.
  A catalog id this build no longer has (an older settings file's `trending`) and
  the Movies tab both answer an empty page rather than someone else's list.
- **Simkl's images**: `poster` is composed as `posters/<path>_m.webp` (340 × *,
  portrait) and `fanart` as `fanart/<path>_medium.webp` (1920 × 1080), through
  `wsrv.nl` with the path percent-encoded into its `url` parameter. `_w` is the
  600 × 338 **landscape** crop — for banners, not covers — and was what the
  catalog and the metadata source shipped first; `_d.jpg` is fanart at original
  size in JPG. Episode stills keep `_w` (600 × 338), which is the right frame for
  a 16:9 still.
- Probed with redirects followed — every catalog answers **307** to
  `cinemeta-catalogs.strem.io/<id>/catalog/…`, which the transport follows:
  `top` 50; `imdbRating` 49, then 50 at `skip=50`; `year/genre=1999` 50, and 50
  more at `skip=50`; `year/genre=2008` for series 50; `imdbRating/genre=Sci-Fi`
  49; `top/search=matrix` 21. `skip` is honoured past 400 on `top`. `search`
  answers even where the manifest does not declare it, but the tabs offer it only
  where the provider advertises it.
- Extras are **path segments** (`catalog/{type}/{id}/skip=100&genre=Sci-Fi.json`),
  percent-encoded; a query string is ignored by both hosts.
- A page's items carry the feed that produced them (`watchCatalog` = source,
  kind, catalog, order and filters), and a page counts how many of the source's
  own results it consumed — TMDB drops the titles it has no IMDb id for, and its
  pages are a fixed twenty, so `skip` advances by what was consumed and the next
  page is asked for rather than the same one again. Changing a chip, the order or a filter
  **replaces that kind's pages** in one rewrite and starts again at `skip=0`;
  scrolling appends. The rails (no feed) and the other kind are untouched.
- A tab lists its feed's own ids once it has asked for a page, so the rails never
  leak into a catalog and a search shows its own titles.
- **Browsing never lives in a media provider.** Stremio's `browse` reports only
  what its own account knows — where the person stopped — and reaches no
  catalogue at all. The **first page** draws the provider collections Settings
  lists (one rail each, in that order), so turning a collection off removes it
  from the page and turning a source off removes what it contributed from the
  first page *and* from the tabs.
- The Movies and Series tabs list only their own feed's titles: before the first
  page arrives they are empty, with a message that says why: asking the sources,
  **none turned on** (the only case that points at Settings), nothing for this tab
  from the sources that are on (Simkl lists series only, and a calendar that could
  not be read costs its chip), or nothing found. They never show the library and
  replace it a moment later.
- The app asks for the next page when the grid's last visible row is within two
  rows of the end (the wheel and the pad both move that), shows "Loading more…"
  while a page is in flight, and retries a failed page only after 20 s — a fetch
  per frame is what made the grid blink. A page that lands after the feed changed
  is dropped (the feed's generation).
- A catalog tab is ordered by what the provider sends, which is why the order row
  appears only where a catalog offers more than one.

### 4a. Stream resolution

- Read the session key, then `addonCollectionGet`; keep the addons whose
  manifest serves `stream` and whose `types` include the title's kind.
- Both live at `https://api.strem.io/api/`: the path is part of the base URL,
  not something `Url::join` adds (`https://api.strem.io/addonCollectionGet` is
  a 404).
- `addonCollectionGet` answers `{"result":{"addons":[…]}}`; the decoder also
  accepts a bare `result` array for older answers.
- Ask each addon once per id (`stream/{type}/{id}.json`), name it by manifest id,
  and keep only entries with a `url` or an `infoHash`. A film or series has one id;
  an anime is asked by its own, its Kitsu and its IMDb one (docs/WATCH-ANIME.md, D4),
  and a stream an addon gives under two of them is listed once.
- An entry's `sources` (its trackers) go to the streaming service's `peerSearch`.
- One second after the first playable stream, the list shows without waiting for the
  addons still out (each has 8 s); what they give later goes under it, so no row
  moves and Play does not wait for an addon that never answers.
- Order (`heronite_watch_core::rank`): a torrent nobody shares goes last; the kind
  of source that last showed a picture for this title goes first
  (`chosen-sources.json`: addon, picture, direct or not); then copies filmed off a
  screen under the others, direct links over torrents, and the picture closest to
  Settings → Watch → Sources → Preferred picture (1080p from the start, smaller
  before larger). Equal ones go by seeders, then size. The first entry is what
  Play starts, and when it does not open Play tries the next, four in all. A row
  the person picked is that one or an error.
- An empty list is a valid answer. No stream addon at all is an error that
  says so, without naming or recommending an addon (rule 16).

### 5. Playback

- **Native only:** `mpv --fullscreen --input-ipc-server=<socket> --start=<seconds> --playlist=<file>`.
  The file holds the address, in the socket's private `0700` folder: an address may
  carry a token, and a command line can be read by any program.
  Use `--` before the URL and a scheme allowlist (`http`, `https`); reject a URL
  that begins with `-`. IPC socket `0600` in a `0700` directory, owned by the
  app, unlinked on exit.
- **Supervision:** own mpv through `heronite_data::proc` (`guard`/`Run`/cancel)
  on a dedicated thread; poll `time-pos`, `duration`, `pause`, `eof`; hold
  `KeepAwake`; return focus to the app on exit. A shared `AtomicBool` stops the
  session: mpv receives `quit`, and is killed if it does not exit within five
  seconds.
- **Gamepad modes, probed at runtime:** (a) mpv `--input-gamepad=yes` with a
  shipped `input.conf`; (b) evdev→IPC bridge only when mpv is focused and the
  overlay does not hold a grab; (c) shell fallback where the app stays in front
  and reads the pad itself. Never run two readers at once.
- **Failure:** one explicit error with the reason (no service, no mpv, no
  peers). The person can pick another stream from the same list; the app never
  silently opens another application.

### 5b. From Play to the first frame

A press on Play shows what a starting game shows (F-031, `watch_loading.rs`): the
console's launch screen, or the desktop panel's launch step. The steps are
"Finding streams…", "Starting the Stremio service…" and "Starting...", and the
screen leaves when mpv reports its first position. B, a click or Cancel calls the
play off; a failure is said on the screen, or as a notice when none is up. A
series waits for its episode list first. The service has one state,
`Down / Starting { wanted } / Up`: the latest press is the one that plays.

### 6. Progress

- Position is milliseconds. A film or episode resumes until **90 %**
  (`RESUME_UNTIL_PERCENT`), even though it counts as watched from 70 %: stopped at
  80 %, it still has its ending to show. A rewatch keeps the watched mark and
  resumes from its own position. A title ticked by an import does not resume from
  an older position kept here.
- Mark finished at Stremio's 70 % threshold (`WATCHED_THRESHOLD_COEF`) but do not
  set `flagged_watched`/`times_watched` unless the user marks it watched.
- A series' record stays keyed by the series id and carries the episode in
  `video_id` (the video id the addons used). An episode resumes from its **own**
  entry (`MovieProgress::spot`); the title's position belongs to the episode the
  pointer names. An imported position is placed in its episode the same way.
- A play starts from the **later** of the record here and Stremio's own (waited for
  1.5 s at most, and then takes what it said at the last refresh, so offline still plays). The position is saved here every 20 s while
  it plays and when it ends; Stremio is written once, at the end and last.
- A record created at Stremio carries the title's kind; a show an older build
  created as a movie is read, and repaired on the next write, as a series.

### 7. Metadata sources (verified 2026-11-15)

- What **describes** a title is a metadata source, not a media provider. The
  media provider (`WatchProvider`: Stremio, YouTube) owns titles, streams and
  progress; a metadata source (`WatchMetadataSource`) owns what a title *is*.
  They are different traits, crates (`heronite-watch-stremio` vs
  `heronite-watch-metadata`), registries and settings. A media provider is never
  asked to describe a title.
- The answer is `TitleDetails`: name, year (`releaseInfo`), released date,
  runtime, rating, description, genres, directors, writers, cast, countries,
  awards, a series' status, its season and episode counts, and art — plus
  `extras`, the open facts (`Fact { id, label, value, source }`) a source knows
  and the page shows as they come, which is how a source that knows more changes
  the card without the page changing.
- Which sources answer is the settings' `metadataSources`, in priority order
  (TMDB first, Cinemeta as the fallback). The registry asks them in that order
  and merges: the first answer for a field wins, the next fills what is still
  empty, extras are joined with the first of each id winning. An id this build
  does not have is skipped, so the order is already right when a source lands.
- Cinemeta answers through the addon protocol: `GET {transport}/meta/{type}/{id}.json`;
  TMDB answers through its own v3 API. Both arrive through the same
  `WatchMetadataSource`.
  Cinemeta is a source over its manifest
  (`https://v3-cinemeta.strem.io/manifest.json`), and TMDB
  (`heronite-watch-tmdb`) is the second: it starts at
  `/find/{imdb}?external_source=imdb_id` — our keys are IMDb ids and TMDB's are
  not — then reads `/movie/{id}` or `/tv/{id}` with
  `append_to_response=credits,external_ids`, and for a series one
  `/tv/{id}/season/{n}` per season so the episode picker works for titles only
  TMDB knows. Episodes keep the id the `stream` resource is asked for
  (`tt0944947:1:1`), so playback works whichever source described the series. It
  also fills the open facts: a tagline, a budget, the network, the original
  language. Its availability data ("on Netflix") is a fact when it lands, never a
  stream source. A source that needs a key reads its own entry through
  `MetaCtx`'s credentials; Cinemeta is given none.
- A detail answer also carries two **rails**: `similar` (what a source calls
  alike) and `recommended` (what people recommend alongside it), each a
  `Vec<Related>` — the id Watch keys the title by (an IMDb id for a film or
  series, `anilist:N` for an anime), the kind, the name, the year, the poster and
  the fanart, plus `users` on a community list and `source` for the card's
  origin. They merge one card per title in source order (`merge_related`), and
  the film page draws them as the **Community** and **Similar** cards
  (`console/watch_page.rs`). Simkl fills a film's from `/movies/{id}` and
  `/tv/{id}` (`users_count`, measured live, is 0 on every entry it sends, and
  nothing is drawn from it); AniList fills an anime's from its `recommendations`
  (`rating` as the count) and its related anime (`relations`) in the same
  one-title request (`watch-anilist`); Cinemeta's addon protocol has no such
  lists and leaves them empty. A page's rails are kept in the library the first
  time a rail is shown (`catalog::keep_related`), because the cards are the
  console's own tiles and a tile is drawn — and opened — by a library key. They
  carry the source that gave them (`simkl` for the film lists, `anilist` for
  anime) / `related:{id}` mark: the refresh keeps them for it, a catalogue
  replacement leaves them for it, the card's origin reads that source because of
  it, and the next page's keep replaces them for it
  (`collection::replace_scoped`, which keeps a title another feed also names).
- A 404 is "this source does not know the title" (`None`), not a fault: the next
  source is asked. A timeout, a 5xx or a body that is not JSON is an error; the
  registry keeps it aside, asks the next source, and when none answers the page
  says the details are unavailable.
- `meta` sends `null` for what it does not know, lists included. `videos` holds
  a series' episodes: season 0 is the specials, counted neither as a season nor
  as an episode.
- The merged answer is cached per `(provider, kind, id)` **and the set of sources
  that answered** under `<cache>/watch-details/**`
  (`heronite-watch-state::details`), fresh for seven days; a stale answer is
  served when no source can be reached. The files are disposable: delete them and
  they are fetched again.
- The film page shows the source's facts and none of the games' rows (installed
  state, playtime, status, folders, HowLongToBeat). Play and its stream rows stay
  the provider's.

## Flows

- **Link:** `Unlinked → Pending(code) → Linked`; expired/consumed code returns to
  `Unlinked` with a "get a new code" action.
- **Browse:** `Idle → Loading → Ready | Empty | Error`; a failed addon refresh
  keeps the last good rows and marks them stale.
- **Play:** `Picked → Resolving streams → Picked stream → Service create → Native → Playing → Returned → Persist`;
  a failure at any step goes to `Failed(reason)` while the stream list stays on
  screen for another pick.
- **Controller:** `Local → HandedOff → Returning → Local`; `OverlayGrabbed`
  blocks the shell reader. Suspend the console reader before spawning a player
  and re-arm it on window activation.
- **Write:** `Clean → Pending → Writing → Written | Failed(hold)`; a retry is the
  same item, never a partial update.

## Rules

1. **Compose, don't patch.** New behavior in the watch crates
   (`docs/WATCH-CRATES.md`); no edits to upstream crates; only the registered
   `app` seams.
2. **One arm per seam.** Every upstream enum match gains exactly one arm;
   `Fork-Seam: F-006` on the commit; update the register in the same change.
3. **No new `Feature` variants.** Availability comes from
   `heronite_watch::available()`.
4. **Blocking off the UI.** Library crates are blocking; short calls use
   `cx.background_spawn`, long-lived work gets a dedicated thread. No I/O in
   `render`.
5. **Secrets stay secret.** 0600 file, `0700` directory, redacted `Debug`,
   no key/code/URL in logs, errors or crash reports.
6. **Treat third parties as untrusted.** Validate schemes, cap bodies, set
   timeouts, redact URL paths, and never pass an addon string as an mpv option.
7. **Atomic, preserving writes.** Read → merge → write; unknown fields
   preserved; no deletions; backup before the first account write.
8. **Idempotent progress.** No-op probe, throttle, retry, offline hold.
9. **One controller owner.** The console reader stays suspended while mpv
   runs; re-arm it when mpv exits; never let two readers consume the same pad.
10. **Reuse the house pipeline.** App image loader, `i18n` keys, `console::kit`,
    `PadTarget`, and the fork-owned Watch QR renderer
    (`fork::watch::settings::qr`); no parallel implementations.
11. **English only.** Text goes through `tr!`, with no translations: other
    languages show it in English (`docs/FORK.md` F-020). Changing or removing a
    text that has one takes the old translation out with it.
12. **Cross-platform compilation.** Protocol/domain code compiles everywhere;
    unix sockets and child processes live under `#[cfg(unix)]` with a typed
    `Unsupported` fallback. Windows CI must stay green.
13. **Tests never touch the network.** Fixtures + a local `TcpListener` stub;
    real-account tests are `#[ignore]` and opt-in.
14. **Every phase ends green.** `cargo fmt --all -- --check`,
    `cargo clippy --workspace --all-targets -- -D warnings`,
    `cargo test --workspace`; each phase is self-contained, no `todo!()`.
15. **Document probes.** When a probe confirms or contradicts a contract, update
    this document in the same change.
16. **The app ships no content and no source of it.** Like Stremio, Watch
    implements protocols (the addon protocol, the streaming service, the
    trackers' APIs) and leaves the choice of stream sources to the person:
    - Built in only what is legal to use: catalogues, metadata, trackers
      (Cinemeta, TMDB, Simkl, AniList, MyAnimeList, Kitsu's catalogue and
      metadata addon) and the playback engine.
    - Never in code, defaults, strings, docs or test fixtures: the name, URL or
      a site-specific parser of anything that indexes unlicensed releases
      (torrent indexes, release lists, stream addons that serve them). Fixtures
      use made-up names on `.invalid` hosts.
    - Streams come only from sources the person adds (the addons of their
      Stremio account; later, sources they install by URL). Nothing is
      pre-configured, recommended or linked.
    - The person is responsible for the sources they add (§Content and sources).

## Content and sources

Hearthdeck Hero's Watch space provides no films, series or anime. It reads
catalogues and metadata from public services, records progress with the
trackers the person links, and plays streams from sources the person adds
themselves. Which sources those are, and whether using them is lawful where
they live, is the person's choice and responsibility.

## Planned deviation

| ID | Files | Deviation | Status |
|---|---|---|---|
| F-006 | `app/src/collection/{mod,load,nav}.rs`, `app/src/collection/console/sidebar.rs`, `app/src/collection/{actions,game_actions}.rs` | Collection `Space::Watch`, console space item, Watch Play action | active |
| F-010 | `app/src/collection/{actions,game_actions,render_focus,grid_drawer}.rs`, `app/src/collection/focus/mod.rs`, `app/src/collection/console/{mod.rs,game/mod.rs,layouts/spotlight/mod.rs}` | Native Watch playback: the stream list and Play action on both detail surfaces | active |
| F-011 | `docs/ARCHITECTURE.md` | the watch crate map (the fork-owned watch crates are absent upstream) | active |
| F-012 | `app/src/collection/console/{mod.rs,game/mod.rs,game/hero.rs}`, `app/src/collection/hltb_ui.rs` | a fork-owned film page for Watch titles (`console/watch_page.rs`) and no HowLongToBeat lookups for them | active |

Fork-owned code (`crates/watch*`,
`app/src/collection/console/watch_page.rs`, `app/src/collection/watch_playback.rs`,
`app/src/collection/watch_service.rs`, `app/src/fork/watch/**`, this document)
is not a deviation and is not listed here; only upstream files are.

v2.1.0's extension surfaces are F-025: the Watch panel opens a filter's values in
upstream's console picker, the Home draws the shelves extensions publish (a theme
may declare one, `ext:<id>.<shelf>`), and a film page offers their console
widgets as rows and prints the values they published for the title.

## Phase 0 probe checklist

1. `GET http://127.0.0.1:11470/settings` with the Stremio service running;
   record `baseUrl` and the exact envelope.
2. `POST http://127.0.0.1:11470/<infoHash>/create` with a known movie torrent;
   record the accepted body and the resulting `baseUrl/<infoHash>/<fileIdx>`
   playback URL.
3. Play that URL in mpv; record resume/IPC behavior.
4. The account's `addonCollectionGet`; confirm a stream addon appears with the
   `stream` resource, then `stream/movie/<tt-id>.json` for its real fields.
5. That addon's `stream/movie/<tt-id>.json`; record the real field names.
6. `datastorePut` no-op on a test account; record the response and confirm the
   item is unchanged.
7. `mpv --version`; confirm `--input-gamepad` support on CachyOS.

## Phase exit criteria

- **P0:** every probe above recorded in this file; unknowns have a decision.
- **P1:** the watch crates compile on Linux and Windows; fixture tests pass; no UI.
- **P2:** link + datastore + merge/write with mock-server tests; real-account
  test ignored.
- **P3:** `Space::Watch` in the Collection (desktop), proxy Library, locales; gate green.
- **P4:** console Watch item, same shelves and game page, inline stream rows.
- **P5:** native mpv through the Stremio Service, gamepad modes; hardware
  checklist green.

## Probe log

Paths in older entries name the pre-split layout; `docs/WATCH-CRATES.md` has the
current crate map.

- **2026-11-10, CachyOS (the TV machine).** `mpv` and Stremio are not
  installed; `/opt`, `PATH` and the Flatpak list have neither. Phase 0 probes
  are blocked until they are installed. Phase 1 proceeded because every test
  uses fixtures and a fake transport, never the network. Re-run the probe
  checklist above after installing the Stremio desktop app (or Stremio
  Service) and `mpv`.
- **2026-11-10, Phase 5.** Native playback is implemented in
  `crates/watch/src/player.rs`: a guarded mpv process group, a private `0700`
  IPC directory, `--` before the URL, and `--input-gamepad=yes` only when
  `mpv --list-options` declares it. Streams with an `infoHash` go through the
  local Stremio service; direct URLs go straight to mpv. Progress is saved
  locally and written back on exit. The hardware checklist (probe 7 and an
  end-to-end playback) remains open because neither program is installed on
  this machine.
- **2026-11-12, native playback wired.** `crates/watch/src/playback.rs`
  resolves films through the linked account's `stream` addons and starts
  `mpv` from the service's HTTP stream; `app/src/collection/watch_playback.rs`
  shows the list and owns the session. The Stremio-app handoff is gone from
  the Play action. Tests use fixtures and a fake transport; the service, mpv
  and real stream addon fields still need the probe checklist on the TV machine.
- **2026-11-13, API base probe.** `POST https://api.strem.io/addonCollectionGet`
  answers 404; `POST https://api.strem.io/api/addonCollectionGet` answers with
  Stremio's JSON envelope (an invalid key gives `Session does not exist`).
  `Endpoints::default().api` now ends in `/api/`, which also fixes the library
  sync that had been logging 404 and keeping the last good library.
- **2026-11-13, addon collection shape.** A real account answers
  `{"result":{"addons":[…]}}`; the first decoder expected `result` itself to be
  the array and failed with "invalid type: map, expected a sequence". The
  decoder now reads the `addons` key and keeps the bare-array fallback.
- **2026-11-13, null manifest lists.** Some installed addons serialize
  `resources`, `types`, `catalogs` or `idPrefixes` as `null`; `serde(default)`
  does not cover that. Manifests now read `null` as an empty list (and a
  `null` addon list as no addons); an addon with no `transportUrl` is skipped.
- **2026-11-14, Cinemeta catalogs.** `top` answers 50 items per page and honors
  `skip` in the **path** (`catalog/movie/top/skip=100.json`); the query form and
  the ordered form `?skip=300` are ignored. `genre=…` filters, `search=…` answers
  one page of 20, `movie/year/genre=1999.json` and `movie/imdbRating.json` exist
  as further catalogs. Requests redirect (307) to `cinemeta-catalogs.strem.io`,
  which the transport follows.
- **2026-11-14, the Stremio service, headless.** `stremio-service` (the packaged
  launcher) exits at once without a desktop session — `Failed to build tray
  icon: Read-only file system` — while `/usr/share/stremio-service/stremio-runtime
  /usr/share/stremio-service/server.js` answers `/settings` in about a second
  and keeps running; it finds the package's ffmpeg next to itself (the launcher
  passes `FFMPEG_BIN`/`FFPROBE_BIN`, which we now do too). `GET /settings`
  answers `baseUrl` as the machine's **LAN** address (`http://192.168.178.100:11470`
  here), which the old loopback-only check refused: the player now keeps the
  answered port on loopback instead.
- **2026-11-14, Cinemeta meta.** `GET
  https://v3-cinemeta.strem.io/meta/{movie|series}/{tt-id}.json` answers
  `{"meta":{…}}` with `awards`, `cast`, `country` (comma-joined), `description`,
  `director` and `writer` (arrays; `null` for a series' director), `genre` and
  `genres`, `imdbRating` (a string), `released` (an ISO timestamp), `runtime`
  ("136 min"), `status` (a series, "Ended"), `videos` (a series' episodes: 67
  for Breaking Bad, season 0 holding the specials), `poster`, `background`,
  `logo` and `trailerStreams`. An unknown id answers 307 to
  `cinemeta-live.strem.io` and then 404, so "no answer" has to stay distinct
  from a fault: `AddonClient::details` maps 404 to `None` and any other status
  to `HttpStatus`. The film page's facts come from `TitleDetails`; the cache
  keeps an answer for a week.
- **2026-12-22, local first.** Every screen draws what this machine has and asks
  behind it; nothing waits on a remote answer that a kept one can stand in for.
  - **The home** is refreshed source by source. One that fails is logged, its last
    titles stay (`Missed`), and it is asked again after 30 s instead of two
    minutes. Where a source did answer, the answer replaces what it said before: a
    film finished on the phone leaves Continue watching. The app reloads only when
    the files changed.
  - **Taken off by hand** (2026-12-26): R3 on a cover that is in Continue watching
    takes it off here at once (`watch-continue.json`, id and time) and then on the
    services: the Stremio record loses its position, which is what its list goes by;
    AniList moves "watching" to paused, MyAnimeList and Simkl to on hold, and Simkl's
    paused playback is deleted. A title they file elsewhere, or do not have, is left.
    What was watched stays everywhere. A play after that time brings it back: here, on
    the account, or in another app, when a tracker files it as "watching" again.
  - **The catalogue tabs** open on the lists the sources declared last time
    (`watch-catalog/declared.json`) and on the first catalogue's titles still in
    the projection, then replace them when the page lands. A page that cannot be
    had is tried every 20 s, said once, and not at all while kept titles show. A
    search starts with matches in the library. Only the last catalogue browsed per
    tab is kept.
  - **A title page** draws its kept details however old, and asks when they are
    over a week old, or half an hour if a source was missing from the answer.
  - **Streams** have to be asked for: all addons at once (8 at a time), 8 s per
    request. An account that cannot be read leaves the addons added by URL.
  - **Settings** change through `settings::update`, under the file's lock; a file
    that cannot be read is left alone and the switch says so.
