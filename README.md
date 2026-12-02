# riftborders

`~/.config/riftborders/config.toml`:

```toml
enabled = true
placement = "inside" # outside, center, inside
exclude_apps = ["com.apple.AppStore"] # exact bundle IDs
width = 3
color = "#39a7ffff" # RGB or RGBA
corner_radius = "auto" # or a fixed number; 0 gives square corners
```

```sh
riftborders style=uniform width=3 active_color=0xff39a7ff inactive_color=0xff494d64
riftborders 'active_color=gradient(top_left=0xffff8800,bottom_right=0xff3888ff)'
```

Supported options are `style` (`round`, `square`, `uniform`), `width`,
`active_color`, `inactive_color`, `background_color`, `hidpi`, `ax_focus`,
`blacklist`, `whitelist`, `order` (`above`, `below`), and
`apply-to=<window-id>` for live per-window changes. Colors use
`0xAARRGGBB`. Active and inactive outlines also accept `glow(0xAARRGGBB)`
and two-stop gradients across opposite corners. Background fills apply with
`order=below`. Lists accept comma-separated app names, executable names, or
bundle IDs.

## Why RiftBorders?

### One border image per matching style

Both daemons draw the border in a separate transparent window lined up with the app window. JankyBorders v1.9.0 draws each border into a bitmap the size of that transparent window, including its empty middle. RiftBorders draws a small border image once and shares it across windows with matching border styles. [Surface setup](src/border/layers.rs)

For the benchmark’s 3 pt outline at 2×, that image is **72 × 72 px (20.25 KiB)** per color. Core Animation stretches the straight segments along their length and keeps the corners and stroke width fixed. A larger window can therefore use the same image. At 30 windows, median daemon footprint was **10.56 MiB for RiftBorders** and **326.99 MiB for JankyBorders**. [Texture cache](src/border/slices.rs) · [Full results](benchmark/results/report.md)

### Position-only moves

Both daemons read the target bounds. JankyBorders queues `SLSTransactionMoveWindowWithGroup` in a new transaction and commits it. RiftBorders sends eligible whole-point origins directly to WindowServer through `SLSMoveWindowOnMatchingDisplayChangedSeed`, bypassing transaction creation and AppKit’s window-management bridge. WindowServer can discard a move if its display configuration changed. Fractional origins and combined layout or stacking changes use the transaction path. For 300 moves, RiftBorders used **36.37 ms** of daemon CPU, compared with **83.34 ms** for JankyBorders. [JankyBorders move](https://github.com/FelixKratz/JankyBorders/blob/v1.9.0/src/border.c#L306-L336) · [RiftBorders move](src/skylight.rs) · [Fallback](src/border.rs)

### Overlay reuse on focus

With inactive borders disabled, RiftBorders rebinds the existing overlay to the newly focused target and restacks it. At 30 windows it used **one native overlay**, compared with **30** in JankyBorders, which uses transparent paint for inactive borders. [Overlay reuse](src/daemon.rs) · [Active-only results](benchmark/results/report.md#active-only-resources)

<!-- benchmark-charts:start -->

![Median daemon footprint by size (MiB)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiI0MDAgeCAzMDAgcHQiLCJzY29yZXMiOls4LjA1LDguMl19LHsibmFtZSI6IjgwMCB4IDYwMCBwdCIsInNjb3JlcyI6WzE2LjkyLDguMjRdfSx7Im5hbWUiOiIxMjAwIHggODAwIHB0Iiwic2NvcmVzIjpbMjYuNyw4LjIyXX0seyJuYW1lIjoiMTQ4OCB4IDkyNiBwdCIsInNjb3JlcyI6WzQzLjgsOC4xOV19XSwidGl0bGUiOiJtZWRpYW4gZGFlbW9uIGZvb3RwcmludCBieSBzaXplIChtaWIpIn0=.png)

![Daemon CPU time (ms per 300 updates)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiJtb3ZlbWVudCIsInNjb3JlcyI6WzgzLjM0LDM0Ljk2XX0seyJuYW1lIjoicmVzaXplIiwic2NvcmVzIjpbODE5LjQ5LDE2OS4yNF19LHsibmFtZSI6InNpemUganVtcHMiLCJzY29yZXMiOlsxNDgxLjIxLDE2Ni41MV19LHsibmFtZSI6ImZvY3VzIiwic2NvcmVzIjpbMTgxMS4zOCwzMjkuMDhdfSx7Im5hbWUiOiJhY3RpdmUtb25seSBmb2N1cyIsInNjb3JlcyI6WzE4MjEuOTUsMjkxLjg2XX1dLCJ0aXRsZSI6ImRhZW1vbiBjcHUgdGltZSAobXMgcGVyIDMwMCB1cGRhdGVzKSJ9.png)

<!-- benchmark-charts:end -->

RiftBorders used **6.95 MiB vs. 3.31 MiB** with zero windows. The daemons ran in separate sessions on the same Mac. Memory figures are medians of three runs, and each CPU workload ran once per daemon. [Full report](benchmark/results/report.md) · [All charts and reproduction](benchmark/README.md)

## License

AGPL-3.0-only
