#!/usr/bin/env bash
# Checks the bootstrap's temporary sudo rule without root and without touching the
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

echo "bootstrap: the temporary sudo rule is cleaned up"
