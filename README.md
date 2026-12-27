<h1 align="center"><img src="assets/icon.svg" alt="" width="44" height="51" align="absmiddle" /> Hearthdeck Hero</h1>

<p align="center">
  <b>Everything your TV needs, in one place.</b><br />
  A full entertainment system for a Linux PC: games, emulators, films, series and anime, all from one controller.
</p>

<p align="center">
  <a href="https://github.com/viniciuscr/hearthdeck-hero/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/viniciuscr/hearthdeck-hero?color=2B8CA8&label=release" /></a>
  <a href="https://github.com/viniciuscr/hearthdeck-hero/actions/workflows/fork-ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/viniciuscr/hearthdeck-hero/fork-ci.yml?branch=fork%2Fmain&label=CI&logo=githubactions&logoColor=white" /></a>
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-2B8CA8.svg?logo=rust&logoColor=white" />
  <a href="LICENSE"><img alt="License: GPL v3" src="https://img.shields.io/badge/License-GPL_v3-2B8CA8.svg" /></a>
</p>

<p align="center">
  <a href="#set-up-the-machine"><b>Set it up</b></a> ·
  <a href="#hearthdeck-hero-or-heronite"><b>How it differs from Heronite</b></a> ·
  <a href="docs/BOOTSTRAP.md"><b>Setup guide</b></a> ·
  <a href="https://github.com/viniciuscr/hearthdeck-hero/releases"><b>Releases</b></a> ·
  <a href="https://github.com/viniciuscr/hearthdeck-hero/issues"><b>Issues</b></a>
</p>

<p align="center">
  <img alt="Hearthdeck Hero with a controller: Home, the games, the films and series in Watch, the watchlist, and the YouTube channels" src="assets/screenshots/hearthdeck/demo.webp" width="100%" />
</p>

A TV usually needs a box for games, another for streaming, and a remote for each. Hearthdeck Hero puts all of it in one system: your PC games, the classics you emulate, your films, your series and your anime, side by side and always at hand.

Connect a PC to the TV, run one script on a fresh Arch-based Linux, and the whole machine becomes your entertainment system. It turns on straight into Hearthdeck Hero, with no desktop and no login screen in the way, and the keyboard can stay in a drawer.

Play a game after dinner, then put on a series: it goes on from the episode you stopped in. Same screen, same controller.

## Hearthdeck Hero or Heronite?

Hearthdeck Hero is a fork of [Heronite](https://github.com/RafaelGoulartB/Heronite), a fast native game launcher by Rafael Goulart. The game library, the stores, Wine and Proton, the emulators and console mode itself are Heronite's work, and we merge its updates regularly.

The two projects want different things:

| | Heronite | Hearthdeck Hero |
|:---|:---|:---|
| **What it is** | A game launcher for your computer | A full entertainment system for your TV |
| **Where it runs** | Your desktop, on Linux or Windows | A dedicated Linux PC, connected to a TV |
| **Main interface** | A desktop window, with a console mode for the couch | The full-screen TV interface, from the moment it turns on |
| **What it plays** | Games | Games, films, series and anime |
| **What it installs** | The app | The app, the session, the emulators, the video player and the controller profiles |

**Want a launcher for the PC you work on? Use [Heronite](https://github.com/RafaelGoulartB/Heronite).** It is made for that. The desktop view is still in here, but it is not what we design for or test first, and we do not publish a Windows version.

## What you get

### 🏠 Home

The TV turns on to one screen with everything on it: the games and episodes to go on with, new episodes of the series you follow, new videos from your YouTube channels, the weather, and the time you played and watched this week. Each part can be turned off.

<p align="center">
  <a href="assets/screenshots/hearthdeck/home.webp"><img src="assets/screenshots/hearthdeck/home.webp" width="100%" alt="Home: a film to go on with, the last games, a new episode, new videos, the week in games and in films, the weather and what comes out next" /></a>
</p>

### 🎮 Games

Your library from Steam, Epic Games, GOG, Amazon Games and itch.io, with Windows games through Wine and Proton. The setup also installs RetroArch with cores for the classic systems, Dolphin for GameCube and Wii, and PCSX2 for PlayStation 2.

<p align="center">
  <a href="assets/screenshots/hearthdeck/games.webp"><img src="assets/screenshots/hearthdeck/games.webp" width="100%" alt="The games as large covers, with Veloren picked, its play time and when it was last played" /></a>
</p>

### 🎬 Watch

Films, series and anime have their own space beside the games, with the same covers, the same controls and the same feel.

- **Play goes on with the series.** It knows the episode you stopped in and the one that comes next.
- **One episode after another.** The next one counts down by itself. Press A to skip the wait, or B to stop.
- **See how far you are.** Between episodes: how long you have watched, and how much of the series is left. Come back after some days, and it reminds you where you were.
- **Your lists in one place.** Simkl, AniList and MyAnimeList are merged into one library on your machine.
- **Your own statistics** for what you watch, as for what you play.

<table>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/watch.webp"><img src="assets/screenshots/hearthdeck/watch.webp" width="100%" alt="Watch's Home, with the films and series to go on with and the person's list under them" /></a><br /><sub><b>Go on where you stopped</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/movies.webp"><img src="assets/screenshots/hearthdeck/movies.webp" width="100%" alt="The Movies page, a grid of posters where the ones watched have a mark" /></a><br /><sub><b>Find something, and see what you have seen</b></sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/series.webp"><img src="assets/screenshots/hearthdeck/series.webp" width="100%" alt="The page of a series, on the sixth episode, with the ones watched marked" /></a><br /><sub><b>Every episode, in its place</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/my-list.webp"><img src="assets/screenshots/hearthdeck/my-list.webp" width="100%" alt="The watchlist as large covers over the art of the film picked" /></a><br /><sub><b>Your watchlist</b></sub></td>
  </tr>
  <tr>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/statistics.webp"><img src="assets/screenshots/hearthdeck/statistics.webp" width="100%" alt="The hours watched in each month of the year, and the titles they went to" /></a><br /><sub><b>Your year</b></sub></td>
    <td width="50%" align="center"><a href="assets/screenshots/hearthdeck/youtube.webp"><img src="assets/screenshots/hearthdeck/youtube.webp" width="100%" alt="YouTube, with a row of videos for each channel" /></a><br /><sub><b>YouTube, a row for each channel</b></sub></td>
  </tr>
</table>

YouTube has a space of its own too: the videos of the channels your account follows, in a row for each channel or a grid to filter, and a search over all of YouTube. It needs [a free Google client of your own](docs/BOOTSTRAP.md#google-client-for-youtube).

Watch plays through Stremio's service and [mpv](https://mpv.io). It comes with no films and no stream sources: what you can play is what your own account and add-ons give you.

### 📺 Made for the couch

- **A controller for everything,** in the menus, over a game and during a film.
- **Themes and layouts** for the TV interface, with separate ones for games and for Watch.
- **An overlay over the game** for volume, screenshots and notes.
- **Save backups** with Ludusavi, emulator saves included.

<sub>The pictures show a demo library, with public domain films and free games. <a href="assets/screenshots/hearthdeck/CREDITS.md">Artwork credits</a></sub>

### ⚡ Local first

What you play and watch is saved on your machine first and shown at once. Online accounts are updated afterwards, in the background, so the screen does not wait for them.

## Set up the machine

You need an `x86_64` PC with a fresh Arch-based Linux (Arch, CachyOS, EndeavourOS...), a GPU with a Vulkan driver, and a network connection.

> [!IMPORTANT]
> The script is for a **dedicated machine**. It turns off the login screen and makes the PC start in Hearthdeck Hero. Do not run it on the computer you work on.

**1. See what it would do.** This changes nothing:

```bash
curl -fsSL https://raw.githubusercontent.com/viniciuscr/hearthdeck-hero/fork/main/scripts/bootstrap.sh | sudo bash -s -- --dry-run
```

**2. Run it:**

```bash
curl -fsSL https://raw.githubusercontent.com/viniciuscr/hearthdeck-hero/fork/main/scripts/bootstrap.sh | sudo bash -s --
```

**3. Restart, and pick up the controller.**

The script:

- creates an account for the TV, and starts it by itself when the PC turns on;
- installs the app, the emulators, the video player and the graphics driver (on NVIDIA you install the driver first);
- sets up Xbox and PlayStation controllers for RetroArch and for the video player;
- picks the sound output, and mounts your other disks;
- asks for the keys of the film and anime services you want to use.

It asks before the risky steps, keeps a copy of each file it edits, and is safe to run again. The [setup guide](docs/BOOTSTRAP.md) lists every change and how to undo it.

### Updates

The script adds our package repository, so the app updates with the system:

```bash
sudo pacman -Syu
```

The packages in that repository are not signed yet.

### Only the app

Each [release](https://github.com/viniciuscr/hearthdeck-hero/releases/latest) also has an Arch package, a `.deb` and an `.rpm`. They install the app alone, without the TV session. Start it full screen with `hearthdeck-hero --console`.

## Under the hood

- One native Rust app, drawn on the GPU with GPUI. No browser engine draws the interface.
- The TV session is [sway](https://swaywm.org) running a single full-screen app.
- Watch lives in its own crates, apart from Heronite's code, so upstream updates keep merging.

| Read | For |
|:---|:---|
| [Setup guide](docs/BOOTSTRAP.md) | Every step, option and undo of the script |
| [Themes](docs/THEMES.md) | Changing how it looks, or making your own theme |
| [Watch](docs/WATCH.md) | How films, series and anime work inside |
| [Fork maintenance](docs/FORK.md) | Every place where we differ from Heronite, and why |
| [Architecture](docs/ARCHITECTURE.md) | How the code is organized |

<details>
<summary><b>Build from source</b></summary>

<br>

You need stable Rust, `clang`, `lld`, a Vulkan driver and GTK/WebKitGTK.

```bash
cargo build --profile quick -p heronite-epic-login -p heronite-ext-host
cargo run --profile quick -p heronite -- --console
```

</details>

## Credits

Hearthdeck Hero exists because [Heronite](https://github.com/RafaelGoulartB/Heronite) does. Thank you to [Rafael Goulart](https://github.com/RafaelGoulartB) and to [everyone who contributes to it](https://github.com/RafaelGoulartB/Heronite/graphs/contributors). If you like the games side of this project, give Heronite a star.

This is an independent fork, so please report its problems [here](https://github.com/viniciuscr/hearthdeck-hero/issues), not to Heronite.

## License

[GNU General Public License v3.0](LICENSE), as Heronite. Heronite is copyright (C) 2026 Rafael Goulart. Third-party components keep their own licenses: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
