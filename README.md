# riftborders

[![release](https://img.shields.io/github/v/release/acsandmann/riftborders?style=flat-square&label=release&color=555)](https://github.com/acsandmann/riftborders/releases) [![platform](https://img.shields.io/badge/platform-macOS-555?style=flat-square)](https://github.com/acsandmann/homebrew-tap/blob/main/Formula/riftborders.rb) [![license](https://img.shields.io/badge/license-AGPL--3.0--only-555?style=flat-square)](LICENSE)

window borders for macOS

## installation

```sh
brew install acsandmann/tap/riftborders
brew services start acsandmann/tap/riftborders
```

or run `riftborders` directly instead of using a service.

<details>
<summary>build from source</summary>

```sh
curl -fsSL https://blood-lang.org/install.sh | sh -s -- --version 0.0.24
git clone https://github.com/acsandmann/riftborders && cd riftborders
~/.blood/bin/blood pkg fetch
~/.blood/bin/blood build -o riftborders
```

riftborders is written in [blood](https://blood-lang.org). it needs macOS 15 or later.

</details>

## benchmarks

compared with [jankyborders v1.9.0](https://github.com/FelixKratz/JankyBorders).

<!-- benchmark-charts:start -->

<p align="center">
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiIwIHdpbmRvd3MiLCJzY29yZXMiOlszLjI4LDMuNzVdfSx7Im5hbWUiOiIxIHdpbmRvdyIsInNjb3JlcyI6WzE2LjQ1LDUuNjddfSx7Im5hbWUiOiI1IHdpbmRvd3MiLCJzY29yZXMiOls2Ni4yOCw1LjkyXX0seyJuYW1lIjoiMTAgd2luZG93cyIsInNjb3JlcyI6WzEyNS44OCw2LjJdfSx7Im5hbWUiOiIyMCB3aW5kb3dzIiwic2NvcmVzIjpbMjI1LjM5LDYuNzNdfSx7Im5hbWUiOiIzMCB3aW5kb3dzIiwic2NvcmVzIjpbMzIzLjI1LDcuMjldfV0sInRpdGxlIjoibWVkaWFuIGRhZW1vbiBmb290cHJpbnQgKG1pYikgXHUwMGI3IDgwMCBcdTAwZDcgNjAwIHB0IHdpbmRvd3MifQ==.png" alt="Median daemon footprint (MiB) · 800 × 600 pt windows" />
</p>
<p align="center">
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiI0MDAgeCAzMDAgcHQiLCJzY29yZXMiOls3Ljk1LDUuN119LHsibmFtZSI6IjgwMCB4IDYwMCBwdCIsInNjb3JlcyI6WzIwLjE5LDUuNjldfSx7Im5hbWUiOiIxMjAwIHggODAwIHB0Iiwic2NvcmVzIjpbMzEuNjQsNS42N119LHsibmFtZSI6IjE0ODggeCA5MjYgcHQiLCJzY29yZXMiOls0My4xMyw1LjY5XX1dLCJ0aXRsZSI6Im1lZGlhbiBkYWVtb24gZm9vdHByaW50IGJ5IHNpemUgKG1pYikifQ==.png" alt="Median daemon footprint by size (MiB)" width="49%" />
  <img src="https://edge.atticus.pw/bar/eyJsZWdlbmQiOlt7Im5hbWUiOiJqYW5reWJvcmRlcnMiLCJjb2xvciI6MzAxMzI3NzY5NX0seyJuYW1lIjoicmlmdGJvcmRlcnMiLCJjb2xvciI6MTQyMzM1Nzk1MX1dLCJwb2ludHMiOlt7Im5hbWUiOiJtb3ZlbWVudCIsInNjb3JlcyI6Wzg5LjE4LDM0LjI5XX0seyJuYW1lIjoicmVzaXplIiwic2NvcmVzIjpbODg4LjQ2LDEwNy4xN119LHsibmFtZSI6InNpemUganVtcHMiLCJzY29yZXMiOlsxMzU1LjE4LDk5LjY2XX0seyJuYW1lIjoiZm9jdXMiLCJzY29yZXMiOlsxNTI5LjQ0LDExNC43N119LHsibmFtZSI6ImFjdGl2ZS1vbmx5IGZvY3VzIiwic2NvcmVzIjpbMTQxNy40OCwxNTguNjddfV0sInRpdGxlIjoiZGFlbW9uIGNwdSB0aW1lIChtcyBwZXIgMzAwIHVwZGF0ZXMpIn0=.png" alt="Daemon CPU time (ms per 300 updates)" width="49%" />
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
