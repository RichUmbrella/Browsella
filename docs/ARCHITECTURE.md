# Architecture

Browsella's Rust shell links directly to the C API in the official
prebuilt Linux x64 `libcef.so`. The Rust bindings' link-only configuration
prevents their build script from fetching or compiling native CEF code.
The shell selects the explicit CEF 15600 API. Chromium subprocesses use
the same executable with Chromium's sandbox and Site Isolation.

One top-level CEF Views window hosts the React chrome as an Alloy view
and the active content view alongside it. Default content uses Alloy.
The comparison flag makes the first content view Chrome style and keeps
additional views Alloy, per CEF's one-Chrome-BrowserView window limit.
The standard CEF Chrome toolbar is separately opt-in for the spike.
Frameless mode provides Browsella window buttons and a draggable gap at
tab height. The native-decorated comparison is available independently.

The renderer registers its query functions only for the main frame at
`browsella://chrome/`. The browser-process handler verifies the browser ID
and frame URL, bounds message sizes, and parses a closed set of commands.
Navigation accepts HTTP and HTTPS URLs without embedded credentials.
The custom scheme serves the built UI only to the chrome browser. Its
responses enforce CSP and Trusted Types. Content receives no bridge
binding. Local CDP is enabled explicitly for test runs.

The chrome owns the visual layout and submits navigation, tab, and window
commands. CEF owns navigation history and content BrowserViews. Live Reader
extraction and extensions toolbar integration remain outside this spike.
The mock preview still runs its local Reader fixture. Its behavior is
covered by the existing Playwright test suite.

Runtime flags, selected preferences, and host-resolver rules disable or
block the tested telemetry and service paths. Service and tracking code
remains in the binary. The network audit uses an empty profile, no
extensions, a ten-minute idle interval, and a loopback browsing fixture.
The audit covers CEF NetLog events and does not collect browsing telemetry.
