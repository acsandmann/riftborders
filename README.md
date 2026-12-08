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

<p align="center">
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiIwIHdpbmRvd3MiLCJzY29yZXMiOlszLjMxLDMuNjddfSx7Im5hbWUiOiIxIHdpbmRvdyIsInNjb3JlcyI6WzE2Ljg5LDUuNTVdfSx7Im5hbWUiOiI1IHdpbmRvd3MiLCJzY29yZXMiOls1OS43Niw1LjgzXX0seyJuYW1lIjoiMTAgd2luZG93cyIsInNjb3JlcyI6WzEyMi4wNiw2LjA4XX0seyJuYW1lIjoiMjAgd2luZG93cyIsInNjb3JlcyI6WzIxOC4zOCw2LjczXX0seyJuYW1lIjoiMzAgd2luZG93cyIsInNjb3JlcyI6WzMyNi45OSw3LjJdfV0sInRpdGxlIjoibWVkaWFuIGRhZW1vbiBmb290cHJpbnQgKG1pYikgXHUwMGI3IDgwMCBcdTAwZDcgNjAwIHB0IHdpbmRvd3MifQ==.png" alt="Median daemon footprint (MiB) · 800 × 600 pt windows" />
</p>
<p align="center">
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiI0MDAgeCAzMDAgcHQiLCJzY29yZXMiOls4LjA1LDUuNThdfSx7Im5hbWUiOiI4MDAgeCA2MDAgcHQiLCJzY29yZXMiOlsxNi45Miw1LjU2XX0seyJuYW1lIjoiMTIwMCB4IDgwMCBwdCIsInNjb3JlcyI6WzI2LjcsNS42MV19LHsibmFtZSI6IjE0ODggeCA5MjYgcHQiLCJzY29yZXMiOls0My44LDUuNTldfV0sInRpdGxlIjoibWVkaWFuIGRhZW1vbiBmb290cHJpbnQgYnkgc2l6ZSAobWliKSJ9.png" alt="Median daemon footprint by size (MiB)" width="49%" />
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiJtb3ZlbWVudCIsInNjb3JlcyI6WzgzLjM0LDIxLjU3XX0seyJuYW1lIjoicmVzaXplIiwic2NvcmVzIjpbODE5LjQ5LDgyLjc3XX0seyJuYW1lIjoic2l6ZSBqdW1wcyIsInNjb3JlcyI6WzE0ODEuMjEsODQuMV19LHsibmFtZSI6ImZvY3VzIiwic2NvcmVzIjpbMTgxMS4zOCwxMDIuODldfSx7Im5hbWUiOiJhY3RpdmUtb25seSBmb2N1cyIsInNjb3JlcyI6WzE4MjEuOTUsMTQ4LjI0XX1dLCJ0aXRsZSI6ImRhZW1vbiBjcHUgdGltZSAobXMgcGVyIDMwMCB1cGRhdGVzKSJ9.png" alt="Daemon CPU time (ms per 300 updates)" width="49%" />
</p>

<!-- benchmark-charts:end -->

measured on the same mac in separate sessions with identical settings for both daemons. memory figures are medians of three runs; CPU workloads were measured once per daemon. WindowServer and other system processes are excluded.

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
