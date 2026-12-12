#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ $# != 2 ]]; then
    echo "Usage: $0 EXACT_STABLE_CEF_VERSION VERIFIED_ARCHIVE_SHA256" >&2
    exit 2
fi

version="$1"
sha="$2"
[[ "$sha" =~ ^[0-9a-f]{64}$ ]]
mkdir -p build
candidate="$(mktemp -d "$PWD/build/cef-update.XXXXXX")"
curl --fail --silent --show-error --location https://cef-builds.spotifycdn.com/index.json \
    | jq -e --arg version "$version" --arg sha "$sha" '
      [.linux64.versions[] | select(.channel == "stable" and .cef_version == $version)
       | .files[] | select(.type == "minimal")
       | {version: $version, archive: .name, size, sha1, sha256: $sha}]
      | if length == 1 then .[0] else error("Expected one official stable Linux x64 minimal archive") end
    ' > "$candidate/cef-pin.json"

BROWSELLA_RUNTIME_DIR="$candidate/runtime" scripts/build-cef.sh "$candidate/cef-pin.json"
npm --prefix ui test
cargo test --locked --manifest-path blocker/Cargo.toml
desktop-file-validate packaging/appimage/browsella.desktop
sh -n packaging/appimage/AppRun
bash -n packaging/appimage/build.sh
node bench/cef-smoke.mjs "$candidate/runtime/browsella"
node bench/cef-smoke.mjs "$candidate/runtime/browsella" --browsella-style=chrome
node bench/network-audit.mjs "$candidate/runtime/browsella" "$candidate/network-audit.json"

install -m 0644 "$candidate/cef-pin.json" shell/cef-pin.json
printf 'Pin updated. Validated runtime and audit: %s\n' "$candidate"
