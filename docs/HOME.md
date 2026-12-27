# Home

The screen console mode starts on: one page over both spaces, for the TV. It is ours
(upstream has a Collection and nothing above it), so it takes no layout and no theme
tab; it wears the Games theme's colours, corners and focus.

## What is on it

A mosaic of 6 by 3 cells with no hole in it (`heronite_home::tiles::plan`):

- **The last thing done**, big: a game, or a film or series whether or not it is over
  ("Last watched"). What is over is here only while nothing was done since.
- **Continue** — beside it, the last games played and what Continue watching lists,
  mixed, the last first. Two games at the most when there is anything else, so that they
  do not fill the page. A card says when a game was played, the episode a series goes on
  with, or what is left of a film.
- **Played this week** and **Watched this week** — the time on each of the last seven
  days and what most of it went to, a tile each: A opens the statistics of the games or
  of what was watched, and B comes back.
- **Weather** — of the city the person names. Nothing is asked, and nothing leaves the
  machine, until there is one.
- **Coming up** — the next episode of each series followed (watched in the last six
  months, not dropped), up to thirty days ahead.
- **New episodes** — of the series being watched, those whose next episode came out in
  the last two weeks and was not started. The title leaves Continue while it is here:
  nothing is on Home twice.
- **YouTube** — the new videos of the last week, one of each channel the account follows
  ([YOUTUBE.md](YOUTUBE.md)); with none, the way into its space. They share the new
  episodes' row. A video left half-way is in Continue.
- **From your watchlist** — one title of it not started, another each day; R3 picks
  another now.
- **Games** and **Watch** — the ways in, always there.

All but the last turn off one by one (Y, or ☰ → Customize while on Home); their cells go
to the tiles beside them, as those of a tile with nothing to say do. "Start on Home" is
there too. The choices are in `home.json`.

## Rules

1. **Local first.** The tiles are read from this machine's files, off the UI's thread,
   and drawn before anything is asked of the network. What an answer changes is drawn
   when it comes.
2. **No second list.** Continue is `heronite_watch::continuing`, the same list Watch
   shows, with `next_up` saying which episode. R3 takes a title off it everywhere.
3. **New episodes need asking.** The details of the series watched in the last six
   months are asked for again once they are old, six at a time, every ten minutes while
   Home is on screen (`next_up::refresh_followed`). The history services are heard from
   on Home as they are in Watch.
4. **B goes back where it came from.** A page opened from Home returns to it. A title
   opens in Watch, so the library changes under it: Home stays on screen until the
   title's page is ready, so no other screen shows between the two.
5. **The weather** is Open-Meteo's (no key, free for non-commercial use, CC BY 4.0,
   credited on the tile). It is given the place to about a kilometre, asked every half
   hour while Home shows, and kept twelve hours for a machine that is offline.

## Where it is

| | |
|---|---|
| `crates/home` | the options, the tile plan, the weather; no GPUI |
| `crates/watch/src/next_up.rs` | the episode each title goes on with, and which are new |
| `app/src/collection/console/home/` | the view, its options, and how it meets the console |

The hooks in upstream's files are register row F-035.
