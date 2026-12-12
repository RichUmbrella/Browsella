#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# KDE integration is optional. Other desktops use the XDG/GIO path.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:?runtime directory}/browsella-kde"
if ! command -v pkg-config >/dev/null || ! pkg-config --exists Qt6Core ||
   [[ ! -f /usr/include/KF6/KService/KApplicationTrader ]] || ! command -v c++ >/dev/null; then
    rm -f -- "$out"
    echo 'KService development files unavailable, using XDG desktop integration'
    exit 0
fi
c++ -std=c++17 -O2 -fPIC -I/usr/include/KF6/KService shell/src/kde-browser.cpp \
    -lKF6Service $(pkg-config --cflags --libs Qt6Core) -o "$out"
