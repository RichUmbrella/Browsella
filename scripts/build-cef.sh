#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo"
cef="$(scripts/fetch-cef.sh "${1:-shell/cef-pin.json}")"
(cd blocker/lists && sha256sum -c SHA256SUMS)
npm --prefix ui ci --ignore-scripts
npm --prefix ui run build
# Panic messages embed source paths: keep the builder's home folder out of them.
RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$HOME=/build" \
BROWSELLA_CEF_LIB="$cef/Release" cargo build --locked --release --manifest-path shell/Cargo.toml

runtime="${BROWSELLA_RUNTIME_DIR:-build/browsella}"
mkdir -p "$runtime/ui"
cp -a "$cef/Resources/." "$runtime/"
install -m 0644 "$cef/Release/"{libcef.so,libvk_swiftshader.so,libvulkan.so.1,v8_context_snapshot.bin,vk_swiftshader_icd.json} "$runtime/"
install -m 0644 "$cef/LICENSE.txt" "$runtime/CEF-LICENSE.txt"
install -m 0644 "$cef/CREDITS.html" "$runtime/CEF-CREDITS.html"
install -m 0755 shell/target/release/browsella "$runtime/"
scripts/build-kde-browser.sh "$runtime"
cp -a ui/dist/. "$runtime/ui/"
