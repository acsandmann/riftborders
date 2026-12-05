# riftborders

[![release](https://img.shields.io/github/v/release/acsandmann/riftborders?style=flat-square&label=release&color=555)](https://github.com/acsandmann/riftborders/releases) [![platform](https://img.shields.io/badge/platform-macOS-555?style=flat-square)](https://github.com/acsandmann/homebrew-tap/blob/main/Formula/riftborders.rb) [![license](https://img.shields.io/badge/license-AGPL--3.0--only-555?style=flat-square)](LICENSE)

window borders for macOS, written in rust. shared nine-slice textures, native window ordering, and live configuration.

## installation

```sh
brew install acsandmann/tap/riftborders
brew services start acsandmann/tap/riftborders
```

or run `riftborders` directly instead of using a service.

<details>
<summary>build from source</summary>

```sh
cargo install --git https://github.com/acsandmann/riftborders --locked
```

</details>

## benchmarks

compared with [jankyborders v1.9.0](https://github.com/FelixKratz/JankyBorders/tree/v1.9.0).

<!-- benchmark-charts:start -->

![Median daemon footprint by size (MiB)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiI0MDAgeCAzMDAgcHQiLCJzY29yZXMiOls4LjA1LDguMl19LHsibmFtZSI6IjgwMCB4IDYwMCBwdCIsInNjb3JlcyI6WzE2LjkyLDguMjRdfSx7Im5hbWUiOiIxMjAwIHggODAwIHB0Iiwic2NvcmVzIjpbMjYuNyw4LjIyXX0seyJuYW1lIjoiMTQ4OCB4IDkyNiBwdCIsInNjb3JlcyI6WzQzLjgsOC4xOV19XSwidGl0bGUiOiJtZWRpYW4gZGFlbW9uIGZvb3RwcmludCBieSBzaXplIChtaWIpIn0=.png)

![Daemon CPU time (ms per 300 updates)](https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiJtb3ZlbWVudCIsInNjb3JlcyI6WzgzLjM0LDM0Ljk2XX0seyJuYW1lIjoicmVzaXplIiwic2NvcmVzIjpbODE5LjQ5LDE2OS4yNF19LHsibmFtZSI6InNpemUganVtcHMiLCJzY29yZXMiOlsxNDgxLjIxLDE2Ni41MV19LHsibmFtZSI6ImZvY3VzIiwic2NvcmVzIjpbMTgxMS4zOCwzMjkuMDhdfSx7Im5hbWUiOiJhY3RpdmUtb25seSBmb2N1cyIsInNjb3JlcyI6WzE4MjEuOTUsMjkxLjg2XX1dLCJ0aXRsZSI6ImRhZW1vbiBjcHUgdGltZSAobXMgcGVyIDMwMCB1cGRhdGVzKSJ9.png)

<!-- benchmark-charts:end -->

with 30 windows, median daemon memory footprint was 10.56 MiB for riftborders and 326.99 MiB for jankyborders; with no windows, 6.95 MiB and 3.31 MiB, respectively.

measured on the same mac in separate sessions. memory figures are medians of three runs; CPU workloads were measured once per daemon. WindowServer and other system processes are excluded.

## configuration

`~/.config/riftborders/config.toml`

```toml
color = "#39a7ff"
inactive_color = "#00000000"
width = 3
corner_radius = "auto" # or a radius in points
placement = "center" # inside, center, outside
order = "above" # above, below
exclude_apps = [] # bundle IDs
suppress_maximized = false
```

outline colors accept `#RRGGBB`, `#RRGGBBAA`, `accent`, `appearance(light,dark)`, `glow(color)`, and `gradient(top_left=color,bottom_right=color)`. `background_color` sets a solid fill with `order = "below"`.

use `riftborders reload` after editing. other commands: `enable`, `disable`, `status`, `config`, `stop`.

## license

[AGPL-3.0-only](LICENSE)
