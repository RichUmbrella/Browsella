# Building and running

Use Linux x86_64 with an X11/XWayland desktop, Node 22.23.1, a recent stable
Rust compiler, a linker, `curl`, `jq`, `tar`, and user namespaces.
The supported engine input is the pinned official prebuilt CEF archive.
The fetch script checks archive size, the official SHA-1, and the pinned
SHA-256. The only compiled native code is the Browsella Rust shell and its
Rust dependency code.

```sh
scripts/build-cef.sh
build/browsella/browsella --ozone-platform=x11 https://example.org
build/browsella/browsella --ozone-platform=x11 --browsella-style=chrome https://example.org
```

Use `--user-data-dir=/absolute/path` for a separate profile. The default
profile is `$XDG_CONFIG_HOME/browsella` or `~/.config/browsella`.
`--browsella-decorated` requests desktop decorations for comparison.
`--browsella-native-toolbar` adds CEF's Chrome toolbar in Chrome style.

## Verification

Install the pinned Playwright browser with
`npm --prefix ui exec -- playwright install chromium` if necessary.
The native helpers need a graphical X11/XWayland session and `wmctrl`.
Capturing window screenshots also needs `xprop` and ImageMagick's `import`.

```sh
npm --prefix ui test
cargo test --locked --manifest-path blocker/Cargo.toml
desktop-file-validate packaging/appimage/browsella.desktop
node bench/cef-smoke.mjs build/browsella/browsella
node bench/cef-smoke.mjs build/browsella/browsella --browsella-style=chrome
node bench/cef-capture.mjs build/browsella/browsella build/evidence
node bench/network-audit.mjs build/browsella/browsella build/evidence/network-audit.json
node bench/baseline.mjs "$PWD/build/browsella/browsella"
```

`BROWSELLA_TEST_CHROMIUM` can point to an existing sandbox-capable Chromium
headless shell for the preview suite. The ten-minute network audit records
host attempts, resolver rejections, transmitted HTTP headers, and connect
results using NetLog. Inspect the raw log locally if a new host appears.

## Local unsigned AppImage

```sh
scripts/package-cef.sh
build/artifacts/Browsella-0.1.0-x86_64.AppImage https://example.org
build/artifacts/Browsella-0.1.0-x86_64.AppImage --appimage-extract-and-run https://example.org
```

For extract-and-run, point `TMPDIR` to a filesystem with about 2 GB free
if the default temporary filesystem is small. The packaging script copies
CEF notices and runtime resources and creates a local SHA-256 manifest.
AppStream homepage and publisher are TODOs. Test profile and Web App
association behavior before use as a default browser.

## CEF update cadence

Review stable CEF security builds when published, with a target of one
business day to triage and seven days to validate a replacement. Treat an
exploited security fix as urgent. The local updater takes an exact stable
CEF version and a separately verified SHA-256. It looks up the stable
Linux x64 minimal archive and upstream SHA-1, builds a candidate runtime
in an isolated output directory, and validates the preview, blocker,
native Chrome and Alloy smoke checks, desktop entry, and ten-minute
network audit before updating the pin.

```sh
scripts/update-cef.sh 'EXACT_CEF_VERSION' 'VERIFIED_SHA256'
```

When a CEF API milestone changes, update both Rust binding pins and
their lock file, then rerun the validation. Release approval is separate.
