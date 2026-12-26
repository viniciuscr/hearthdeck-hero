#!/usr/bin/env bash
# Checks the bootstrap's root-only decisions without root and without touching the
# machine: the script is sourced as a library, with the rule in a scratch folder.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
export HD_BOOTSTRAP_LIB=1 HD_SUDO_DROPIN="$scratch/rule"
fail() { echo "FAILED: $*" >&2; exit 1; }

bash -n "$root/scripts/bootstrap.sh"

# Each case in a shell of its own: the script sets traps and may exit.
run() {
  bash -c '
    source "$1/scripts/bootstrap.sh"
    visudo() { :; }
    DRY_RUN=${DRY:-0}
    eval "$2"
  ' _ "$root" "$1"
}
ours='# Created by the Hearthdeck Hero bootstrap; removed when it finishes.'

run 'install_bootstrap_sudo tv; [[ -e $HD_SUDO_DROPIN ]] || exit 9; remove_bootstrap_sudo' >/dev/null
[[ ! -e $HD_SUDO_DROPIN ]] || fail "the rule outlives the AUR step"

printf '%s\n' "$ours" >"$HD_SUDO_DROPIN"
DRY=1 run clear_leftover_sudo >/dev/null 2>&1
[[ -e $HD_SUDO_DROPIN ]] || fail "a dry run removed the leftover rule"
run clear_leftover_sudo >/dev/null 2>&1
[[ ! -e $HD_SUDO_DROPIN ]] || fail "a leftover rule survives the next run"

echo 'someone else wrote this' >"$HD_SUDO_DROPIN"
if run clear_leftover_sudo >/dev/null 2>&1; then fail "a file that is not ours was accepted"; fi
[[ -e $HD_SUDO_DROPIN ]] || fail "a file that is not ours was removed"
rm -f -- "$HD_SUDO_DROPIN"

# The whole AUR step, with the package manager stubbed: the rule must be gone when
# the step returns, not when the script ends.
run '
  pacman() { [[ $1 == -Qg ]] || [[ -e $HD_SUDO_DROPIN.installed ]]; }
  pacman_install() { :; }
  aur_helper() { return 1; }
  build_with_makepkg() { [[ -e $HD_SUDO_DROPIN ]] || exit 9; : >"$HD_SUDO_DROPIN.installed"; }
  step_aur
  [[ ! -e $HD_SUDO_DROPIN ]] || exit 8
' >/dev/null || fail "step_aur (status $?)"

# Folders below a link the account made: root neither takes nor gives anything
# there. `stat` says root for everything, so any hand-over would show.
home="$scratch/home"
mkdir -p "$home/.config" "$scratch/system/share"
ln -s "$scratch/system" "$home/.local"
export TEST_HOME="$home"
stubs='
  me=$(id -un)
  home_or_default() { printf "%s\n" "$TEST_HOME"; }
  stat() { echo root; }
  chown() { printf "%s\n" "${@: -1}" >>"$TEST_HOME.chowned"; }
'
run "$stubs"'ensure_user_dir "$me" "$TEST_HOME/.local/share/app"; ensure_user_dir "$me" "$TEST_HOME/.config"' >/dev/null 2>&1 ||
  fail "a linked folder stopped the run"
[[ $(cat "$home.chowned") == "$home/.config" ]] || fail "ownership changed through a link: $(cat "$home.chowned")"
[[ -d $scratch/system/share/app ]] || fail "a dotfiles link no longer gets its folders"

# A place the account cannot write: root does not write there for it.
run "$stubs"'
  run_as() { return 1; }
  WORK_DIR=$TEST_HOME; echo x >"$TEST_HOME/new"
  commit_file "$TEST_HOME/.local/share/app/file" "$TEST_HOME/new" "$me:$me"
' >/dev/null 2>&1 || fail "an unwritable link stopped the run"
[[ ! -e $scratch/system/share/app/file ]] || fail "root wrote through the link"

# The anime client ids land where the app reads them, 0600, and are asked once.
ask="$stubs"'
  run_as() { shift; "$@"; }
  prompt() { : >"$TEST_HOME.asked"; REPLY=$ANSWER; }
  HD_APP_USER=$me; "step_$STEP"
'
ids="$home/.config/hearthdeck"
STEP=anilist ANSWER=secretText run "$ask" >/dev/null 2>&1 || fail "step_anilist (status $?)"
[[ ! -e $ids/anilist-client-id ]] || fail "an AniList id the app would ignore was saved"
for pair in "anilist: 12345 :12345" "mal:0123456789abcdef0123456789abcdef:0123456789abcdef0123456789abcdef"; do
  IFS=: read -r step answer want <<<"$pair"
  STEP=$step ANSWER=$answer run "$ask" >/dev/null 2>&1 || fail "step_$step (status $?)"
  [[ $(cat "$ids/$step-client-id") == "$want" ]] || fail "$step: the client id was not kept"
  [[ $(stat -c %a "$ids/$step-client-id") == 600 ]] || fail "$step: others can read the client id"
  rm -f -- "$home.asked"
  STEP=$step ANSWER=9 run "$ask" >/dev/null 2>&1 || fail "step_$step again (status $?)"
  [[ ! -e $home.asked ]] || fail "$step: asked again with the id already set"
done

# The Google client: two answers in one file the app can parse, or nothing.
google="$stubs"'
  run_as() { shift; "$@"; }
  prompt() { case $1 in *ID*) REPLY=$ID ;; *) REPLY=$KEY ;; esac; }
  HD_APP_USER=$me; step_youtube
'
file="$ids/google-client.json"
good=1-abc.apps.googleusercontent.com
while read -r id key; do
  ID=$id KEY=$key run "$google" >/dev/null 2>&1 || fail "step_youtube (status $?)"
  [[ ! -e $file ]] || fail "a Google client that cannot work was saved: $id $key"
done <<<"not-an-id GOCSPX-abc
$good
$good a\"b"
ID=" $good " KEY=GOCSPX-a_b run "$google" >/dev/null 2>&1 || fail "step_youtube (status $?)"
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d=={"client_id":sys.argv[2],"client_secret":"GOCSPX-a_b"}, d' "$file" "$good" ||
  fail "the Google client was not kept"
[[ $(stat -c %a "$file") == 600 ]] || fail "others can read the Google client"

# One given for the administrator's account is offered to the app's.
mkdir -p "$home.admin/.config/hearthdeck"
mv -- "$file" "$home.admin/.config/hearthdeck/google-client.json"
SUDO_USER=operator run "$stubs"'
  run_as() { shift; "$@"; }
  home_or_default() { if [[ $1 == operator ]]; then echo "$TEST_HOME.admin"; else echo "$TEST_HOME"; fi; }
  confirm() { return 0; }
  prompt() { : >"$TEST_HOME.prompted"; REPLY=""; }
  HD_APP_USER=$me; step_youtube
' >/dev/null 2>&1 || fail "step_youtube for another account (status $?)"
[[ ! -e $home.prompted ]] || fail "asked for a Google client the administrator already gave"
cmp -s "$file" "$home.admin/.config/hearthdeck/google-client.json" || fail "the administrator's Google client was not taken"
[[ $(stat -c %a "$file") == 600 ]] || fail "others can read the taken Google client"

# Lockdown counts only administrators who can log in.
lockdown='
  user_in_group() { return 0; }
  wheel_can_sudo() { return 0; }
  other_wheel_members() { echo operator; }
  gpasswd() { : >"$TEST_HOME.locked"; }
  passwd() { echo "operator $STATE 2026-01-01 0 99999 7 -1"; }
  getent() { [[ $1 == shadow ]] && echo "operator:x:1:0:99999:7::$EXPIRES:" || echo "operator:x:1001:1001::/home/operator:$LOGIN"; }
  LOCKDOWN=1; HD_APP_USER=tv; step_lockdown
'
lock() {
  rm -f -- "$home.locked"
  STATE=$1 LOGIN=$2 EXPIRES=$3 run "$lockdown" >/dev/null 2>&1 || fail "lockdown (status $?)"
  [[ -e $home.locked ]]
}
lock P /bin/bash "" || fail "a working administrator was not counted"
if lock L /bin/bash ""; then fail "an administrator without a password was counted"; fi
if lock P /usr/bin/nologin ""; then fail "an administrator without a shell was counted"; fi
if lock P /bin/bash 1; then fail "an expired administrator was counted"; fi

echo "bootstrap: the sudo rule is cleaned up, links are not followed, the anime ids and the Google client are kept, lockdown needs a working admin"
