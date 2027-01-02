# Fork maintenance

Hearthdeck Hero is a fork of [Heronite](https://github.com/RafaelGoulartB/Heronite)
(GPL-3.0-only). This document is the fork's change-control record: how upstream
updates are received, where the fork is allowed to differ, and how every
reconciliation is verified.

The model follows the ASD-TE100 configuration-management discipline: a pristine
baseline, an integration baseline, approved deviations, and a verification gate.

## Baselines

| Branch | Role | Rules |
|---|---|---|
| `main` | pristine upstream baseline | fast-forward only; no fork commits; mirrors `upstream/main` |
| `fork/main` | integration baseline | long-lived; work is committed here directly; upstream merged forward; never force-pushed |

`upstream` is `https://github.com/RafaelGoulartB/Heronite.git`; `origin` is the
fork. One-time setup:

```bash
git remote add upstream https://github.com/RafaelGoulartB/Heronite.git
git fetch upstream --tags
```

Never merge `fork/main` into `main`, and never push fork commits to `upstream`.

## Change requests

The fork has one maintainer, so work is committed **directly to `fork/main`**:
no feature branches, no pull requests.

1. One logical change per commit. Use Conventional Commits
   (`feat(scope): ...`, `fix(scope): ...`), matching `cliff.toml`.
2. Contain the change (see below) and update the deviation register whenever an
   upstream file is modified.
3. Run the verification gate before pushing (`scripts/fork/sync-upstream.sh
   --verify`). `fork-ci.yml` runs it again on the push, Windows included.

## Receiving upstream updates

```bash
scripts/fork/sync-upstream.sh            # fetch, fast-forward main, reconcile, verify
scripts/fork/sync-upstream.sh --no-gate  # reconciliation only
scripts/fork/sync-upstream.sh --verify   # verification gate only
```

The script never pushes. It fast-forwards `main`, merges `upstream/main` into
`fork/main` as one reconciliation commit, and runs the verification gate. On a
conflict it stops: resolve according to the deviation register (upstream wins
outside registered seams), commit, then run `--verify`.

Cadence: weekly, or on each upstream release tag. Small, frequent
reconciliations are much cheaper than large ones.

## Verification gate

Upstream CI's three commands, after the register check:

```bash
scripts/fork/check-register.py upstream/main
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`.github/workflows/fork-ci.yml` runs the gate (Linux and Windows) on pushes to
`fork/main`, and is the only ref that writes Rust caches. Upstream `ci.yml`
runs the same gate on pull requests and restores those entries, because a pull
request can read its base branch's caches. Making `fork/main` the repository's
default branch would extend that to every other ref — a tag, which can read
only the default branch, included. `fork/main` is never tagged for release
with a red gate.

## Change containment

- A new capability lives in a new crate (`crates/<name>`, no GPUI) plus a thin
  adapter in `app/src`. Edit upstream code only at registered seams.
- Fork-owned code is not registered: `crates/watch*`, `crates/home`, `app/src/fork/**`,
  `app/src/collection/console/home/**` (the start screen),
  `app/src/collection/console/youtube/**` (the YouTube page),
  `app/src/collection/watch_*.rs` (playback, facts, catalog, personal, service
  and the jobs), `app/src/collection/console/watch_page*` (the film page, once it becomes a
  directory), `app/src/collection/console/watch_panel.rs` and `docs/WATCH*.md`
  are additions, not deviations. The register lists only upstream files a fork
  commit edits.
- No repo-wide formatting, renames, moves, or refactors of upstream code.
- Extend through fork-owned traits and adapters; do not edit upstream enums,
  structs, or service signatures when a wrapper can do the job.
- Fork feature switches belong to a fork-owned crate, not to
  `heronite_platform::Feature`.
- Commits that touch upstream files carry a `Fork-Seam: <id>` trailer.
- The page's and the dispatch's seams are machine-checked: `app/src/fork/seams.rs`
  lists the upstream files the Watch page and its dispatch touch, the fork's own
  lines in them and the row that justifies each. The register above remains the
  full list of deviations. `cargo test` fails when that table, the tree and this
  register disagree, and it guards the rule that upstream's detail-page layouts
  never *dispatch* the fork's page — they may still word things per space (F-016,
  F-021). A new hook lands in the table in the same commit.
- Keep the deviation surface small and stable: review
  `git diff upstream/main...fork/main --name-only` at every reconciliation
  (`main` is fast-forwarded by `scripts/fork/sync-upstream.sh`; when it lags,
  the register is still measured against `upstream/main`).

The machine-checked list of those seams is `app/src/fork/seams.rs`. For the
Watch space its files are `app/src/collection/desktop_actions.rs`,
`app/src/collection/console/game/mod.rs`,
`app/src/collection/console/launch_screen.rs`,
`app/src/collection/console/session_card.rs`,
`app/src/collection/launch_progress.rs`, `app/src/system/hub/quit.rs`,
`app/src/collection/console/mod.rs`, `app/src/collection/mod.rs`,
`app/src/collection/console/game/tabs.rs`,
`app/src/collection/console/game/hero.rs`,
`app/src/collection/console/hero.rs`, `app/src/collection/console/tile.rs`,
`app/src/collection/console/activity.rs`, `app/src/images.rs`,
`app/src/collection/render_focus.rs`,
`app/src/collection/data.rs`, `app/src/collection/actions.rs`,
`app/src/collection/console/filters.rs`,
`app/src/collection/console/layouts/carousel.rs`,
`app/src/collection/console/layouts/cinema.rs`,
`app/src/collection/console/layouts/dashboard.rs`,
`app/src/collection/console/layouts/wheel.rs`,
`app/src/collection/console/layouts/xbox.rs`,
`app/src/collection/console/layouts/grid.rs`,
`app/src/collection/console/layouts/mod.rs`,
`app/src/collection/console/sources.rs`,
`app/src/collection/console/layouts/spotlight/mod.rs`,
`app/src/collection/console/layouts/spotlight/row.rs`,
`app/src/collection/console/layouts/spotlight/parts.rs`,
`app/src/collection/hltb_ui.rs`, `app/src/console/theme_rows.rs`,
`app/src/console/theme_rows/commands.rs`, `app/src/console/themes.rs`,
`app/src/collection/console/customize.rs`,
`app/src/pages/settings/console/mod.rs`, `app/src/collection/focus_left.rs`,
`app/src/collection/context_menu.rs`, `app/src/collection/nav_tabs.rs`,
`app/src/main.rs`,
`app/src/console/mod.rs`, `app/src/console/input.rs`,
`app/src/console/input/gilrs_pads.rs`, `app/src/console/input/sdl_pads.rs`,
`app/src/console/kit.rs`, `app/src/console/sound.rs`,
`app/src/collection/dock.rs` and `app/src/collection/metadata_ui.rs`. The design that keeps the list short is
`docs/WATCH-PAGE.md`.

## Branding identity

`crates/fork-brand` is the single source of truth: `Hearthdeck Hero`,
`app.hearthdeck.Hero`, data folder `hearthdeck`, URL scheme `hearthdeck`,
updater `viniciuscr/hearthdeck-hero`. Environment variables keep upstream's
`HERONITE_*` names so upstream tooling and tests keep working.

## Deviation register

Every intentional difference from upstream is recorded here. `Fork-Seam`
trailers and this table must agree. The Movies feature's contracts and
implementation rules live in `docs/WATCH.md`.

| ID | Upstream configuration item | Deviation | Status |
|---|---|---|---|
| F-001 | `crates/update/src/lib.rs` (`LATEST_API`, `RELEASES_API`, `REPO_PAGE`, `RELEASES_PAGE`) | updater reads the fork's release channel | active (asset names and signing key: F-003) |
| F-002 | app identity: `app.heronite.Heronite`, data folder `heronite`, scheme `heronite` | fork identity from `fork-brand`, so both apps coexist; `scripts/theme-previews.sh` also uses the fork's binary, data and config folders, so theme previews capture this app; `crates/software/src/scan/{desktop_entries,start_menu}.rs` and `crates/software/Cargo.toml` leave this app, not upstream's, out of the Software page's list; `crates/data/src/hooks.rs` and `app/src/pages/settings/hooks.rs` name it in the hook scripts and their settings | active (runtime; binary and packages: F-003) |
| F-003 | `packaging/*`, `scripts/packages.sh`, `scripts/appimage.sh`, `scripts/install.sh`, `crates/update`, binary and package names | fork Linux/Arch packages, binaries, desktop identity and release channel | active (Linux/Arch; Flatpak/Windows pending) |
| F-004 | `.github/workflows/fork-ci.yml` | fork verification gate (new file, no upstream conflict) | active |
| F-005 | the app's name in user-facing copy: `crates/i18n/src/lib.rs` (`brand`, `tr`, `tr_ctx`, the map loader), `crates/i18n/Cargo.toml` (`fork-brand`), `crates/i18n/tests/coverage.rs`, plus the strings that do not go through `tr` (window titles, the About and update lines, notifications, user agents, test fixtures), `README.md` and `docs/` | **"Heronite" becomes "Hearthdeck Hero" at runtime.** The locale files and the `tr!` strings are upstream's own: `heronite_i18n::brand` renames keys and translations as a language loads and English as `tr` hands it out, and the coverage test applies the same rule on both sides. Upstream's new copy is therefore branded without a merge to redo, zh-CN included. Only text outside `tr` is edited by hand (`scripts/fork/check-register.py` accepts those files as rename-only). `README.md` is the fork's own page since 2026-12-25 (a full entertainment system for the TV, not a desktop launcher): on a merge keep ours, and take over only what changes for our users. `.github/ISSUE_TEMPLATE/{bug_report,config,feature_request}.yml` ask for this fork's own installs and no longer send people to upstream. docs: pending | active |
| F-006 | `app/src/collection/{mod,load,nav}.rs`, `app/src/collection/console/sidebar.rs`, `app/src/collection/{actions,game_actions,system_glue}.rs`, `app/src/pages/settings/console/mod.rs` (the Watch group and its dispatch lines; upstream split the file into `console/`) | Collection `Space::Watch`, console space item, the Watch Play action and Settings → Watch's own sections. A game link opened while Watch is on screen reads the game from the library, and console mode left from Watch is kept in the games' state, which the app starts from | active |
| F-007 | `crates/data/src/library.rs` | `stremio` source label | active |
| F-008 | `app/src/console/{themes,theme_rows}.rs`, `app/src/console/theme_rows/{host,commands}.rs`, `app/src/collection/console/{sources,customize,layouts/grid,layouts/mod,layouts/shelves,layouts/xbox,layouts/wheel,layouts/carousel,filters}.rs`, `app/src/pages/settings/{section,mod}.rs`, `app/src/pages/settings/console/mod.rs`, `app/src/fork/watch/{prefs,theme_rows}.rs`, `app/src/pages/settings/controls/mod.rs`, `app/src/collection/mod.rs`, `app/src/collection/desktop_actions.rs` (its test leaves out the Watch pages), `app/src/collection/load.rs` (a load is dropped when the space changed under it) | Watch theme preset, Watch settings registration, per-space prefs, editor lock, source/grid-filter helpers, filter panel and one-time migration of game-shaped Watch files; the controller's options are global, so they are read from and written to the Games prefs whatever space is on screen. `console/sources.rs` also draws the Watchlist/Favourites rails: a shelf entry matches its card by id and kind, not by the snapshot's provider, which is provenance (`docs/WATCH-TITLES.md` P4). `layouts/grid.rs` also carries the Watch grid's sort chip labels (`Popular`, `A–Z`, `Newest`, `Last played`), and the three Watch fields of `Filters` (`kind`, `genre`, `provider`); My list (source `shelf`, `app/src/fork/watch/my_list.rs`) is a grid whose `list` field picks the watchlist, the favourites or what was watched, `layouts/mod.rs` opens it from the home's row and gives Watch its own empty page, and `layouts/shelves.rs` counts titles there, not games; Watch has a theme of its own, **Hearthdeck** (upstream's base under our name), which the picker lists first and the one reset goes back to (`prefs::{own_theme, built_in, reset}`). **The pages are the person's, not the theme's** (`app/src/fork/watch/pages.rs`): which there are, their order, layouts and My list's lists live in `console-watch.json` beside the theme, whose `tabs` are written from them (`themes::update_for`, `prefs::load`); the Customize panel opens on "This page" and "Pages" in Watch (`console/watch_pages.rs`), where the home's rows (`homeRails`) are also turned on, moved and added. A built-in theme is kept as it was when taken, so what upstream changes in it later arrives except where the person changed it (`prefs::follow_the_theme`). The order is the one `app/src/fork/watch/filters.rs` applies. The Filters panel itself is upstream's: `filters.rs` draws the shared scaffold (header, count, body, scroll state and focus reveal) for both spaces and `watch_panel.rs` supplies only Watch's rows.. On the Watch home a layout with a main row (Cinema, Xbox, Dashboard, Spotlight) puts the page's first row there under its name (`home_lead_title`) and leaves it out below (`home_lead`): upstream's main row is the last played, which here lists what was finished | active |
| F-009 | `.github/workflows/{release,flatpak,windows-packages,release-cache,cache-cleanup}.yml` | upstream release and cache workflows guarded to the upstream repository | active |
| F-010 | `app/src/collection/{actions,game_actions,render_focus,grid_drawer}.rs`, `app/src/collection/focus/mod.rs`, `app/src/collection/console/{mod.rs,game/mod.rs,layouts/spotlight/mod.rs}` | Native Watch playback: the stream list and Play action on both detail surfaces | active |
| F-011 | `docs/ARCHITECTURE.md` | the watch crate map (the fork-owned watch crates are absent upstream) | active |
| F-012 | `app/src/collection/console/mod.rs`, `app/src/collection/console/game/mod.rs`, `app/src/collection/console/layouts/spotlight/mod.rs`, `app/src/collection/hltb_ui.rs`, `app/src/console/mod.rs`, `app/src/console/input.rs`, `app/src/console/kit.rs`, `app/src/console/sound.rs`, `app/src/console/input/gilrs_pads.rs`, `app/src/console/input/sdl_pads.rs` | a fork-owned film page for Watch titles — `console/watch_page` is an addition in the containment list, not a deviation — reached through one dispatch seam: the seven questions the shell asks, no HowLongToBeat lookups for a film, and the **L3 / R3** stick clicks its trailer and watch-later presses use, carried by every input backend (the SDL buttons themselves are upstream's since it added them for the overlay; `crates/platform` is no longer edited for them). Upstream's detail-page layouts are never edited for the page: `docs/WATCH-PAGE.md` is the design and the tests in `app/src/fork/seams.rs` enforce it | active |
| F-014 | `app/src/collection/store_media/mod.rs` (`sync_store_media`) | no store media and no Steam lookup by name for a Watch title: a film has no store page, and its name would otherwise be searched on Steam as a game title | active |
| F-015 | none since 2027-01-01 (was `MAX_TABS`) | at most six tabs instead of four. Upstream dropped the limit, so a theme and the Watch space have as many as they want | **retired** |
| F-018 | `.github/workflows/fork-release.yml` (the build step's `env`) | the release build carries the fork's application credentials — TMDB's API key from the `TMDB_API_KEY` secret (`HEARTHDECK_TMDB_API_KEY`) and Simkl's client id from `SIMKL_CLIENT_ID` (`HEARTHDECK_SIMKL_CLIENT_ID`) — because neither provider has an anonymous login and both authenticate the *application* | active |
| F-017 | `crates/backup/src/catalog.rs` (one rule in `classify_config`) | Watch's provider credentials (`<provider>-auth.json`) are `Part::Logins` instead of `Settings`: a backup may exclude them, and the cloud sync never uploads logins. Watch's history, shelves and settings stay `Settings`, so a restore keeps them | active |
| F-016 | `app/src/console/theme_rows/{,commands,host}.rs`, `app/src/console/themes.rs`, `app/src/collection/console/{mod,sources}.rs`, `app/src/collection/console/layouts/{cinema,carousel,dashboard,grid,xbox,spotlight}`, `app/src/collection/console/{hero.rs,game/{mod,hero,sheet,tabs}.rs}`, `app/src/pages/settings/{console_mode/{editors.rs,preview/layouts.rs},controls/mod.rs}`, `crates/i18n/locales/*` | themes are **presented per space**: `space_theme::validate` runs on every load and change (removes only what a space cannot draw) and `present` runs when a theme is taken (adds the tabs and rails Watch needs, never renames, and keeps one tab of everything — a preset's second one is the games' Library grid, which does not follow it into Watch). Watch edits its own tabs, shelves and hero — the sources, shelf kinds and hero lines are the space's — and the desktop editor only ever writes the Games prefs (`File: app/src/console/theme_rows/host.rs`, `ThemeState::new`) | active |
| F-019 | `app/src/collection/{vm,data,card,list_row}.rs`, `app/src/collection/console/{tile.rs,layouts/carousel.rs,layouts/spotlight/row.rs}` | a Watch title **no source here can play** is dimmed **whatever the theme's "grey uninstalled" says**: one `CardVm.imported` field (+4 lines with its test fixture), its assignment (one line in `data.rs`, calling `app/src/fork/watch/sources.rs::dimmed` — a placeholder, or a film whose stream probe came back empty — like every other read of the projection), and **five** grey conditions that all call one rule, `sources::greyed(theme_switch, installed, dimmed)` = the theme's switch only decides the *not installed* reason, so the fork's dim is ORed outside it (`card.rs`, `list_row.rs`, `console/tile.rs`, `console/layouts/carousel.rs`, `console/layouts/spotlight/row.rs`). A title with no art at all fades (opacity 0.55) instead of greying a picture it has not got. Seven files, +12/−6 lines before the rule; 2026-11-27 fixed the AND that had kept every grey off | active |
| F-020 | `crates/i18n/src/lib.rs` (`Lang::COMPLETE`), `crates/i18n/tests/coverage.rs` | **English is the language this fork keeps up** (maintainer's decision, 2026-12-25): its own strings get no translations, in any language. Every locale file is upstream's, taken as it is, and stays selectable in Settings; a key it lacks shows in English. The Watch translations written before that stay until their English changes, then go. `coverage.rs` therefore no longer asks for missing translations; it still checks that the ones present are used and fit their key | active |
| F-021 | `app/src/collection/{data,actions}.rs`, `app/src/collection/console/{mod.rs,tile.rs,layouts/{grid,spotlight/parts,dashboard,wheel}.rs}` | the cover's caption, the "New" badge and the console facts are the **space's**, not the games': Watch shows the watched time or its state instead of "Not Played" (`build_groups` takes the space; one line at the call site), a release from the last week instead of the added date (`tile_is_new`, one line where the badge was computed), and the length instead of How Long To Beat, which is not asked for a film — named for what the sources give (a film's **Runtime**, a show's **Episode runtime**) with **Time to binge** for a series, every episode it lists at that length. The focused title's merged metadata is asked once it rests (debounced with the background art in `console_focus_game`, the page's own week-long cache), so the cards print its genres and length when the answer arrives and the projection's values until then. The rules live in `app/src/fork/watch/sources.rs` and `watch_playback.rs`; the files are already registered (F-016, F-019), this row is the new behaviour. A title in Watch has no game status, so no layout draws its pill (`console_status`) | active |
| F-023 | `app/src/collection/console/activity.rs` (`console_notify`, `push_toast`, `message_tone`), `app/src/images.rs` (the terminal cover failure and the empty chain), `crates/images/src/{lib,error,tests}.rs` (`ImageError::AllFailed` says whether the picture is **missing** or could not be loaded) | the Watch space speaks through **upstream's own console notification** — the top-right card a background task's toast uses, with its queue of three and its tones — instead of the desktop toast it had inherited, and a cover that never loads reaches the log (every image failure was `debug`, which a shipped run does not keep): a load that **failed** at `warn`, a picture that is **not there** (404, a page where an image should be) at `info`, because a source without art answers that. One rule decides the grey (`sources::greyed`), so the theme's switch only covers the *not installed* reason | active |
| F-022 | `app/src/main.rs` (`mod fork;`), `app/src/collection/focus_left.rs`, `app/src/collection/context_menu.rs`, `app/src/collection/nav_tabs.rs`, `app/src/collection/nav_menu.rs` (the Watch row of the ☰ menu), `app/src/collection/ext_glue.rs` | the fork module root, and the two desktop surfaces that gate their game-only rows on `Space::capabilities()`: no install, settings or playtime row in the focus panel for a film, and no install or manage verbs in its context menu. Registered late — these lines had been edited since F-010 without a row; the header strip's first tab names the space on screen (Watch), and an extension opening a game's page passes the context the fork's `open_game_page` takes | active |

| F-024 | `app/src/collection/console/layouts/{mod,grid,cinema,carousel,spotlight/mod,xbox,dashboard,wheel}.rs`, `app/src/collection/console/sources.rs`, `crates/i18n/locales/*/watch.json` | **a console list keeps the order it was drawn in while the library reloads.** A catalogue page landing (the Watch tabs) reloads the whole library — fourteen times in twenty seconds on one real session — and upstream's layouts re-sort from scratch on each load, so every cover after an arrival moved and the focus left the person's game. In **Watch** the fork draws every list through `layouts::DrawnOrder` (append-only until the person changes sort/filter/search/tab, or a kept title's sort value moves it) and anchors every list's focus by title (`layouts::FocusAnchor`, each shelf's focused cover included); shelf rows and the Dashboard's mosaic take the same order. The grid's "Loading more…" pill is removed — a page appends with no notice over the covers. Drawn order is Watch's alone since 2026-12-22 (a game just played belongs first, as upstream sorts it); the focus anchor serves both spaces | active |

| F-025 | `app/src/collection/console/{filters,sources,watch_panel}.rs`, `app/src/collection/console/layouts/grid.rs`, `app/src/fork/watch/space_theme.rs`, `app/src/collection/console/watch_page/{mod.rs,sections/extensions.rs}` | **the v2.1.0 extension surfaces in Watch.** A Watch filter row with a list opens its values in upstream's picker (A; ◀ ▶ still step) — genre and provider with a count per value — and the grid's chip bar over the tiles **is** that panel's row list, so a catalogue tab's chips are its source's catalogs, orders and the three key filters it declares (genre, year, rating) rather than the console's fixed set or a source's whole form; the Home draws the console shelves extensions publish (the titles this library has, in the published order, with their surface) and a console theme may declare one (`ext:<id>.<shelf>` is the only shelf kind `validate(Watch)` keeps), both behind the per-shelf switch in Settings → Extensions; a film page offers the extensions' console widgets for the title as rows that open the widget's surface, and draws the extensions' Focus widgets in its Details tab through upstream's own widget host (`build_ext_widgets`), placed by Settings → Appearance → Game sections or each widget's `default_anchor` (mapped onto the page's own sections), with upstream's `grid::ext_data_rows` kept only for data-only extensions; and the console's kept lists are also dropped when a catalogue tab's feed changes (`Inputs::feeds`), because a search can change what a tab shows without a library load | active |

| F-027 | `app/Cargo.toml`, `crates/data/Cargo.toml` | the fork's dependencies (`heronite-watch`, `fork-brand`, `fast_qr`; the binary's name is F-003). `924f25e3` had also moved upstream's `signal-hook` and `libc` under `cfg(unix)` with no fork need; reverted 2026-12-06, so only the fork's own lines remain | active |
| F-030 | `app/src/system/hub/quit.rs` | **a quit does not lose a film.** `fork/watch/quit.rs` keeps the running playbacks and the Stremio service this app started where the quit can reach them: mpv is asked to stop, its position is saved (up to 7 s) and our service is stopped, alongside upstream's own steps and inside its 15 s watchdog | active |
| F-031 | `app/src/collection/console/launch_screen.rs`, `app/src/collection/launch_progress.rs` | **a title starts like a game.** From Play to mpv's first frame a title has upstream's launch screen (console) or launch step with Cancel (desktop), driven by `watch_loading.rs` through `preparing`; the "Starting the Stremio service…" and "Opening the trailer…" notices are gone. B, a click or Cancel calls the play off (for a game they only put the screen away); a failure is said on the screen. With autoplay the screen waits behind the player (`park_watch`) and is there when the episode ends, so the page is not seen between two episodes. A during the countdown starts the next episode at once | active |
| F-032 | `app/src/collection/{metadata_ui,dock,context_menu}.rs` | **films are not sent to the game metadata sources.** "Update metadata" acts on the library on screen, so from Watch it searched the game sources for every film and saved the answers in the games' files. It is refused there with a message that names Settings → Watch → Sources (one guard in `open_metadata_update`, which the palette, Settings → Metadata and the results all go through), and a selection of films offers no Metadata menu (`capabilities().manage`). Not proposed upstream: its library holds only games, so the guard would be dead code there. The automatic fill needs no edit: `crates/watch/src/games_library.rs` marks the titles a status was set on with upstream's own `STATUS_ONLY_KEY` | active |
| F-033 | `app/src/collection/console/session_card.rs`, `app/src/collection/console/launch_screen.rs` | **a title ends like a game.** Upstream's session card also shows once a film or an episode ends, over the title's art, with the words of `app/src/fork/watch/end_card.rs`: how it ended, the times, what it adds up to (`crates/watch/src/ending.rs`) and what is next. Between two episodes the same words are on the launch screen the next one starts from, until its picture is up. The desktop, and a theme with the card off, keep the "Next: …" notice. After three days or more away, the launch screen says where the series was left | active |
| F-034 | `app/src/pages/mod.rs`, `app/src/collection/mod.rs`, `app/src/collection/console/sidebar.rs`, `app/src/console/theme_rows.rs`, `app/src/pages/settings/section.rs`, `app/src/pages/settings/console/mod.rs`, `app/src/collection/nav_tabs.rs`, `app/src/collection/palette/rank.rs` | **the Collection is called Games.** With Watch beside it, "Collection" does not say what is inside. Only the name of the page and its icon change (a gamepad; the emulators take the chip that already stands for them in the groups), with the tests that read them. Routes, types, theme and extension names stay `collection`, and so do upstream's sentences ("Remove from Collection"): renaming those would touch some fifty lines that upstream edits | active |
| F-035 | `app/src/collection/console/mod.rs`, `app/src/collection/console/sidebar.rs`, `app/src/collection/console/layouts/{mod,dashboard}.rs`, `app/Cargo.toml` | **Home, the start screen over both spaces** (`docs/HOME.md`), **and the YouTube space** (`docs/YOUTUBE.md`). Home's screen is ours (`crates/home`, `app/src/collection/console/home/`): upstream's console gains a `Screen::Home`, the menu an item, and each question the shell asks (presses, hints, what to draw, where B goes) one branch. YouTube has no screen: it is a third `Space`, drawn by upstream's layouts as Watch is. A site that asks about playing or watching asks `Space::watches()`, one about videos alone goes to `app/src/fork/watch/videos.rs`, and the presses are in `app/src/collection/console/youtube/`. The Dashboard's `week_secs` is shared, so the week counts the same in both | active |
| F-029 | `.gitignore` | the fork's own ignores: `.cache/` and a person's film list (`filmow-dump*.json`); upstream ignores `__pycache__/` itself since v2.3.0 | active |

`scripts/fork/check-register.py` checks this table against the tree: every
upstream file the fork edits must be named here or differ only by the F-005
rename (whitespace aside). `fork-ci.yml` runs it on every push to `fork/main`.

F-019, F-021 and F-022 are the Watch titles transition's registered deviations so
far, and F-012's file list is the seam table's.
F-026 (one branch in `app/src/collection/copies.rs`, so "Play with
\<provider\>" reaches the Watch picker for a copies group) is reserved by
`docs/WATCH-TITLES.md` §2 and is registered when that phase lands, i.e. when a
second stream provider ships.

### Conflict log

Append one entry per reconciliation that required a manual conflict resolution:
date, upstream commit, files, and resolution.

- **2026-11-14, upstream `bffbe5bc`** (27 commits; the French locale and the
  "Back to game" overlay work among them). Three files and three locale files
  conflicted, all where the F-005 rename met new upstream copy:
  - `app/src/collection/focus_left.rs`: upstream's "Back to game" arrow beside
    Play, kept for games and disabled in the Watch space (which has no install
    or launch of its own).
  - `app/src/overlay/panel/rows.rs`: upstream's new "Back to game" row and its
    `game_away` condition, with the fork's "Back to Hearthdeck Hero" row.
  - `app/src/overlay/window/windows.rs`: upstream's notice/foreground fix, with
    the fork's window titles.
  - `crates/i18n/locales/{de,es,pt-BR}/overlay.json`: upstream's new keys, plus
    the renamed "Back to Hearthdeck Hero" key.
  - `crates/i18n/locales/fr/**`: French is new upstream, and the fork's English
    strings are renamed. Every French key whose English text carried "Heronite"
    was renamed with its text ("Hearthdeck Hero"), and `fr/watch.json` is new
    for the Watch strings.

- **2026-11-15, upstream `46441a4f`** (74 commits, v1.7.0: store media and
  trailers, the quick launcher, the Controller settings page, Steam links,
  MangoHud, console sounds). Ten files conflicted, again where the F-005 rename
  and the fork's spaces met new upstream code:
  - `app/src/collection/focus/mod.rs`: upstream's new Store media and Links
    sections kept, and both hidden in the Watch space along with screenshots,
    timeline, related and achievements — a film page carries the streams
    instead (F-010).
  - `app/src/console/themes.rs`: the fork's per-space prefs kept. Upstream's
    controller-option installation is grafted onto the *Games* prefs, which own
    the global controller options; a Watch update never writes them (F-008).
  - `app/src/pages/settings/section.rs`: upstream's Controller and Quick
    launcher sections merged into the App group, beside the fork's Watch group.
    `GROUPS` stays 7 and `ALL` grows 24 → 26.
  - `app/src/system/hub/launch.rs`: upstream's `exit_when_idle` branch (a quick
    launcher instance stays, so it does not wait for the notice) with the
    fork's notification title (F-005).
  - `crates/i18n/locales/fr/{console_settings,dialogs,epic,overlay,settings_pages,stores_pages}.json`:
    French is the fork's rebranded copy, so upstream's file was taken whole and
    the rename re-applied rather than merged hunk by hunk. Upstream now ships
    French for `quick_launch` too (new file, rebranded).
  - Rebranded outside the conflicts, in Rust strings and locales together
    (the coverage test matches them): the 12 keys upstream added in
    `epic.json`, `quick_launch.json` and the Stores → Steam copy, plus
    `de/es/pt-BR/quick_launch.json` and the new `epic.json` and
    `stores_pages.json` keys.
  - One new cross-file collision, resolved towards upstream because
    `watch.json` is fork-owned: upstream's `dialogs.json` now translates
    "Unlink" and "Not linked", so `watch.json` in de/fr/pt-BR takes upstream's
    text (de "Verknüpfung entfernen", fr "Non associé", pt-BR "Desvincular" and
    "Não vinculado").

- **2026-11-16, upstream `7a5feddf`** (16 commits, including the fork's
  Ludusavi emulator-manifest fix merged as `19181c55` with two review
  follow-ups). Four locale files conflicted, again where the F-005 rename met
  new upstream copy:
  - `crates/i18n/locales/{de,es,fr,pt-BR}/quick_launch.json`: upstream's file
    was taken whole and the rename re-applied, adding "Hearthdeck Hero could
    not read the library, so no games are listed." and "{key} needs Ctrl, Alt
    or {logo} with it; only the F keys, Print Screen and Pause work alone or
    with just Shift.".
  - Rebranded outside the conflicts (F-005), in the code the locales must
    match: `app/src/quick_launch/view.rs` (the new "could not read the
    library" string) and `app/src/quick_launch/window.rs` (the window title is
    `fork_brand::NAME`).

- **2026-11-20, upstream `14562ee6`** (16 commits: animated backgrounds and
  their ffmpeg pill, SteamGridDB style filters, covers and console background
  fixes). One file conflicted; the rest auto-merged, the fork's Watch surfaces
  untouched:
  - `crates/i18n/locales/fr/common.json`: upstream's new Wine-settings copy
    (Edit, Remove, "Choose the Wine prefix folder", …) met the rebranded file.
    Upstream's block was taken whole — none of it carries the app name — and
    the rest of the file keeps its French.
  - Rebranded outside the conflict (F-005), in code and locales together: the
    animated-background description upstream added to
    `app/src/pages/settings/appearance/look.rs` and
    `crates/i18n/locales/{de,es,fr,pt-BR}/settings_pages.json` ("Pauses while a
    game runs or Hearthdeck Hero is in the background.").

- **2026-11-21, upstream `72463208`** (the Playnite transfer and the console
  overhaul). Sixteen paths conflicted where upstream's rewrites met the fork's
  spaces and the F-005 rename:
  - `app/src/pages/settings/console.rs` → upstream split it into
    `console/{mod,find,sidebar}.rs`. The old file stays deleted and the fork's
    Watch group moved into `console/mod.rs`: the group itself, the five rows and
    the five apply arms.
  - `app/src/collection/console/layouts/{cinema,carousel,spotlight/mod,spotlight/parts}.rs`:
    upstream's versions taken, the fork's seams re-applied — the Watch wording
    of a playtime (`watched_or_played`, and "Watched" as its label in the new
    facts panels), the film page's own line and its L3 trailer hint, the Cards
    zone, and no whole-block `motion::enter_from` (upstream replaced it with
    per-part reveals).
  - `app/src/collection/console/game/mod.rs`: upstream's visibility change, and
    `game_page_scrolls_text` keeping the film page's always-scrolls branch.
  - `app/src/console/kit.rs`: upstream's `draw` signature, with the fork's L3/R3
    keys.
  - `app/src/collection/store_media/mod.rs`: upstream's `media_wanted()`, with
    the Watch guard beside it.
  - `crates/data/src/console_theme/mod.rs` and
    `crates/metadata/src/sources/builtin/mod.rs`: upstream's copy.
  - `app/src/dialogs/settings_panel/console.rs`: upstream's `.under(...)` row,
    with the fork's copy.
  - `crates/i18n/locales/{de,es,fr,pt-BR}/{settings_pages,system}.json`: resolved
    key by key — the fork's "Hearthdeck Hero" wording kept, upstream's new keys
    added, the keys upstream retired dropped (the coverage test found them).
  - Rebranded outside the conflicts: `console/activity.rs`,
    `console/now_playing.rs`, `pages/settings/console/sidebar.rs` and their
    locale keys (`console_activity.json`, `console_launch.json`).
  - Also: upstream keeps **Classic** as the base rather than an offered preset,
    so `presets::by_id("classic")` is `None`; Watch resolves its base through
    `fork::watch::prefs::preset` and `theme_rows::base_theme` (F-008).

- **2026-11-22, upstream `477a8d18`** (v1.8.0, 58 commits: the "how do you want to play"
  ask, the hidden games' PIN, one AntiMicroX profile per player, the EA account, Xenia and
  the Xbox 360 ROM folders, the sorting name, the desktop controller, quick launch's Enter
  and the Hero overview's cover). Sixteen paths conflicted, each one the F-005 rename or a
  fork seam meeting upstream's rewrite:
  - `app/src/collection/load.rs`: upstream's `ask_on_play`, and `hidden_lock::shown`, inside
    the fork's `Space` dispatch — `heronite_watch::library::library` for Watch, upstream's
    `Library::load_with` for Games. Everything else upstream reads through `data_paths` is
    read through `lib.paths`, as the Watch space needs (F-006).
  - `app/src/collection/mod.rs`: upstream's `desktop_pad` field and its initializer, beside
    the seven Watch fields and the five Watch modules the space keeps (F-006, F-008).
  - `app/src/collection/console/game/hero.rs`: upstream's facts line without the status
    pill, calling the fork's `&self` `console_facts`; `facts_table` stays `pub(crate)` for
    the film page (F-012).
  - `app/src/collection/console/layouts/mod.rs`: upstream's spelling of the same reach —
    `pub(in crate::collection::console)` where the fork wrote `pub(super)` — taken, so the
    film page still reaches it. No fork hook lives in this file.
  - `app/src/collection/console/layouts/grid.rs`: the fork's Watch `retain_and_sort` branch
    kept, with upstream's `heronite_data::organize::title_order` taken in the games branch
    (F-008, F-021).
  - `app/src/dialogs/settings_panel/advanced.rs`: upstream's AntiMicroX section, with the
    fork's help line rebranded.
  - `app/src/pages/clients/{console,render}.rs`: upstream's disabled-while-busy "forget"
    row, with "Remove from Hearthdeck Hero" in the copy.
  - `app/src/pages/settings/quick_launch.rs`: upstream's two Enter lines (focused or not),
    with the space's "Hearthdeck Hero" in the second.
  - `crates/i18n/locales/{de,es,fr,pt-BR}/quick_launch.json` and
    `crates/i18n/locales/fr/settings_panel.json`: upstream's file taken whole and the
    rebranding re-applied — 24, 24, 24, 24 and 28 strings.
  - `Cargo.lock`: `fork-brand` and upstream's `getrandom 0.3.4` together.
  - `docs/ARCHITECTURE.md`: the watch crate map kept, with upstream's Xbox and EA logins in
    the `epic-login` line.
  - Rebranded outside the conflicts (F-005), in Rust strings and locales together (the
    coverage test matches them): the eleven keys upstream added — the quick launcher's
    Ctrl K clash (`quick_launch.json`), the hidden games' PIN (three in
    `hidden_games.json`), the interface's graphics card (four in `settings_pages.json`),
    the desktop controller's row (`settings_controller.json`) and the EA account (two in
    `ea_account.json`) — plus the quick-launch test expectations in
    `app/src/collection/palette/launcher.rs`, whose titles the app already drew rebranded.
    `"Heronite Player"` in `services/clients/ea_account.rs` stays: it is the name
    `HERONITE_DEBUG_EA_ACCOUNT` shows, not shipped copy.
  - No new seam: `app/src/fork/seams.rs` is unchanged, and its eight guards pass.

- **2026-11-27, upstream `fc3b5f31`** (107 commits: a store's own install folder, a
  client's games out of its Wine prefix, the overlay's media-player controls, controller
  batteries read by drivers ported from BatteryHub, the main window's screen, the replays'
  PipeWire sound, the DLsite metadata extension, the console sheets' fit). Eighteen paths
  conflicted, in two shapes: upstream's rewrite meeting a fork seam, and the F-005 rename
  meeting new upstream copy.
  - `app/src/console/kit.rs`: upstream collapsed three glyph tests into one table
    (`each_controller_family_marks_its_buttons`). Its table is taken, with the fork's
    three **L3** rows inserted where the film page's press reads them — Xbox `LS`,
    Deck and PlayStation `L3` — the F-012 seam those rows cover.
  - `app/src/overlay/labels.rs`: upstream added "music" to the Settings → Overlay blurb;
    its two sentences are taken with "Hearthdeck Hero" in place of the app name.
  - `crates/i18n/locales/{de,es,fr,pt-BR}/{epic,overlay,settings_panel,windows_overlay}.json`:
    upstream's side taken whole and the rename re-applied, which adds the Epic account
    text upstream rewrote, the Steam rows (background start, keep the window away), the
    overlay blurb with music, and Windows overlay's two new keys. The fork's rebranded
    keys are replaced by the rebranded upstream ones, so the English key still matches
    the Rust string.
  - Rebranded outside the conflicts (F-005), in code and locales together (the coverage
    test matches them): the two Steam rows upstream added
    (`dialogs/settings_panel/{general,console}.rs` → `settings_panel.json`), the store
    install folder's sentence (`pages/store_folder.rs` → the new `store_folders.json`),
    and the play-time notice (`crates/launch/src/runtime/process.rs` → `system.json`,
    where the French value was already rebranded and its key was not).
  - Left as they were: `console_controls.json`'s two pending strings (F-005), and the
    `crates/launch` error text upstream words "the release Heronite expects" —
    `store_tools.rs` and `galaxy.rs` already carried it before this reconciliation, and
    it is outside F-005's registered surfaces.
  - No new seam: `app/src/fork/seams.rs` is unchanged, and its eight guards pass.

- **2026-11-27, upstream `10e74f4f`** (9 commits: RPCS3, shadPS4 and Xenia
  trophies read from the emulators' own files, Eden plus Steam ROM Manager in the
  ROM globs, and the bounds on the trophy readers). One file conflicted, the F-005
  rename against new upstream copy:
  - `crates/i18n/locales/fr/achievements.json`: both sides appended new keys after
    `"{signed} of {total} signed in"` — upstream the achievements settings copy
    (the desktop notification, Steam's own session, the points/XP rows) and French
    for the GOG-of-Comet rows, which this file had never carried. Upstream's block
    was taken whole and the rename re-applied.
  - Rebranded outside the conflict (F-005), in code and locales together (the
    coverage test matches them): the trophies row upstream added ("… from their
    own files on this PC. **Hearthdeck Hero** only reads them. shadPS4 has trophies
    only with its trophy key.") in `app/src/pages/settings/achievements/mod.rs` and
    the four `achievements.json`, plus French's two Comet rows ("Hearthdeck Hero
    runs Comet…", "… Hearthdeck Hero can register Comet's stand-in…"), whose key
    already read that way in the code and in de/es/pt-BR.
  - No new seam, no register change: the merged code touches none of the fork's.

- **2026-12-04, upstream `c584b65f`** (122 commits, v2.1.0: the general-extension
  system and its host process, safe mode, itch.io, GOG playtime sync, Apollo as a
  second Sunshine dialect, the console filter lists, the restored-games list and
  the screenshots' monitor). Thirty-six paths conflicted; three shapes:
  upstream's rewrite meeting a fork seam, the F-005 rename meeting new copy, and
  the fork's watch crates building on APIs upstream changed.
  - `app/src/collection/console/filters.rs`: upstream replaced the fixed
    Status/Category rows with `Pick` (`super::choices`): every game filter with a
    list, opened by A. Its file is taken, and the fork's Watch panel re-applied on
    top (F-008): `Item::{Catalog, Filter(usize), Sort, Kind, Genre, Provider}`
    beside upstream's `Pick`, the catalogue path's early returns, and the Watch
    rows in the pad's match and hints. `render_console_filters` draws the Watch
    rows through the shared panel scaffold (since 2026-12-15,
    `watch_panel::watch_filters_body`); `filters_hints` lost its Watch-only
    "Media type" branch (A on the search field is "Type" in both spaces).
  - `app/src/collection/console/layouts/grid.rs`: upstream's `Filters` gained
    `store`, `system` and `genre` (by name) and `SORT` grew a fourth order; the
    fork's `kind` and `provider` sit beside them (the genre is shared: the games'
    and the Watch grid's). Upstream moved the game filtering to
    `choices::filtered_keys`, so the fork's `keys` became `watch_keys` (Watch's
    own rules, `fork/watch/filters.rs`), called from `grid_keys` when the space is
    Watch — `DrawnOrder` (F-024) kept around both. `chips` now returns `Vec` with
    upstream's dynamic `Chip::all` list; a Watch tab still returns its five
    (media type, sort, genre, provider, search) behind `WATCH_CHIPS`. The pad's
    chips take `Chip` for games and the fork's index for Watch.
  - `app/src/collection/console/sidebar.rs`: upstream's extension entries
    (`Item::Ext`, `Extensions`, the `named` bookkeeping) inside the fork's
    Collection/Watch space items; `sidebar_current` takes `cx` for
    `menu_items(cx)` and still prefers the space's item.
  - `app/src/pages/settings/section.rs`: the App group gains `Section::Extensions`
    (F-008's Watch group stays), `ALL` is 29, and the blurbs take upstream's
    Extensions line rebranded.
  - `app/src/collection/focus/mod.rs`: upstream orders the page's sections
    through `Block` (its own and the extensions'), so the fork's streams section
    (F-012) follows the Overview inside that loop and the two-column path keeps
    `main.children(watch)`; the film-space hiding of screenshots, media, links,
    HLTB, timeline and achievements is kept.
  - `app/src/collection/{load,mod}.rs`: upstream's `ext_library_loaded` and
    `with_ext_overlay` beside the fork's rails reload, opening title and
    `watch_import_tick`.
  - `app/src/collection/console/{sources,tile}.rs`, `extras.rs`, `theme_rows.rs`:
    both sides' additions — upstream's `Shelf::surface` and cached `values`
    beside `shelf_orders`, the extension card badge beside `CollectionGame`,
    upstream's extension-shelf kinds inside `Space::Games`, upstream's Wine
    comment rebranded.
  - `app/src/collection/console/layouts/mod.rs`: both `SORT` and `WATCH_SORT`
    re-exported.
  - `app/src/pages/settings/{about,console/mod,integrations}.rs`,
    `app/src/dialogs/themes/mod.rs`, `app/src/services/session.rs`,
    `app/src/system/cli.rs`, `crates/epic-login/src/main.rs`: upstream's rewrite
    with the fork's identity — the Wine row's `then(...)` with "Hearthdeck Hero
    {version}", the Extensions console rows beside the five Watch ones, Sunshine's
    `{host}` strings rebranded, `make_your_own`'s shared helper with the fork's
    guide URL (its `url` is now `&str`), the game's monitor beside the portal's
    app id, the help text's `ext` subcommands, and the login window's
    `hearthdeck-hero-epic-login` name with upstream's `initial_title`.
  - `crates/i18n/locales/{de,es,fr,pt-BR}/{integrations,settings_pages,collection}.json`:
    upstream's files taken whole and the rename re-applied — the Sunshine copy's
    `{host}` keys replaced the fork's "Sunshine" ones, the removed-games keys and
    the graphics-card row follow, and French's whole collection file (609 keys)
    came from upstream. `zh-CN` stays upstream's (F-020).
  - `README.md`, `docs/ARCHITECTURE.md`: upstream's extension docs and the safe-mode
    paragraph rebranded; the ext-host bin line after the watch crates, before
    `epic-login`.
  - `packaging/{nfpm.yaml,copr/heronite.spec}`, `scripts/{appimage,install,package-smoke,packages}.sh`:
    upstream's `heronite-ext-host` shipped beside the fork's binaries and desktop
    files. The host keeps upstream's binary name: it is an internal helper found
    next to the running binary (`crates/ext/src/supervisor.rs`), not user-facing
    copy, and renaming it would edit two upstream call sites for no visible gain.
    `packaging/linux/app.heronite.Heronite.desktop` stays deleted (upstream
    modified it; the fork's `app.hearthdeck.Hero.desktop` is its own).
  - No new seam: the fork's files stay in the register's rows, `app/src/fork/seams.rs`
    is unchanged, and its guards pass. Branding outside the conflicts: the About
    version line and the Sunshine notes (F-005). The general-extension copy
    upstream added (`crates/ext`, the manager dialogs, the settings page) is not
    branded yet — recorded in F-005.

- **2026-12-15, upstream `98c02f33`** (100 commits, v2.2.0: Playnite import
  options and Game Activity sessions, the Windows tray's own menu with game
  pictures and favourites, the gamescope section with HDR and sharpness, MAKO
  frame generation, the Nix flake, focus-only playtime, unified Steam discovery
  and live install/uninstall, the 4K background freeze fix, Heroic store
  installs, metadata unlink/clear and the opt-in LizardByte GameDB source,
  the whole Ubisoft Connect library, installed/not-installed grouping,
  extensions' `system.hardware` and `default_anchor`, the quick launcher's own
  title and disable-while-running option, and Russian and Turkish). Five files
  conflicted:
  - `app/src/pages/settings/updates.rs`: upstream's `Package::Nix` row kept,
    with the fork's branding on all four package-manager lines.
  - `app/src/quick_launch/window.rs`: upstream's own quick-launcher title
    (`#504`) kept and rebranded to "Hearthdeck Hero - Quick launcher" (F-005).
  - `app/src/services/update/mod.rs`: upstream's `manager_update` doc comment
    mentioning Nix, rebranded.
  - `crates/i18n/src/lib.rs` and `crates/i18n/tests/coverage.rs`: upstream's
    `TRANSLATED` grows to seven languages (adding `ru` and `tr`), while the
    fork's `COMPLETE` stays the four that have the fork's strings (`pt-BR`,
    `es`, `de`, `fr`) — F-020 updated for `ru` and `tr`.
  - Rebranded outside the conflicts (F-005), in non-`tr` copy: the new Windows
    tray menu's window title (`app/src/system/tray/menu_window.rs`) and the
    quick-launcher hotkey description (`app/src/quick_launch/hotkey.rs`).
    Upstream's new `tr!` copy and locale keys are branded at runtime and the
    coverage test passes unchanged.
  - No new seam: `app/src/fork/seams.rs` is unchanged, and its guards pass.

- **2026-12-22, upstream `d94f9b76`** (222 commits, v2.3.0 and after it: the
  extension platform, the Software page, hooks, emulator installs, header tabs, the
  console's screen saver and system status, the Steam Flatpak, art computed on demand,
  Polish). Eighty-one files conflicted, most of them because `33ffd62d` removed
  comments and unit tests from 1,682 files the fork had renamed strings in.
  - Upstream's side wherever the fork's was only the rename. A test upstream dropped is
    dropped here; the tests of the fork's own behaviour stay.
  - Retired: **F-013** and **F-028** (upstream removed both tests), the `__pycache__/`
    half of **F-029**, and the fork's per-space copies of the cover, stage and family
    chains in `app/src/collection/load.rs`. Upstream's `ArtChains` reads the loaded
    library's own paths, so it serves Watch as it is.
  - `CollectionGame::details` is now accessors (`genres()`, `release_date()`,
    `critic_score()`): the Watch files read those. The Watch grid's A-Z order is
    upstream's `title_order`, the games' own.
  - `app/src/collection/nav.rs`: upstream's pinnable rows and header tabs, with the
    Watch row and the switch back to Games.
  - `app/src/collection/focus_left.rs`: the space's capabilities *and* upstream's
    hidden parts (`UiPart`) both decide a row.
  - `docs/ARCHITECTURE.md`: upstream's tables, with the Watch crates as one of them.
  - French, Chinese, Russian, Turkish and Polish: upstream's files untouched (F-020).

- **2026-12-23, upstream `4b95d7b1`** (v2.4.0 and after it: emulated games by system,
  merging ROM versions, Steam DLC, half stars and grades out of 100, the game settings'
  side menu, View options in tabs, NixOS launches). Thirteen files conflicted:
  - `app/src/collection/console/{hero,tile}.rs`, `layouts/{carousel,spotlight/mod}.rs`:
    upstream names a ROM's system where it named the store (`console_origin`). Taken for
    Games; a film keeps its catalogues. `watch_facts::facts_line` takes that origin.
  - `app/src/console/theme_rows.rs`: the "One per system" shelf, "System" for
    "Platform" and the genre tabs, in the Games branch; Watch's lists are unchanged. Its
    new test passes the space.
  - `app/src/collection/focus/mod.rs`: upstream's `arrangement` and DLC section; a film has
    no DLC, and its streams still follow the overview.
  - `app/src/collection/load.rs`: the ROM versions' system check, after the fork's `Space`
    dispatch; `settings_loaded` beside the Watch rails.
  - `app/src/collection/{data,render_focus}.rs`: `Caption::rating` for `stars`, and
    `with_late_rows` with the row still found by `DetailField` (F-021).
  - `app/src/collection/console/sources.rs`: both test modules, as one.
  - `app/src/dialogs/settings_panel/advanced.rs`, `app/src/pages/settings/updates.rs`:
    upstream's side; the fork's was only the rename, which `tr` does at runtime (F-005).
  - `app/src/pages/settings/console/mod.rs`: imports.
  - Outside the conflicts: the new `copr` job of `release.yml` has the repository guard
    (F-009), and `Cargo.lock` has the fork's crates at 2.4.0.
  - No new seam: `app/src/fork/seams.rs` is unchanged.

- **2026-12-25, upstream `377da4d9`** (after v2.4.0: one shape for every dialog, drawer
  and menu, settings sections in families, Linux sandbox permissions, Japanese). Eight
  files conflicted:
  - `app/src/collection/nav.rs`: upstream moved the ☰ menu to `nav_menu.rs`; the Watch
    row and the switch back to Games moved with it (F-022). The Statistics page of each
    space stays in `nav.rs`.
  - `app/src/pages/settings/section.rs`: upstream's order and families, with the Watch
    group second, as before.
  - `app/src/collection/console/layouts/spotlight/parts.rs`: the fork's film cards, with
    upstream's Clippy 1.101 line.
  - `app/src/dialogs/whats_new.rs`, `app/src/pages/settings/appearance/mod.rs`,
    `app/src/pages/steam/mod.rs`: upstream's side; the fork's was only the rename, which
    `tr` does at runtime (F-005). `app/src/system/hub/events.rs`: upstream's, with the
    notification's title renamed by hand.
  - `crates/i18n/src/lib.rs`: Japanese is one more of upstream's files (F-020).

- **2026-12-25, upstream `f1d555ad`** (10 commits: how each game is told to be running,
  Steam games started outside the app, launchers that start a game again). One file
  conflicted, `crates/launch/src/runtime/process.rs`: upstream's side; the fork's was
  only the rename inside a `tr!`, which happens at runtime (F-005).

- **2027-01-01, upstream `25d379039`** (326 commits: v2.6.0 and what followed it. Console:
  Worlds, shelves of each tab's own, whole covers, series in release order, the audio
  output button, captures. "What's new" with every release, play time of games started
  elsewhere, the Steam Web API). Forty-five files conflicted:
  - `app/src/collection/console/sources.rs`: a `Shelf` holds all its games and a limit
    (`all`, `limit`), for upstream's "View all". Our rows are whole lists, so they have no
    limit. `cached_shelves` and `console_shelves` take the tab; the lead (`home_lead`) and the
    drawn order (F-024) are as before.
  - `app/src/collection/console/{filters,mod}.rs`: upstream's scoped grid, search and series
    switch for games; My list, the video search and Watch's results grid keep their branches.
    `show_like` went: upstream's "View all" does it.
  - `app/src/collection/console/layouts/*.rs`: `DrawnOrder` and `FocusAnchor` (F-024) stay
    around upstream's `browse_keys`. Its `sorted_position` holds the focus through a new
    sort, not through a reload, so it does not replace them.
  - `crates/data/src/console_theme/mod.rs`: upstream's, without `MAX_TABS`: **F-015 is retired**.
    `app/src/fork/watch/{space_theme,pages}.rs` no longer count tabs.
  - `app/src/fork/watch/space_theme.rs`: a tab's own shelves pass the same test as the theme's
    (none in Watch, where Settings has the home's rows), and Worlds, which picks a system or a
    genre of games, is a layout of Games only (`layouts_in`).
  - `app/src/console/themes.rs`: the audio output button is one setting for every space, kept
    with Games' like the controller's (F-008).
  - `app/src/dialogs/whats_new.rs`: gone; upstream's folder replaces it and reads this fork's
    releases (`RELEASES_API`, F-001).
  - `.github/workflows/{release-cache,cache-cleanup}.yml`: new, with the repository guard (F-009).
  - `crates/i18n`: Ukrainian is one more of upstream's files (F-020).
  - `README.md`: ours. The rest: upstream's side beside the fork's name or branch.

## Releases

- Cut a release from `fork/main` with the **Fork Release** workflow
  (Actions → *Run workflow*; `fork/main` is the default branch, so the button
  is offered) or with `scripts/fork/release.py --publish`. It gates the
  branch, computes `v<upstream>-hearthdeck.<counter>` and the notes from the
  commits, tags, builds the `hearthdeck-hero` packages and publishes the
  unsigned Arch repository to `gh-pages`. Never tag `main`.
- The annotated tag's message *is* the release notes: the fork's changes (its
  own commits), then upstream's highlights with a link to upstream's own
  release notes. `scripts/fork/release.py` writes them and `--check` validates
  a tag; `git show <tag>` is the record of what a release shipped.
- Arch `pkgver` replaces the tag's hyphen with a dot
  (`1.7.0.hearthdeck.1.5.0`); the counter moves with the commits
  (`feat` → minor, otherwise patch). See `docs/RELEASING.md`.
- Keep upstream `release.yml`, `flatpak.yml`, and `windows-packages.yml`
  **disabled** in the fork's Actions settings: they use upstream secrets and
  publish to upstream's package channels.
- Fork Linux packages are `hearthdeck-hero`; the AppImage is
  `Hearthdeck-Hero-x86_64.AppImage`. The updater accepts both the new and old
  asset names during the transition.
- GPL-3.0-only: keep `LICENSE` and `THIRD-PARTY-NOTICES.md`, state the
  modifications in this file, and publish the source for every distributed
  binary.

## Upstream contact

Upstream contact happens only when the maintainer asks for it. The fork does not
open issues, pull requests or branches on upstream on its own initiative, and
nothing is prepared for upstream unless it was asked for. Everything the fork
changes in upstream's files is a fork-side patch recorded in the register and in
`app/src/fork/seams.rs`, merged by us at each reconciliation.
