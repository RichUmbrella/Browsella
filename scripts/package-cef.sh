#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
cd "$(dirname "$0")/.."
scripts/fetch-appimage-tools.sh
APPIMAGETOOL="$PWD/build/tools/appimagetool" \
APPIMAGETOOL_SHA256=46fdd785094c7f6e545b61afcfb0f3d98d8eab243f644b4b17698c01d06083d1 \
APPIMAGE_RUNTIME="$PWD/build/tools/runtime-x86_64" \
APPIMAGE_RUNTIME_SHA256=617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46 \
    packaging/appimage/build.sh "${1:-build/browsella}" "${2:-0.2.14}" "${3:-build/artifacts}"
