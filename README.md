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

## Benchmarks

[Benchmark charts and reproduction guide](benchmark/README.md).

## license

AGPL-3.0-only
