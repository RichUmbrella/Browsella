# Browsella

Browsella is a Linux desktop browser prototype built on an official
prebuilt Chromium Embedded Framework distribution. The React toolbar uses
Glisse. Browser tabs and desktop controls occupy separate glass groups at
the same height.

```sh
scripts/build-cef.sh
build/browsella/browsella --ozone-platform=x11 https://example.org
```

The default runs Alloy content views. Add `--browsella-style=chrome`
to evaluate Chrome style for the first content view. See
[Building and running](docs/BUILDING.md), [CEF spike findings](docs/DECISIONS.md),
[Performance](docs/PERFORMANCE.md), and [Helium feature coverage](docs/helium-parity.md).

For the standalone UI preview with the Reader fixture, run
`npm --prefix ui ci --ignore-scripts` and `npm --prefix ui run dev`.
Use **Ctrl+Alt+R** to open Reader and **Aa** for its appearance controls.

[Archived Helium route](archive/helium/README.md) · [License notices](THIRD_PARTY_LICENSES)
