#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
dir="$root/build/tools"
mkdir -p "$dir"
fetch() {
    local url="$1" path="$2" sha="$3"
    if [[ ! -f "$path" ]]; then
        curl -fsSL --retry 3 "$url" -o "$path.partial"
        mv "$path.partial" "$path"
    fi
    printf '%s  %s\n' "$sha" "$path" | sha256sum -c >&2
}
fetch https://github.com/AppImage/appimagetool/releases/download/1.9.0/appimagetool-x86_64.AppImage \
    "$dir/appimagetool" 46fdd785094c7f6e545b61afcfb0f3d98d8eab243f644b4b17698c01d06083d1
fetch https://github.com/AppImage/type2-runtime/releases/download/continuous/runtime-x86_64 \
    "$dir/runtime-x86_64" 617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46
chmod +x "$dir/appimagetool"
