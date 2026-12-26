# Bootstrapping the TV box

`scripts/bootstrap.sh` turns a fresh Arch-based machine (Arch, CachyOS,
EndeavourOS, Manjaro…) into the console the project is made for: tty1 boots
into `sway` and `hearthdeck-hero --console`, with RetroArch and its cores,
Stremio, mpv (with `yt-dlp`, which plays a YouTube trailer in Watch's Trailer
tab), Dolphin, PCSX2, rclone, luakit and Ludusavi installed and
configured.

It is one self-contained bash file, so it can be pasted as a single command
over SSH:

```bash
curl -fsSL https://raw.githubusercontent.com/viniciuscr/hearthdeck-hero/fork/main/scripts/bootstrap.sh | sudo bash -s --
```

The script is read from the pipe, so every question is asked on `/dev/tty`:
the SSH terminal stays usable while it runs. `sudo` is required; the script
refuses to start otherwise.

## Before the first run

- Arch-based, `x86_64`, with `pacman`, systemd and a network connection.
- A GPU with a Vulkan driver. The script installs the driver package for AMD
  or Intel it finds in `/sys/class/drm`; for NVIDIA it installs the Vulkan
  loader and tells you to add `nvidia`/`nvidia-open` for your kernel first.
- About 5 GB free on `/var` for the packages and the app.
- Another account that can `sudo` if you intend to let the script take the
  console account's admin rights away at the end (see [Lockdown](#lockdown)).

Start with a dry run. It prints the plan and every file it would write, asks
nothing, and changes nothing:

```bash
curl -fsSL https://raw.githubusercontent.com/viniciuscr/hearthdeck-hero/fork/main/scripts/bootstrap.sh | sudo bash -s -- --dry-run
```

Then run it for real, or from a clone: `sudo scripts/bootstrap.sh`.
## What it changes

The run is a sequence of steps, in this order. `--only` and `--skip` take these
names, comma separated (`--only app,retroarch`, `--skip audio,mounts`).

| Step | What it does | Files and units |
|---|---|---|
| `user` | Creates `hearthdeck-hero` (or `--user NAME`) with bash and the `video`, `audio`, `input`, `render` groups; offers to set a login password | `/etc/passwd`, `/etc/group`, `/home/<user>` |
| `packages` | Offers `pacman -Syu`, then installs the session, emulation, media and backup packages, plus `base-devel` and the GPU's Vulkan driver | pacman database |
| `aur` | Installs `stremio-service-bin`, `pcsx2-latest-bin` and `ludusavi` with `shelly`, `paru` or `yay`, falling back to `makepkg` as the console account | AUR builds under `~/.cache/hearthdeck-bootstrap` |
| `ludusavi` | Downloads the per-emulator manifests for the emulators that are installed and adds them, with each emulator's save folder, to Ludusavi's config | `~/.config/ludusavi/config.yaml`, `~/.config/ludusavi/manifests/` |
| `app` | Adds the fork's `[hearthdeck]` repository when it answers, then installs `hearthdeck-hero` — or updates it to the newest version the repository publishes; when the repository does not answer, it checks the release channel and installs a newer release `.pkg.tar.zst` | `/etc/pacman.conf`, `/usr/bin/hearthdeck-hero` |
| `mpv` | Installs the gamepad bindings and player settings the player needs (A/B/X/Y, D-pad, sticks, bumpers, triggers) as a managed block | `~/.config/mpv/input.conf`, `~/.config/mpv/mpv.conf` |
| `retroarch` | Downloads the libretro joypad profiles for Xbox and/or PlayStation pads into the account's config, and sets fullscreen in `retroarch.cfg` | `~/.config/retroarch/autoconfig/udev`, `~/.config/retroarch/retroarch.cfg` |
| `audio` | Adds the account to `audio` and pins a sound card profile (asked once, or `--audio-card`/`--audio-profile`) so it is re-applied at every login | `~/.config/systemd/user/hearthdeck-audio-profile.service` |
| `mounts` | Offers the unmounted filesystems it finds (or takes `--mount UUID=<uuid>=/path`) and adds them to fstab with `nofail` and `x-systemd.automount` | `/etc/fstab`, `/mnt/…` |
| `tmdb` | Asks for this app's TMDB API key (free from themoviedb.org → Settings → API → Developer) and the optional v4 read token, and stores both 0600; each is skipped when its file already has one | `~/.config/hearthdeck/tmdb-api-key`, `~/.config/hearthdeck/tmdb-access-token` |
| `simkl` | Asks for this app's Simkl client id (free from simkl.com → Apps → Developers; an AUTH V2 *TV, devices & command line* app) and stores it 0600; skipped when the file already has one | `~/.config/hearthdeck/simkl-client-id` |
| `anilist` | Asks for this app's AniList client id (free from anilist.co → Settings → Developer; a number) and stores it 0600; skipped when the file already has one | `~/.config/hearthdeck/anilist-client-id` |
| `mal` | Asks for this app's MyAnimeList client id (free from myanimelist.net/apiconfig; App Type *other*) and stores it 0600; skipped when the file already has one | `~/.config/hearthdeck/mal-client-id` |
| `youtube` | Asks for your own Google client (free from console.cloud.google.com; type *TVs and Limited Input devices*), its ID and its secret, and stores both 0600; skipped when the file is there | `~/.config/hearthdeck/google-client.json` |
| `session` | Disables display managers (asks first), turns `seatd` off, writes the sway kiosk session, makes the account's shell bash (the kiosk block is a bash profile), enables tty1 autologin and adds the kiosk block to the account's profile | `/etc/systemd/system/getty@tty1.service.d/autologin.conf`, `~/.config/hearthdeck-session/sway.conf`, `~/.config/hearthdeck-session/console.sh`, `~/.bash_profile`, `~/.hushlogin` |
| `lockdown` | Takes the console account out of `wheel`, but only when another account can still administer the machine | `/etc/group` |

A few deliberate choices:

- **Root installs; the account owns its home.** `sudo` is used to install
  packages and write under `/etc` — everything in the console account's home
  (mpv, RetroArch, Ludusavi, the app's keys, the profile and the units) is
  written **as that account**, and every folder in the path is created for it.
  Nothing under `/home/<user>` is left owned by root, which is what an emulator
  or a program trips on when it needs to create a settings folder there; the
  summary ends by naming anything that is still root's, with the one `chown -R`
  command that fixes it (mounts inside the home are left out).
- **`seatd` is not installed.** `sway` uses `systemd-logind` on these systems;
  an old `seatd` that is enabled is turned off instead.
- **The kiosk session is sway, not cage.** The in-game overlay, its notices and
  the controller notice are Wayland *layer-shell* surfaces; cage does not
  implement that protocol, so the overlay could not open on a cage session
  (Settings → Overlay said the desktop could not draw over games). sway is the
  smallest wlroots compositor that does implement it, and the app already reads
  displays through `wlr-randr`. Its config
  (`~/.config/hearthdeck-session/sway.conf`) opens every toplevel fullscreen
  without a frame and hides the pointer after a second, and
  `console.sh` records the console's exit status and ends sway, so the retry
  below still works.
- **Stremio needs no service of its own.** The app finds and starts the headless
  Stremio runtime when Watch needs it (`crates/watch/src/service.rs`), so the
  package is all the setup it needs.
- **The kiosk block restarts the console at most three times.** After a crash
  the console's own exit status is in
  `~/.local/state/hearthdeck/console.status`; the log is on screen and in
  `~/.local/state/hearthdeck/kiosk.log`; after three failures the login shell
  stays, so the machine is debuggable instead of flickering.
- **The console account's shell is bash.** The `user` step sets it, and
  `--only session` does too: the kiosk block is a bash profile, so an account
  left on fish (or zsh) would never read it, and tty1 would keep booting
  whatever that shell's own profile starts — the old cage block, typically.
- **libretro profiles are matched by device name**, so installing both the Xbox
  and PlayStation families is harmless: a profile for a pad you do not own is
  never used.

## Emulator saves, per game

Ludusavi's own manifest knows PC games; emulator saves are not in it. The
`ludusavi` step adds the per-game manifests from
[sharkusmanch/ludusavi-emulator-manifests](https://github.com/sharkusmanch/ludusavi-emulator-manifests)
for whichever emulators it finds installed, and points Ludusavi at the folder
each one writes its saves to:

| Emulator | Manifest | Root it needs |
|---|---|---|
| RetroArch (every core) | `retroarch.yaml` | `~/.config/retroarch` — the folder holding `saves/` and `states/` |
| Dolphin (GameCube, Wii) | `dolphin.yaml` | `~/.local/share/dolphin-emu` |
| PCSX2 (PS2) | `pcsx2.yaml` | `~/.config/PCSX2/memcards` (folder memory cards) |

The manifests are downloaded to `~/.config/ludusavi/manifests/` and referenced
by path, so backups work offline; a re-run refreshes them. Games appear with a
platform suffix — `Turbo Goose Racer (RetroArch)`, `Robot Gardener 2 (PS2)` —
so they never merge with a PC game of the same name.

The step edits `~/.config/ludusavi/config.yaml` in place: it adds `roots:`
entries of type `other` and `manifest.secondary` paths, and keeps everything
else (backup folder, format, retention). Ludusavi validates the result itself;
if it refuses, the previous file is put back. Ludusavi rewrites its own config
when it loads it, so the file may look reformatted afterwards — the version
from before the step is kept as `config.yaml.bak.<timestamp>`.

Only the emulators this bootstrap installs are detected. For another one (say
DuckStation, at `~/.local/share/duckstation`), add its manifest URL or path to
`manifest.secondary` and its save folder to `roots` — the repository lists the
file and folder for each emulator.

## Safe to run again

Every step reads the state first and changes only what is missing or differs:

- packages are checked with `pacman -Q` and installed with `--needed`;
- the managed blocks in `/etc/fstab`, `~/.bash_profile` and `retroarch.cfg` are
  replaced in place, never duplicated;
- a file is rewritten only when its content would change, and the previous
  copy is kept next to it as `<file>.bak.<YYYYmmdd-HHMMSS>`;
- `autologin.conf` and the audio unit are compared byte for byte;
- the AUR step is skipped when the packages are already installed.

A second run therefore reports "nothing needed changing" and writes nothing.
Run `--dry-run` on a machine you are unsure about: it reports the same "would
write" lines without touching anything.

## On a machine that is already set up

Yes — it is meant to be run on a half-configured box, because every step looks
at the machine first and the rest is a question. Three things are worth knowing:

- **Nothing is reinstalled just because it is missing from the plan.** An
  installed `hearthdeck-hero` is replaced only when the channel has a newer
  version than the one installed, and the step says which (`up to date: …` is
  the usual answer); packages already present are skipped; controller profiles
  already in the account's config are left alone; a mount already in fstab is
  not added twice.
- **A full run also asks to upgrade the system** (`pacman -Syu`) and to disable
  enabled display managers. On a box that is working, answer no to either; the
  rest still runs. `--no-update` skips the upgrade without asking.
- **An older, hand-written kiosk block is left alone.** If a startup file
  (`~/.bash_profile`, `~/.bashrc`, `~/.profile`, or fish's `config.fish`/`conf.d`)
  starts `cage` or `sway` before the managed block, it runs first and `exec`s,
  so the managed block is never reached. The bootstrap does not edit it: remove
  those lines by hand and re-run `--only session`.
- **A TV box that still boots cage.** `cage` has no layer-shell, so the overlay
  cannot open there. Re-run `sudo scripts/bootstrap.sh --only packages,session`:
  the `packages` step installs `sway`, and the `session` step replaces the
  managed kiosk block, writes `~/.config/hearthdeck-session/` and sets the
  account's shell back to bash; the display-manager and autologin settings are
  left as they are. (Run `packages,session`, not a single `session`: `sway`
  must be installed first.) A hand-written block above the managed one is yours
  to remove (the bullet above).

If the app was installed by hand (a binary in `~/.local/bin` rather than a
package), a run that includes the `app` step installs the system package into
`/usr/bin` — the path the console session starts. `--skip app` leaves the
existing install alone. A package installed by hand from a `.pkg.tar.zst` also
gets no repository: the first `--only app` run that reaches the fork's
repository adds `[hearthdeck]` to `pacman.conf`, and from then on updates come
with `sudo pacman -Syu`.

The smallest useful run on a partially configured machine is the missing piece,
by name:

```bash
sudo bash bootstrap.sh --dry-run                       # what would change
sudo bash bootstrap.sh --only mpv                      # just the mpv config
sudo bash bootstrap.sh --only mpv --user some-account  # if the console account differs
```

## Questions

Anything risky is a question, with the safe answer as the default:

- update the system before installing (`pacman -Syu`);
- set a password for the console account;
- disable the display managers;
- change the sound card profile;
- mount an external disk;
- remove the console account from `wheel`.

With no terminal, the script cannot ask and will **not** guess: it skips the
question and carries on. For an unattended run, pass `-y`, which accepts the
defaults (the lockdown step still needs `--lockdown`).

## Options

```
-y, --yes                 answer yes to every question (except lockdown)
    --dry-run             print the plan and each change; change nothing
    --user NAME           console account (default hearthdeck-hero)
    --controller SET      xbox, playstation or both (default both)
    --refresh-autoconfig  re-download RetroArch controller profiles
    --audio-card NAME     sound card for the console (with --audio-profile)
    --audio-profile NAME  card profile to apply at every login
    --mount UUID=<uuid>=/path   mount a filesystem (repeatable)    --no-mount            do not look for external disks
    --app-package FILE    install this .pkg.tar.zst instead of the repo
    --repo URL            package repository (default: the fork's)
    --lockdown            remove the console account from wheel at the end
    --no-update           leave pacman -Syu for later
    --skip STEP           skip a step (repeatable, comma separated)
    --only STEP           run only these steps (repeatable, comma separated)
    --log FILE            transcript (default /var/log/hearthdeck-bootstrap.log)
-h, --help                usage
-V, --version             bootstrap version
```

Examples:

```bash
# the dry run, on a machine you do not own yet
sudo bash bootstrap.sh --dry-run

# a PlayStation pad and one external SSD
sudo bash bootstrap.sh --controller playstation --mount UUID=86B6-D516=/mnt/external01

# unattended, and no admin rights for the console account at the end
sudo bash bootstrap.sh -y --lockdown
```

## Lockdown

The console account never needs permanent `sudo`: the AUR step borrows it
through `/etc/sudoers.d/99-hearthdeck-bootstrap`, which is removed as soon as the
AUR builds end — and on failure, Ctrl+C, or a dropped SSH session. If a run is
killed outright and leaves the file behind, the next run removes it before its
first step and says so, whichever steps it runs. A file there that this script did
not write stops the run instead.

`--lockdown` removes the account from `wheel` at the end, so the TV user can
run the console and nothing else. Without the flag the script asks; with `-y`
it never takes the rights away on its own.

It refuses, and keeps the rights, unless another account is in `wheel`,
can log in (a password that is set, a real shell, not expired; an SSH key alone
does not count, because `sudo` asks for the password) **and**
`%wheel` can actually `sudo` in `/etc/sudoers` or `/etc/sudoers.d`. Create that
account first:

```bash
sudo useradd -m -G wheel operator && sudo passwd operator
sudo bash bootstrap.sh --lockdown
```

After lockdown, **updates need that administrator**: `sudo pacman -Syu` over
SSH, or from the other account. The app's own updater uses `pkexec` to install
a downloaded package, which also asks for an administrator — that is the price
of the console account not being one.

## What is still manual

The bootstrap installs and configures; it cannot log in for you.

- **Stores:** Epic Games, GOG and Amazon Games are signed in from Settings →
  Stores (the Epic window is a separate binary, already installed).
- **Emulators:** add your ROM folders in Settings → Emulators, then scan; the
  cores and RetroArch are already there.
- **rclone:** `rclone config` (or `rclone config --auth-no-open-browser` over
  SSH, and `BROWSER=luakit rclone config` on the TV) sets up the cloud the
  Sync page uses.
- **Ludusavi:** point it at a backup folder in Settings → Saves once you have
  saves to back up. Emulator saves are already per game thanks to the manifests
  above; a PC game and an emulated game of the same name stay separate.
- **Controller:** RetroArch autodetects it from the profiles, and the gamepad
  bindings for Watch playback are installed for you (the blocks under
  `~/.config/mpv`). Check both once on the TV.

## Undo

Each part is independent; remove only what you want to undo.

| Change | Undo |
|---|---|
| Display managers disabled | `sudo systemctl enable --now sddm` (or `gdm`, `lightdm`, `cosmic-greeter`…) |
| tty1 autologin | `sudo rm /etc/systemd/system/getty@tty1.service.d/autologin.conf && sudo systemctl daemon-reload` |
| Kiosk block | Delete the `# >>> hearthdeck-hero kiosk >>>` … `# <<< hearthdeck-hero kiosk <<<` block from `~/.bash_profile` |
| Kiosk session files | `rm -r ~/.config/hearthdeck-session` (the sway config and the console launcher) |
| Sound card profile | `rm ~/.config/systemd/user/hearthdeck-audio-profile.service ~/.config/systemd/user/default.target.wants/hearthdeck-audio-profile.service` |
| External mount | Remove the `UUID=… /mnt/…` line and its `# Hearthdeck Hero:` comment from `/etc/fstab`, then `sudo systemctl daemon-reload` |
| Ludusavi emulator manifests | Remove the `secondary` entries and the emulator roots from `~/.config/ludusavi/config.yaml` (or restore its `.bak` file); `~/.config/ludusavi/manifests/` can be deleted |
| Fork repository | Delete the `[hearthdeck]` block and its comment from `/etc/pacman.conf` |
| RetroArch settings | `~/.config/retroarch/retroarch.cfg.bak.<timestamp>` holds the previous file; the controller profiles are in `~/.config/retroarch/autoconfig/udev` |
| mpv gamepad bindings | Delete the `# >>> hearthdeck-hero gamepad >>>` … `# <<< hearthdeck-hero gamepad <<<` block from `~/.config/mpv/input.conf` and `~/.config/mpv/mpv.conf` |
| Packages | `sudo pacman -Rns hearthdeck-hero retroarch …` (the AUR ones too) |
| Admin rights back | `sudo usermod -aG wheel hearthdeck-hero` from an administrator |

Every file the script edited has a `.bak.<timestamp>` copy next to it; the
whole transcript is in `/var/log/hearthdeck-bootstrap.log`.

## Troubleshooting

**The console does not start.** On a keyboard, `Ctrl+Alt+F2` gives a second
terminal (autologin is only on tty1) and `Ctrl+Alt+F1` goes back. The app's own
output is in `~/.local/state/hearthdeck/kiosk.log`; the console's exit status is
in `console.status` beside it; the session units are in
`journalctl -b -u getty@tty1`. The usual causes are a missing Vulkan driver, a
display manager that is still enabled, or `sway` failing on a machine without a
usable DRM node (`/dev/dri`).

**The overlay says the desktop cannot draw over games.** That message means the
compositor has no layer-shell. On the TV the session must be the sway one from
`~/.config/hearthdeck-session/sway.conf` (a box that still starts `cage` — the
old session — needs `sudo scripts/bootstrap.sh --only packages,session`). The
`Session:` line of the app's log names the compositor it is running on.

**It still boots cage.** Two causes: a hand-written block above the managed one
(remove those lines by hand — `~/.bash_profile`, or fish's `config.fish` if the
account's shell is fish), or the account's login shell not being bash —
`getent passwd <user> | cut -d: -f7`; the `session` step sets it to `/bin/bash`
(`--only packages,session` is enough). Then reboot: `pgrep -a sway` should show
the compositor and `pgrep cage` nothing.

**RetroArch is windowed or the picture is wrong.** The bootstrap sets
`video_fullscreen = "true"` and `video_windowed_fullscreen = "false"`. If the
screen still misbehaves, change the video driver inside RetroArch
(Settings → Driver), or edit `~/.config/retroarch/retroarch.cfg`; re-running the
bootstrap with `--only retroarch` only touches those two keys.

**The controller works in the console but not while watching.** Watch playback
belongs to mpv, which needs `input-gamepad=yes` and the `GAMEPAD_*` key names;
both live in the `~/.config/mpv` block (`--only mpv` restores it). If the app's
settings say the controller is unsupported, that mpv build has no SDL gamepad
support (`mpv --input-gamepad=yes --version` fails): the config cannot add it.

**A program cannot create a folder under the console account's `~/.config`.**
An older bootstrap wrote into that home as root, and `install -d` creates a
missing parent — `~/.config` itself — owned by root: what is already there keeps
working, but the account can no longer create a *new* folder beside it, so the
first emulator whose settings folder is missing fails while everything else
looks fine (PCSX2's folder was the one that showed it). Today's script writes
the home as the account and repairs this on every run; the summary names
whatever root still owns there. Do the same by hand with:

```
sudo bash bootstrap.sh --only user
sudo stat -c '%U:%G %a %n' /home/hearthdeck-hero/.config   # hearthdeck-hero:hearthdeck-hero
```

A folder outside `~/.config` that still belongs to root is listed too;
`sudo chown -R hearthdeck-hero:hearthdeck-hero <path>` if a program complains
about one of those. Restart the console afterwards.

**An emulated game's saves do not show up.** The root must be the folder the
manifest expects: RetroArch's config folder (the one with `saves/` and
`states/`), PCSX2's `memcards`, Dolphin's user folder. If the emulator was
pointed somewhere else, change that root in `~/.config/ludusavi/config.yaml`.
`ludusavi backup --preview --api </dev/null` lists what it would back up.

**There is no sound.** Check `wpctl status` as the console account. The pinned
profile is re-applied by a user unit at every login, so a change made by hand
may be overwritten. To pick another one, name it and re-run the step:
`sudo bash bootstrap.sh --only audio --audio-card <card> --audio-profile <profile>`
(the step reuses an existing choice instead of asking again; delete
`~/.config/systemd/user/hearthdeck-audio-profile.service` to be asked again).

**An AUR package failed to build.** The output is kept under
`~/.cache/hearthdeck-bootstrap` until the script finishes (then the folder is
removed; the details are in the log). Install it by hand, then re-run with
`--only aur`.

**The external disk is not mounted.** Buttons: `findmnt /mnt/external01`,
`systemctl status mnt-external01.automount`, `journalctl -b | grep -i mount`.
Because the entry has `nofail` and `x-systemd.automount`, an unplugged disk
never blocks the boot; it mounts when it appears and the path is touched.

**The fork repository is unreachable.** The bootstrap then checks the release
channel and installs a newer release package when there is one, and it still
does *not* add `[hearthdeck]` to `pacman.conf` (a dead server would make every
`pacman -Syu` noisy). A 404 at
<https://viniciuscr.github.io/hearthdeck-hero/arch/x86_64/hearthdeck.db>
usually means GitHub Pages was never enabled — the `gh-pages` branch exists,
but nothing serves it. Enable it once (Settings → Pages → **Deploy from a
branch**, `gh-pages` / **/ (root)**, see [docs/RELEASING.md](RELEASING.md)),
then run `--only app`: that run adds the repository, so from then on updates
come with `sudo pacman -Syu`.

**pacman says "failed to prepare transaction (could not satisfy
dependencies)".** The package database is newer than the installed system (the
usual result of `--no-update`, or of a machine that has not been upgraded in a
while). Run `sudo pacman -Syu`, then re-run the bootstrap.

## Security notes

- The fork's Arch repository is unsigned (`repo-add` without `--sign`), so the
  `pacman.conf` block uses `SigLevel = Optional TrustAll`. That is the existing
  channel described in [docs/RELEASING.md](RELEASING.md); the project should
  sign the repository before it is used outside a private TV machine.
- The AUR step creates `/etc/sudoers.d/99-hearthdeck-bootstrap` for the console
  account, validated with `visudo -cf`, and removes it when the AUR builds end,
  on failure, and on `INT`/`TERM`/`HUP` (`trap`). It is only created when an AUR
  package is missing, and the next run removes one a killed run left behind
  (`scripts/fork/test-bootstrap.sh` checks this).
- The script downloads three things: the fork's package (or its repository
  database), the libretro joypad profiles, and AUR sources through your helper.
  Everything else comes from `pacman`.
- Nothing in the script is compiled or hidden: it is plain bash, readable end to
  end before you pipe it into `sudo`.

## Changing the script

It lives at `scripts/bootstrap.sh` on `fork/main`; the URL in this document
points there, so publishing is a merge to `fork/main` (see
[docs/FORK.md](FORK.md)). Keep the helpers (`write_if_changed`, `ensure_block`,
`set_kv`, `commit_file`) as the only way to touch a file: they are what makes a
re-run harmless, and `HD_BOOTSTRAP_LIB=1 source scripts/bootstrap.sh` exposes
them to a test harness.

## TMDB key

TMDB authenticates every call with an *application* key: the app carries one, and
a person using it only ever approves a session (by scanning a QR code from
Settings → Watch → Accounts). The key therefore belongs to the machine, and this
step is where it is asked for:

- **Where to get it**: log in to themoviedb.org → your account → **Settings →
  API** → *Request an API key* → **Developer**. It is approved immediately and is
  32 characters.
- **Where it goes**: `~/.config/hearthdeck/tmdb-api-key`, mode 0600, owned by the
  console account. Nothing else is touched, and the key is never logged.
- **Setting it later**: `scripts/bootstrap.sh --only tmdb`. The app adopts the file
  into its credential store the first time Settings opens, so no rebuild is
  needed; without it, Settings → Watch → Accounts says the key is missing and
  refuses to pretend a Connect would work.
- **The v4 read token is a second file**, `~/.config/hearthdeck/tmdb-access-token`
  (the long value on the same TMDB page). It is optional and only powers the
  account's "recommended for you" rails, so an empty answer skips it. The key and
  the token are asked for independently: a re-run that finds the key already
  there still asks for a missing token, and `--dry-run` reports both without
  writing either.
- **Skipping it**: answer empty. TMDB stays off; everything else works.

## Simkl client id

Simkl is a tracker: it keeps what you watch in step across devices. Like TMDB it
authenticates every call with an *application* credential — a **client id** —
and the person's part is a code approved from the TV:

- **Where to get it**: log in to simkl.com → your account → **Apps →
  Developers** and create an app of type **TV, devices & command line** (the
  device/PIN flow needs an AUTH V2 app; see <https://api.simkl.org>). The
  `client_id` it shows is public and safe to keep on the machine; create it once
  per installation (or once for the fork, if the release carries it).
- **Where it goes**: `~/.config/hearthdeck/simkl-client-id`, mode 0600, owned by
  the console account. Nothing else is touched, and the id is never logged.
- **Setting it later**: `scripts/bootstrap.sh --only simkl`. The app adopts the
  file into its credential store the first time Settings opens; without it,
  Settings → Watch → Accounts says the client id is missing and refuses to
  pretend a Connect would work.
- **How the person signs in**: Settings → Watch → Accounts → **Connect Simkl**
  is the only button, and it opens a pairing panel: the eight-character code at
  the top, `https://simkl.com/pin?user_code=…` as a QR under it, and the wait
  under that. The phone approves it and the panel closes on its own — the app
  polls every interval Simkl returns (five seconds), slows down when asked to,
  rides out a network fault, and gives up when the code's fifteen minutes are
  gone. The tokens are kept in `~/.config/hearthdeck/simkl-auth.json` (0600).
- **Skipping it**: answer empty. Simkl stays off; everything else works.

## AniList and MyAnimeList client ids

The two anime sources, one step each. Both identify the *application* with a
**client id**, which is not a secret; the person signs in afterwards from
Settings → Watch → Accounts.

| | AniList (`--only anilist`) | MyAnimeList (`--only mal`) |
|---|---|---|
| Where to get it | anilist.co → Settings → Developer → **Create New Client** | myanimelist.net/apiconfig → **Create ID**, App Type **other** |
| Redirect URL, exactly | `http://localhost:47615/anilist` | `http://localhost:47615/mal` |
| What to give | the **ID**, a number (anything else is refused: the app would ignore it) | the **Client ID**, 32 characters |
| Where it goes (0600) | `~/.config/hearthdeck/anilist-client-id` | `~/.config/hearthdeck/mal-client-id` |

The redirect address is the app's own listener, open only while someone signs
in. Answer empty to skip either; everything else works.

## Google client, for YouTube

The new videos of the channels an account follows. Google ties the access to a
client registered by a person, with a daily limit of its own, so **everyone makes
their own** and no release carries one:

1. <https://console.cloud.google.com>: create a project, any name.
2. **APIs & Services → Library**: enable **YouTube Data API v3**.
3. **Google Auth Platform**: a name, your email, audience **External**.
4. **Audience**: add your own Google account under **Test users**. In *Testing*,
   Google ends the sign-in every seven days: the channels already known still bring
   their new videos, and signing in again brings the newly followed ones. **Publish
   app** ends that, where Google lets you without more branding than you have.
5. **Clients → Create client**, type **TVs and Limited Input devices**.

- **Where it goes**: `~/.config/hearthdeck/google-client.json`, mode 0600. The step
  asks for the client ID and the client secret; the JSON file Google's console
  downloads can be put there instead, as it is.
- **Setting it later**: `scripts/bootstrap.sh --only youtube`. It is written for the
  app's account (`hearthdeck-hero`), or the one `--user` names: the app finds it only
  when it runs as that account. Settings → Watch → Accounts says where it looked.
- **"No requests left today" on the first day**: open the YouTube Data API's **Quotas**
  in Google's console. **Queries per day** should be 10,000; Google gives some new
  projects 0, and then every request is refused. **Edit quota** there, or its audit
  form, asks for it. The app can do nothing about it.
- **How the person signs in**: with a code approved on a phone, as for Simkl. Google
  warns that the app is not verified: it is your own. It is allowed to read the
  account's lists and to change nothing, and the player never gets the sign-in.
- **Skipping it**: answer empty. YouTube stays off; everything else works.
