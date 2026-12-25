# Themes in Hearthdeck Hero

Hearthdeck Hero has two independent theme systems, both inherited from
upstream Heronite and both checked by the engine before anything is
installed:

| | Desktop themes | Console themes |
| --- | --- | --- |
| Changes | the desktop's colours, fonts, icons, background, and the layout of the library, game page, covers and side panel | console mode's tabs, layouts, shelves, covers, background, colours, hints and menu |
| A theme is | a folder (`theme.toml`, `layouts/`, assets) shared as a `.heronite-theme` | one `console-theme.json` plus pictures, shared as a `.heronite-console-theme` |
| Contract | [`docs/extension/themes.md`](extension/themes.md) | [`docs/extension/console-themes.md`](extension/console-themes.md) |
| Made with | `hearthdeck-hero theme new …` and `--theme-dev …` | Settings → Console mode: **All options**, **New theme**, **Export…** |
| Draws on | the desktop: library, Focus page, covers and grid drawer (the four layout files are evaluated in both spaces, but their widgets are the games'; its tokens style every desktop page) | console mode only |
| In this fork | upstream v2.0.0's system, merged | per **space** (Games or Watch), see [below](#console-themes) |

Both contracts are upstream's authors' reference and are kept identical to
upstream `main` (verified 2026-11-29). This page says how they are wired
here, what a theme can change, and what it cannot.

## Desktop themes

The whole system is already in the tree, not just the format:

- `crates/themes` reads and checks a theme, resolves its variants and
  options, stores what is installed, keeps lists and repositories, and packs
  `.heronite-theme` files. It has no UI code.
- `app/src/theme` makes the active theme the source of the app's tokens,
  fonts, icons and radii; `app/src/collection/theme_layout.rs` draws the
  theme's XML layouts.
- `app/src/dialogs/themes` is ☰ → Themes (install, gallery, lists,
  variants, options, recommended look, safe mode), and
  `app/src/services/themes.rs` keeps the theme in use and watches a folder
  being worked on.

### Make one

From a checkout (or through the installed binary; the AppImage takes the same
arguments):

```sh
cargo build --profile quick -p heronite
./target/quick/hearthdeck-hero theme new my-theme --name "My Theme" --author "You"
./target/quick/hearthdeck-hero --theme-dev my-theme
```

`theme new` writes a starter folder — a dark and a light palette, a card
layout, a generated preview, a README and a licence — and `--theme-dev`
draws it, again on every save. **☰ → Themes → Link folder…** does the same
from inside the app.

```text
my-theme/
  theme.toml           required: identity, colours, glass, geometry, look, start
  preview.webp         required: 960 × 600, 512 KB at most (the dark scheme)
  preview-light.webp   optional: the same in the light scheme
  README.md, LICENSE   optional (LICENSE is required by a list)
  layouts/             optional: shell.xml, focus.xml, card.xml, drawer.xml
  icons/               optional: SVG icons that replace the app's
  fonts/               optional: .ttf / .otf, static only
  images/              optional: background pictures
```

Then:

```sh
./target/quick/hearthdeck-hero theme check my-theme --strict  # anything wrong, warnings too
./target/quick/hearthdeck-hero theme pack my-theme            # my-theme-0.1.0.heronite-theme
```

Install the file with **☰ → Themes → Install from a file…**, or point the app
at a Git repository's address. `--safe-mode` starts without a desktop theme
(the saved choice is kept), and a theme that closed the app last time is
turned off automatically.

### What you can personalize

| Part | What the theme decides | Limits |
| --- | --- | --- |
| Identity | `id`, `name`, `version`, `api`, `kind`, `author`, `license`, `homepage`, `description`, `tags`, `base`, `schemes` | id 2–40 lowercase letters/digits/dashes, name 40, author 80, description 300, tags 6 × 24 |
| Palette | `[palette.dark]` and/or `[palette.light]`: `page`, `panel`, `lift`, `text`, `muted`, `accent` required; `on_accent`, `play`, `play_text`, `border`, `selection_ring`, `success`, `warning`, `danger` optional | `#rrggbb`; `text`, `muted` and `accent` must reach 4.5:1 on `page` and `panel`, `on_accent` on `accent`, `play_text` on `play` (the app shifts a colour that falls short, a list refuses it) |
| Tokens | `[tokens]` overrides 41 stable names: play, focus, card, button, segmented, input, nav/header, accent tints, menu/chip, toast, title, drawer and toggle surfaces | names are a public contract; a build never renames one |
| Variants | up to 16 extra palettes the user picks; each changes only the keys it lists | 16 |
| Options | up to 16 switches or choices (`select`, 2–12 choices), each able to change colours; layouts read them in `<when>` | 16 options, labels 60 |
| Recommended look | `[look]`: `cover_corners` (square/soft/round), `density`, `cover_hover` (none/lift/glow), `cover_label`, `cover_stores`, `cover_badges` | applied only when the user asks |
| First view | `[start]`: `view` (`focus`/`grid`), `list` (`covers`/`rows`), restored when the theme is left | user choices win afterwards |
| Fonts | `ui`, `display`, `mono`; family name from the file, plus a bundled file | 4 files, 2 MB each, static `.ttf`/`.otf` |
| Icons | `[icons]`: a key per app icon (its asset name with `_` for `-`), a single-colour SVG the app paints in the surrounding text colour | 64 icons, 64 KB each |
| Background | `[background]`: an image, plus a vignette | WebP/PNG/JPEG, 4 MB, 4096 px a side (16 MP), no animation |
| Glass and shape | `[glass]`: `border_alpha`, `highlight_alpha`, `shadow_alpha`; `[geometry]`: `radius_scale` 0–1.5 | — |
| Layouts | `shell.xml`, `focus.xml`, `card.xml`, `drawer.xml` replace the app's own arrangement of one area each | only these four files |
| Package | folder or zip, preview, README, LICENSE | 16 MB |

Layouts arrange **widgets the app already draws**: `<col>`, `<row>`,
`<stack>`, `<panel>`, `<glass>`, `<scroll>`, `<split>`, `<tabs>`/`<tab>`,
`<when>`, `<widget>`, `<image>`, `<text>`, `<spacer>`, `<divider>`. Sizes,
spacing, alignment, position, backgrounds, borders, radii, opacity, shadows
and gradients are attributes; colours are the palette's (`$page`, `$panel`,
`$lift`, `$text`, `$muted`, `$accent`, `$play`, `$border`, `$ink`, `$bright`,
with `$panel/55` and `gradient(...)`), and corners are px or `$card`,
`$item`, `$tile`, `$drawer`, `$full`. `<when>` can test `window.width`,
`scheme`, `view.mode`, `variant`, your `option.*`, `game.selected`,
`game.installed`, `game.playing`, `game.favourite`, `game.has_logo` and
`game.has_hero`. Each layout file is at most 64 KB, 256 elements and 24
levels deep, and a `<when>` expression is at most 512 characters. The
contract lists every widget id for each file.

The Grid's covers, the list rows, the Focus panel and the grid drawer each
have their layout; a theme without a `layouts/` folder uses the app's own
layout with the theme's colours.

### What a desktop theme cannot do

- **Run anything.** A theme is data: no code, no network, no file reads.
- **Add a widget or an action.** A layout can move, style and hide what the
  app draws; it cannot invent a panel, a button or a data source. Existing
  buttons (`game.play_button`, `game.action_buttons`, the header controls)
  can be placed and styled, never duplicated into a new action.
- **Rename the app's functional labels.** Desktop tabs may use the theme's
  own literal labels (or `@overview`-style translated names) and a layout can
  add static `<text>`; console tabs and shelf titles are the theme's too. But
  buttons, menu entries and settings labels stay the app's translated copy.
- **Animate.** Pictures are static; there are no scripts or transitions.
- **Change console mode, the in-game overlay or Statistics.** Those windows
  stay dark and use the app's own look (console mode has console themes).
- **Make the Watch space's film page a layout target.** The four layout files
  are applied in both spaces, but the widgets are the games'. A theme with
  `focus.xml` (list mode) or `drawer.xml` (grid mode) therefore replaces the
  Watch desktop details with the game widgets: the fork's Streams section is
  not drawn, and the film-specific suppression of screenshots, timeline,
  related, achievements, media and links is bypassed. The console Watch page
  is not touched by desktop themes at all. Until a Watch widget contract
  exists, a theme's colours, fonts, radii, icons, background, cards and
  captions apply to the Watch space, but its detail surfaces are not fully
  themeable.
- **Override the person's settings.** `[look]` is applied only when asked and
  `[start]` only while the theme is on; Covers, Density, the scheme and the
  rest stay the user's.

### Previews and examples

`scripts/theme-previews.sh <theme folder> <game key>` captures
`preview.webp` and, for a two-scheme theme, `preview-light.webp` from the
real app on Hyprland (it uses this fork's binary and data folder).
Three complete desktop themes live in
`crates/themes/tests/fixtures/showcase/` (`bento-grid`, `classic-client`,
`frosted-glass`) with the list that names them, and upstream keeps more in
[heronite-addons-official](https://github.com/RafaelGoulartB/heronite-addons-official/tree/main/themes/desktop).

A theme belongs in its own repository, not in this tree: `crates/themes`
keeps the engine and test fixtures only.

## Console themes

A console theme is one JSON file plus, optionally, its own background
picture. It is edited live in **Settings → Console mode**: pick a theme,
press **All options**, change anything, then **New theme** to name a copy and
**Export…** to write it out. A package adds `format`, `id`, `name`,
`author`, `version`, `description`, `license`, optional `homepage` and
`tags`, and a `preview.webp` at exactly 960 × 540.

```text
my-console-theme/
  console-theme.json   required: the export, plus the package fields
  preview.webp         required: 960 × 540, 512 KB at most
  images/              optional: the theme's own background
  README.md, LICENSE   optional
```

```sh
hearthdeck-hero theme check my-console-theme
hearthdeck-hero theme pack my-console-theme   # my-console-theme-1.0.0.heronite-console-theme
```

What it decides: up to six tabs (`name`, `layout`, `source`), shelves (kind,
title, on) and their limit, the hero, tiles (shape, size, titles, badges,
corners, focus), the background (art, cover, screenshots, game colour, solid
or its own image; dim, blur, motion, silhouette), the interface (accent,
font, scale, clock, date, label, status icons, motion, tab bar, headings),
five colours plus focus text, the controls (hints, hint style, colour glyphs,
sounds, sound style and volume), the game page style, the ☰ menu (style,
side, items), navigation (start-on, A button, wrap), each layout's own
options, and the launch screen. The layouts are `shelves`, `spotlight`,
`cinema`, `dashboard`, `grid`, `wheel`, `carousel` and `xbox`. Controller
glyphs and the confirm button are a user preference (`ControllerPrefs`), not
theme data. Limits: 32 files and 24 MB, `console-theme.json` 256 KB, images
4 MB and 4096 px a side, and an id may not be a built-in's (`classic`,
`minimal`, `pulse`, `cinema`, `arcade`, `hub`, `living-room`).

Keys this build does not know are kept in the theme's `extra` map through
install, presentation and saving. That is where this fork's Watch hint lives
(see below); upstream's schema is unchanged.

### The fork's difference: themes per space

Upstream keeps one console theme. This fork has two spaces, and a console
theme is **presented through the space it is used in** (`docs/FORK.md`
F-015, F-016; `app/src/fork/watch/space_theme.rs`):

- The Games space stores its theme in `console.json`; the Watch space stores
  its own in `console-watch.json`. The two are edited independently
  (Settings → Console mode writes the space that is on screen), and the
  Games space's editor never writes the Watch prefs.
- When a theme is **taken**, `present` adds what the space needs: the Watch
  space gets `Movies`, `Series` and `Shelf` tabs when room is left, keeps the
  theme's first "everything" home (the second is the games' Library grid),
  and takes its rails from Settings → Watch → Home instead of the theme's
  shelves. The Games space drops `type:*`/`shelf` tabs, `provider:*` shelves
  and the `watch`/`games` menu entries.
- On every load, `validate` removes what the space cannot draw and keeps the
  space's fixed structure: Watch gets its Statistics/Customize menu entries
  and a home tab when it has none, and a theme's "All games"/"Games" home is
  renamed "Watch"; Games keeps the shell's own space switch. It is
  idempotent, so a person's own tab edits survive a restart.
- The tab ceiling is six (upstream: four), because the Watch home, movies,
  series and shelf already fill four. In Watch the tabs are the
  person's pages (☰ → Customize → Pages and This page), so a theme gives them
  their layouts and nothing else. Watch starts from
  **Hearthdeck**, a theme of its own (upstream's base under our name): the
  picker lists it first, and every reset goes back to it.
- A theme cannot tell which space will use it; the engine adapts it.
- The five game-page styles (`classic`, `hero`, `tabs`, `sheet`, `showcase`)
  belong to the games' detail page and the editor locks that row in Watch.
  The film page's arrangements (Stage, Stage Wide, Tabs, Hero and Sheet) are a
  Settings → Watch choice stored in `console-watch.json`; a console theme may
  recommend one with the optional `watchPage` hint (below), but it cannot
  supply a layout. The console theme format has no layout tree, so a new
  film-page arrangement is code, not a theme file.

### A theme can recommend a film-page style

A console theme may carry this optional key in its `console-theme.json`:

```json
{
  "id": "my-theme",
  "name": "My Theme",
  "watchPage": { "style": "hero" }
}
```

It is a **recommendation**, not a layout:

- When the theme is **taken in Watch**, the film page switches to that style
  (one of `stage`, `stage-wide`, `tabs`, `hero`, `sheet`; the old `tabbed`,
  `marquee` and `poster` names still read as their successors).
- The moment the person picks a style in **Settings → Watch → Film page**, that
  choice is pinned: later theme takes never overwrite it.
- **Reset the film page** drops the pinned choice and follows the theme in use
  again, or Stage when it has no recommendation.
- The **Games** space ignores the key; its copy of the theme strips it.
- It is not counted as a theme edit: a stock theme that carries a hint still
  reads as the preset it is based on, and reverting keeps the hint.
- An unknown style is ignored, so a file from a newer build still loads.
- `theme check` does not validate the hint; it is a lenient, fork-owned extra
  key, preserved by the engine without changing upstream's schema.

It only chooses among the arrangements the build already implements. It cannot
add a new one; that is code (one `PageStyle` variant and one arm).

## The Hub in Watch

The dashboard's tiles are the space's (`app/src/fork/watch/hub.rs`). In Watch the
first tile is the home's first row, under that row's name; the other titles come
from the rows after it, each once; the week is the time watched; the pick is from
the watchlist; and the shortcuts are My list and Statistics. Downloads, the
journal, Emulators and Stores are the games' and are neither drawn nor offered in
Customize there.

## Where the code lives

| Path | What it does |
| --- | --- |
| `crates/themes` | manifest, tokens, layout parser and expressions, validation, packages, store, lists, repositories, console packages |
| `app/src/theme` | the tokens the interface reads, the active theme (`pack.rs`), fonts, radii, scheme forcing for previews |
| `app/src/collection/theme_layout.rs` | evaluates, measures and draws the four XML layouts with GPUI |
| `app/src/collection/render_focus.rs` | the game widgets and pictures a theme's Focus/drawer layout arranges |
| `app/src/services/themes.rs` | the theme in use, the dev folder watcher, the crash guard |
| `app/src/dialogs/themes` | the ☰ → Themes dialog: installed, gallery, lists, variants, options |
| `app/src/system/cli.rs` | `theme new` / `theme check` / `theme pack`, `--theme-dev`, `--safe-mode` |
| `app/src/fork/watch/space_theme.rs`, `app/src/console/themes.rs` | console themes per space |
| `crates/themes/tests/fixtures/showcase` | the three desktop showcase themes and their list |

## Integration status and known gaps

- **Desktop themes: complete.** The system merged from upstream v2.0.0
  (commit `3cb01acf`); both contracts are identical to upstream `main`; the
  engine's 69 unit tests and the six showcase tests pass.
- **Console themes: complete, with the fork's per-space layer** described
  above. Upstream's console doc describes the single-theme behaviour; read it
  together with this section.
- **Branding** (F-005): the CLI now prints `hearthdeck-hero` and the in-app
  guide links to this page. The desktop-theme dialog and its four locale
  files still carry upstream's "Heronite" copy, and the official list is
  named "the Heronite list" because it is upstream's list.
- **The official theme list is upstream's.** This fork does not run its own
  list; themes installed from a file, a repository or a list work the same.
- **The Watch desktop detail page is not fully integrated.** A desktop theme
  without layouts is fine (tokens only), but one with `focus.xml`/`drawer.xml`
  draws the games' widgets for a film and omits the fork's stream section.
  The console Watch page is unaffected; its two arrangements (Stage and
  Stage-Wide) are a Settings → Watch choice stored in `console-watch.json`,
  not theme data.
