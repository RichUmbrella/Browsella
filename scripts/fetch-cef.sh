#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo"
pin="${1:-shell/cef-pin.json}"
version="$(jq -er '.version' "$pin")"
archive="$(jq -er '.archive' "$pin")"
sha1="$(jq -er '.sha1' "$pin")"
sha256="$(jq -er '.sha256' "$pin")"
size="$(jq -er '.size' "$pin")"
[[ "$(uname -m)" == x86_64 && "$version" =~ ^[0-9.]+\+g[0-9a-f]+\+chromium-[0-9.]+$ ]]
[[ "$archive" == "cef_binary_${version}_linux64_minimal.tar.xz" || "$archive" == "cef_binary_${version}_linux64.tar.xz" ]]
[[ "$sha1" =~ ^[0-9a-f]{40}$ && "$sha256" =~ ^[0-9a-f]{64}$ ]]
mkdir -p build/cef
cd build/cef
if [[ ! -f "$archive" ]]; then
    curl --fail --location --retry 3 --output "$archive.partial" "https://cef-builds.spotifycdn.com/$archive"
    mv "$archive.partial" "$archive"
fi
[[ "$(stat -c '%s' "$archive")" == "$size" ]]
printf '%s  %s\n' "$sha1" "$archive" | sha1sum -c >&2
printf '%s  %s\n' "$sha256" "$archive" | sha256sum -c >&2
directory="${archive%.tar.xz}"
if [[ ! -f "$directory/.verified-$sha256" ]]; then
    tar -xf "$archive"
    test -f "$directory/Release/libcef.so"
    touch "$directory/.verified-$sha256"
fi
realpath "$directory"
