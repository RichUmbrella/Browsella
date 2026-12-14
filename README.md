# Browsella

[![Watch the Browsella demo (37 seconds)](docs/screenshots/00-demo.jpg)](https://github.com/RichUmbrella/Browsella/releases/download/0.4.10/browsella-demo.mp4)

Browsella is a Linux desktop browser built on an official
prebuilt Chromium Embedded Framework distribution. The React toolbar uses
Glisse. Browser tabs and desktop controls occupy separate glass groups at
the same height.

![Start page with the Midnight theme](docs/screenshots/01-start.jpg)

| | |
|---|---|
| ![A page with the menu open](docs/screenshots/03-more.jpg) | ![Site information under the address bar](docs/screenshots/04-siteinfo.jpg) |
| ![Address bar suggestions](docs/screenshots/05-suggestions.jpg) | ![Reader view](docs/screenshots/06-reader.jpg) |
| ![Settings, Themes](docs/screenshots/07-settings.jpg) | ![Light theme with History](docs/screenshots/08-light-history.jpg) |

To install a release as a desktop app (menu launcher, icon, taskbar, default
browser), follow [docs/INSTALL.md](docs/INSTALL.md). To build from source:

```sh
scripts/build-cef.sh
build/browsella/browsella --ozone-platform=x11 https://example.org
```

**Video:** releases play VP8, VP9 and AV1. H.264/AAC and Google's Widevine
module (Netflix and similar) can't be shipped with Browsella;
[docs/INSTALL.md](docs/INSTALL.md) explains how to add them to your own copy.
See also [what's missing compared to Chromium](docs/MISSING-FEATURES.md).

The default runs Alloy content views. Add `--browsella-style=chrome`
to evaluate Chrome style for the first content view. See
[Building and running](docs/BUILDING.md),
[Performance](docs/PERFORMANCE.md), and [Helium feature coverage](docs/helium-parity.md).

For the standalone UI preview with the Reader fixture, run
`npm --prefix ui ci --ignore-scripts` and `npm --prefix ui run dev`.
Use **Ctrl+Alt+R** to open Reader and **Aa** for its appearance controls.

[Archived Helium route](archive/helium/README.md) · [License notices](THIRD_PARTY_LICENSES)
