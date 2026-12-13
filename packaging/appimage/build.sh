#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail
if [[ $# != 3 ]]; then
    echo "Usage: $0 BROWSELLA_RUNTIME_DIR VERSION OUTPUT_DIR" >&2
    exit 2
fi
: "${APPIMAGETOOL:?Point to a verified x86_64 appimagetool executable}"
: "${APPIMAGETOOL_SHA256:?Supply the appimagetool SHA-256}"
: "${APPIMAGE_RUNTIME:?Point to a verified static x86_64 AppImage runtime}"
: "${APPIMAGE_RUNTIME_SHA256:?Supply the runtime SHA-256}"
appimagetool="$(realpath "$APPIMAGETOOL")"
[[ "$(sha256sum < "$appimagetool" | cut -d' ' -f1)" == "$APPIMAGETOOL_SHA256" ]]
appimage_runtime="$(realpath "$APPIMAGE_RUNTIME")"
[[ "$(sha256sum < "$appimage_runtime" | cut -d' ' -f1)" == "$APPIMAGE_RUNTIME_SHA256" ]]
runtime="$(realpath "$1")"
version="$2"
[[ "$version" =~ ^[0-9]+(\.[0-9]+)+$ && -x "$runtime/browsella" && -f "$runtime/libcef.so" && -f "$runtime/ui/index.html" ]]
repo="$(cd "$(dirname "$0")/../.." && pwd)"
mkdir -p "$3"
output="$(realpath "$3")"
stage="$(mktemp -d "$output/.stage.XXXXXX")"
trap 'rm -rf -- "$stage"' EXIT
app="$stage/Browsella.AppDir"
mkdir -p "$app/opt/browsella" "$app/usr/share/applications" "$app/usr/share/metainfo"
cp -a "$runtime/." "$app/opt/browsella/"
# The updater keeps a codec CEF only across releases with the same CEF version.
python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$repo/shell/cef-pin.json" > "$app/opt/browsella/CEF_VERSION"
rm -f "$app/opt/browsella/chrome-sandbox"
install -m 0755 "$repo/packaging/appimage/AppRun" "$app/AppRun"
install -m 0644 "$repo/packaging/appimage/browsella.desktop" "$app/browsella.desktop"
install -m 0644 "$app/browsella.desktop" "$app/usr/share/applications/"
app_id="$(cat "$repo/branding/app-id")"
sed "s/__BROWSELLA_APP_ID__/$app_id/" "$repo/packaging/appimage/browsella.metainfo.xml" \
    > "$app/usr/share/metainfo/$app_id.metainfo.xml"
# Theme layout: usr/share/icons/hicolor/<size>/apps/browsella.png (plus
# scalable and symbolic), so Icon=browsella resolves after integration.
mkdir -p "$app/usr/share/icons"
cp -a "$repo/branding/hicolor" "$app/usr/share/icons/hicolor"
test -f "$app/usr/share/icons/hicolor/256x256/apps/browsella.png"
ln -s usr/share/icons/hicolor/256x256/apps/browsella.png "$app/browsella.png"
ln -s browsella.png "$app/.DirIcon"
# Bundled fallback fonts (used only when the host has no fontconfig setup).
fonts_staged=0
for family in liberation-sans-fonts liberation-serif-fonts liberation-mono-fonts; do
    for font in "$repo"/packaging/appimage/fonts/$family/*.ttf; do
        if [[ -f "$font" ]]; then
            install -Dm0644 "$font" "$app/usr/share/fonts/liberation/$(basename "$font")"
            fonts_staged=1
        fi
    done
done
if [[ "$fonts_staged" == 1 ]]; then
    install -Dm0644 "$repo/packaging/appimage/fonts.conf" "$app/etc/fonts/fonts.conf"
else
    echo "warning: no bundled fonts found under packaging/appimage/fonts; AppImage relies on host fontconfig" >&2
fi
desktop-file-validate "$app/browsella.desktop"
if command -v appstreamcli >/dev/null; then
    appstreamcli validate --no-net --explain "$app/usr/share/metainfo/$app_id.metainfo.xml"
fi

file="Browsella-$version-x86_64.AppImage"
cd "$stage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$appimagetool" --comp zstd --no-appstream \
    --runtime-file "$appimage_runtime" --mksquashfs-opt -processors --mksquashfs-opt 4 "$app" "$file"
sha256sum "$file" > SHA256SUMS
mv -- "$file" SHA256SUMS "$output/"
