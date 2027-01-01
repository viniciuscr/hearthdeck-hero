#!/usr/bin/env bash
# Builds the system packages of a release into dist/ with nfpm
# (packaging/nfpm.yaml): hearthdeck-hero_<v>-1_amd64.deb,
# hearthdeck-hero-<v>-1.x86_64.rpm and
# hearthdeck-hero-<v>-1-x86_64.pkg.tar.zst. They hold the same binaries as
# the AppImage; users install the downloaded file (apt install ./file.deb,
# dnf install ./file.rpm, pacman -U file), and the app updates them later
# through the same package manager.
#   usage: scripts/packages.sh [version]
#   env:   NFPM=path to nfpm (2.48+ for Arch optdepends, default: on PATH)
#          BIN=folder of the binaries (default: target/release)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
VERSION=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
NFPM=${NFPM:-nfpm}
BIN=${BIN:-target/release}
[[ $BIN == /* ]] || BIN="$ROOT/$BIN"

[[ -x $BIN/hearthdeck-hero && -x $BIN/hearthdeck-hero-epic-login && -x $BIN/heronite-ext-host ]] ||
  cargo build --release -p heronite -p heronite-epic-login -p heronite-ext-host

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
MARKERS=$WORK/markers
mkdir -p "$MARKERS"
for format in deb rpm arch; do
  printf '%s\n' "$format" > "$MARKERS/package-format-$format"
done
# nfpm does not expand variables in file paths: fill the config in.
sed -e "s|\${VERSION}|$VERSION|g" -e "s|\${BIN}|$BIN|g" -e "s|\${MARKERS}|$MARKERS|g" packaging/nfpm.yaml > "$WORK/nfpm.yaml"

mkdir -p dist
rm -f dist/hearthdeck-hero_*.deb dist/hearthdeck-hero-*.rpm dist/hearthdeck-hero-*.pkg.tar.zst
# tar rounds fractional seconds while nFPM truncates them in .MTREE.
# Use whole seconds for both so pacman -Qkk can verify the installed files.
export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$(date +%s)}"
for packager in deb rpm archlinux; do
  "$NFPM" package --config "$WORK/nfpm.yaml" --packager "$packager" --target dist/
done

# nfpm compresses .pkg.tar.zst at zstd's default level (~3). Recompressing the
# payload keeps the exact package contents and metadata while cutting download
# size further.
if command -v zstd >/dev/null; then
  for pkg in dist/hearthdeck-hero-*-x86_64.pkg.tar.zst; do
    zstd -dc "$pkg" | zstd -19 -T0 -o "$WORK/pkg.tar.zst"
    mv "$WORK/pkg.tar.zst" "$pkg"
  done
fi

