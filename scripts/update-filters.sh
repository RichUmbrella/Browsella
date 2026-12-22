#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Refreshes the profile copies of the network filter lists. EasyList and
# EasyPrivacy go to network-filters.txt; uBlock Origin's lists (optional, trusted
# to use uBO's privileged scriptlets) go to ublock-filters.txt. Each file
# replaces only the bundled lists of the same kind. Browsella does this by itself
# once a day (shell/src/list_updates.rs), page rules included; this script pins checksums.
set -euo pipefail
sha='^[0-9a-f]{64}$'
# Any argument that is not a SHA-256 empties the list, so the usage check rejects it.
for value in "$@"; do [[ "$value" =~ $sha ]] || { set -- ; break; }; done
if [[ $# != 2 && $# != 7 ]]; then
    echo "Usage: $0 EASYLIST_SHA256 EASYPRIVACY_SHA256 [UBO_FILTERS_SHA256 UBO_PRIVACY_SHA256 UBO_UNBREAK_SHA256 UBO_QUICK_FIXES_SHA256 UBO_BADWARE_SHA256]" >&2
    exit 2
fi
profile="${BROWSELLA_PROFILE:-${XDG_CONFIG_HOME:-$HOME/.config}/browsella}"
mkdir -p "$profile"
temporary="$(mktemp -d "$profile/.filters.XXXXXX")"
trap 'rm -rf -- "$temporary"' EXIT
cd "$temporary"
fetch() { curl --fail --location --proto '=https' --proto-redir '=https' --max-filesize 6000000 -o "$1" "$2"; }
fetch easylist.txt https://easylist.to/easylist/easylist.txt
fetch easyprivacy.txt https://easylist.to/easylist/easyprivacy.txt
printf '%s  %s\n' "$1" easylist.txt "$2" easyprivacy.txt | sha256sum -c
{ cat easylist.txt; printf '\n'; cat easyprivacy.txt; } > network-filters.txt
if [[ $# == 7 ]]; then
    ubo=https://ublockorigin.github.io/uAssetsCDN/filters
    fetch ublock-filters.txt "$ubo/filters.min.txt"
    fetch ublock-privacy.txt "$ubo/privacy.min.txt"
    fetch ublock-unbreak.txt "$ubo/unbreak.min.txt"
    fetch ublock-quick-fixes.txt "$ubo/quick-fixes.min.txt"
    fetch ublock-badware.txt "$ubo/badware.min.txt"
    printf '%s  %s\n' "$3" ublock-filters.txt "$4" ublock-privacy.txt "$5" ublock-unbreak.txt "$6" ublock-quick-fixes.txt "$7" ublock-badware.txt | sha256sum -c
    for list in ublock-filters ublock-privacy ublock-unbreak ublock-quick-fixes ublock-badware; do cat "$list.txt"; printf '\n'; done > ublock-combined.txt
    mv ublock-combined.txt ../ublock-filters.txt
fi
mv network-filters.txt ../network-filters.txt
echo "Filter lists updated. Restart Browsella to load them."
