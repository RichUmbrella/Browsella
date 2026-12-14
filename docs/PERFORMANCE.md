# Performance

Helium 0.22.7.1 was measured on a Linux desktop, using X11
through XWayland, fresh temporary profiles, and same-origin loopback
pages. The Linux tarball matched SHA-256
`793ccefe1c1890230adcd8da7f7b2dc993ebb3ad60cd175921cdc5778207dccd`.
Ten launches per condition measured elapsed time until CDP listed all
titled tabs and summed browser process-tree PSS after 700 ms. P95 uses the
nearest rank, which is the maximum at ten samples.

| Tabs | CDP target readiness median / p95 (ms) | PSS median / p95 (MiB) |
| --- | ---: | ---: |
| 1 | 247 / 307 | 463.2 / 485.1 |
| 10 | 328 / 360 | 542.2 / 576.9 |
| 30 | 490.5 / 501 | 758.4 / 773.0 |

The [measurement script](../bench/baseline.mjs) is included. Run
`node bench/baseline.mjs /absolute/path/to/helium` from a graphical
session to collect another sample. The timings include CDP polling,
page load, and shared system load. They are fixture smoke measurements.
The cache state was uncontrolled and the machine differs from the
reference hardware. Full replay, browser benchmark suites,
first-interactive and UI frame-time metrics remain open.

## CEF Alloy smoke spike

Measured on the same computer and XWayland with the same
script, local fixture, fresh-profile policy, and ten runs per condition.
Browsella uses Chromium 156 and the Helium reference uses Chromium 158.
Their default services, browser features and profiles differ. This is a
cross-build smoke comparison under those stated conditions.

| Tabs | CDP readiness median / p95 (ms) | PSS median / p95 (MiB) |
| --- | ---: | ---: |
| 1 | 226 / 229 | 195.2 / 198.4 |
| 10 | 277 / 298 | 299.0 / 300.9 |
| 30 | 437.5 / 462 | 491.8 / 497.5 |

At 30 tabs the sampled medians were 10.8% lower for CDP target time and
35.1% lower for PSS. These results describe the narrower Alloy prototype
on this fixture. The Chrome-style comparison only uses the Chrome runtime
for its first content view and is outside this table.
