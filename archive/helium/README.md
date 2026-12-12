# Paused Helium route

This preserves the Helium patch overlay, draft Mojo schema, pinned submodule,
and the inherited build and publish machinery. Browsella switched to prebuilt
CEF on December 8, 2026 to avoid a Chromium source build and VM rental on a
host with about 49 GB free. Historical paths in the archived scripts assume
their original positions in a Helium checkout. Resume by restoring those
paths in a dedicated branch and consulting the historical entries in
`docs/DECISIONS.md`.
