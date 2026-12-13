#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Copy a Browsella runtime and swap in a CEF build that has the proprietary
# codecs (H.264/AAC), for local use only. Official CEF builds leave them out
# for patent-licensing reasons, so the build is third-party: never ship it in
# a public release. Its CEF API hash must match the pinned CEF's.
#   scripts/apply-codec-cef.sh <codec cef_binary dir> [runtime] [output]
set -euo pipefail
cef="${1:?codec CEF folder (cef_binary_..._minimal)}"
runtime="${2:-build/browsella}"
out="${3:-build/browsella-codecs}"
pinned="$(ls -d build/cef/cef_binary_156.0.34*_minimal)"
hash() { grep -E 'define CEF_API_HASH|CEF_API_VERSION_' "$1/include/cef_api_hash.h"; }
if ! diff -q <(hash "$pinned") <(hash "$cef") >/dev/null; then
  echo "CEF API hash differs from $pinned: rebuild against it instead" >&2
  exit 1
fi
[[ -x "$runtime/browsella" ]] || { echo "no runtime at $runtime (run scripts/build-cef.sh)" >&2; exit 1; }
rm -rf "$out"
cp -a "$runtime" "$out"
cp -a "$cef/Resources/." "$out/"
install -m 0644 "$cef/Release/"{libcef.so,libvk_swiftshader.so,libvulkan.so.1,v8_context_snapshot.bin,vk_swiftshader_icd.json} "$out/"
echo "$out"
