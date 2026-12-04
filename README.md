# riftborders

window borders for macOS, written in rust. designed around shared rendering resources, inexpensive window updates, and native window ordering.

## benchmarks

compared with [jankyborders v1.9.0](https://github.com/FelixKratz/JankyBorders/tree/v1.9.0).

<!-- benchmark-charts:start -->

![Median daemon footprint by size (MiB)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiI0MDAgeCAzMDAgcHQiLCJzY29yZXMiOls4LjA1LDguMl19LHsibmFtZSI6IjgwMCB4IDYwMCBwdCIsInNjb3JlcyI6WzE2LjkyLDguMjRdfSx7Im5hbWUiOiIxMjAwIHggODAwIHB0Iiwic2NvcmVzIjpbMjYuNyw4LjIyXX0seyJuYW1lIjoiMTQ4OCB4IDkyNiBwdCIsInNjb3JlcyI6WzQzLjgsOC4xOV19XSwidGl0bGUiOiJtZWRpYW4gZGFlbW9uIGZvb3RwcmludCBieSBzaXplIChtaWIpIn0=.png)

![Daemon CPU time (ms per 300 updates)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiJtb3ZlbWVudCIsInNjb3JlcyI6WzgzLjM0LDM0Ljk2XX0seyJuYW1lIjoicmVzaXplIiwic2NvcmVzIjpbODE5LjQ5LDE2OS4yNF19LHsibmFtZSI6InNpemUganVtcHMiLCJzY29yZXMiOlsxNDgxLjIxLDE2Ni41MV19LHsibmFtZSI6ImZvY3VzIiwic2NvcmVzIjpbMTgxMS4zOCwzMjkuMDhdfSx7Im5hbWUiOiJhY3RpdmUtb25seSBmb2N1cyIsInNjb3JlcyI6WzE4MjEuOTUsMjkxLjg2XX1dLCJ0aXRsZSI6ImRhZW1vbiBjcHUgdGltZSAobXMgcGVyIDMwMCB1cGRhdGVzKSJ9.png)

<!-- benchmark-charts:end -->

at 30 windows, the median daemon footprint was 10.56 MiB for riftborders and 326.99 MiB for jankyborders. with no windows, the respective footprints were 6.95 MiB and 3.31 MiB.

both daemons were measured on the same mac in separate sessions. memory measurements are medians of three runs; each CPU workload was measured once per daemon. the figures describe daemon resource usage, not total WindowServer or system usage.

<details>
<summary>raw benchmark data</summary>

<!-- benchmark-charts:start -->

| benchmark | jankyborders | riftborders |
| --- | ---: | ---: |
| footprint at 400 × 300 pt (MiB) | 8.05 | 8.20 |
| footprint at 800 × 600 pt (MiB) | 16.92 | 8.24 |
| footprint at 1200 × 800 pt (MiB) | 26.70 | 8.22 |
| footprint at 1488 × 926 pt (MiB) | 43.80 | 8.19 |
| CPU per 300 moves (ms) | 83.34 | 34.96 |
| CPU per 300 resizes (ms) | 819.49 | 169.24 |
| CPU per 300 size jumps (ms) | 1481.21 | 166.51 |
| CPU per 300 focus changes (ms) | 1811.38 | 329.08 |
| CPU per 300 focus changes, active border only (ms) | 1821.95 | 291.86 |

<!-- benchmark-charts:end -->

</details>

## implementation

**nine-slice rendering.** rather than allocating a window-sized bitmap for each outline, riftborders caches small, reusable border textures. core animation stretches the straight edges while preserving the corners and stroke width. the benchmark's 3 pt outline at 2× uses a 72 × 72 px texture (20.25 KiB) per color, independent of window size for sufficiently large windows. [source](src/border/slices.rs)

**direct window moves.** eligible position-only updates go directly to WindowServer through `SLSMoveWindowOnMatchingDisplayChangedSeed`, avoiding transaction allocation. fractional origins and updates involving resizing or stacking use the transaction path. [source](src/skylight.rs)

**overlay reuse.** when only the active border is visible, its overlay is transferred between focused windows rather than retained for each target. in the 30-window benchmark, riftborders used one native overlay; jankyborders used 30. [source](src/daemon/redraw.rs)

## configuration

`~/.config/riftborders/config.toml`

```toml
enabled = true
placement = "inside" # outside, center, inside
width = 3
color = "#39a7ffff" # RGB or RGBA
corner_radius = "auto" # or a fixed radius; 0 for square corners
exclude_apps = ["com.apple.AppStore"] # exact bundle IDs
suppress_maximized = false
```

run `riftborders` to start the daemon and `riftborders reload` to reload the configuration.

jankyborders-style arguments are also supported, including live updates:

```sh
riftborders style=uniform width=3 active_color=0xff39a7ff inactive_color=0xff494d64
riftborders 'active_color=gradient(top_left=0xffff8800,bottom_right=0xff3888ff)'
```

options include `style` (`round`, `square`, `uniform`), `width`, `active_color`, `inactive_color`, `background_color`, `hidpi`, `ax_focus`, `blacklist`, `whitelist`, and `order` (`above`, `below`). use `apply-to=<window-id>` with style options to update an individual window.

colors use `0xAARRGGBB` in the examples above. outlines also support `glow(0xAARRGGBB)`, two-stop diagonal gradients, `accent`, and `appearance(LIGHT,DARK)`. background fills require `order=below`. blacklists and whitelists accept comma-separated app names, executable names, or bundle IDs.

## license

AGPL-3.0-only
