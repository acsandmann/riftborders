mod paint;

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub use paint::Paint;
use serde::Deserialize;

use crate::Result;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Outside,
    Center,
    Inside,
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum CornerRadius {
    Fixed(f64),
    Mode(RadiusMode),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RadiusMode {
    Auto,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub style: Style,
    pub exclude_apps: Vec<String>,
    pub enabled: bool,
    pub suppress_maximized: bool,
    pub ax_focus: bool,
    pub blacklist: Vec<String>,
    pub whitelist: Vec<String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            style: Style {
                active: Some(Paint::Solid(0xff39a7ff)),
                inactive: Some(Paint::default()),
                width: Some(3.),
                corner_radius: Some(CornerRadius::Mode(RadiusMode::Auto)),
                placement: Some(Placement::Center),
                order: Some(Order::Above),
                background: Some(Solid(0)),
                hidpi: Some(true),
            },
            exclude_apps: Vec::new(),
            enabled: true,
            suppress_maximized: false,
            ax_focus: false,
            blacklist: Vec::new(),
            whitelist: Vec::new(),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Style {
    #[serde(rename = "color", alias = "active_color")]
    active: Option<Paint>,
    #[serde(rename = "inactive_color")]
    inactive: Option<Paint>,
    #[serde(rename = "background_color")]
    background: Option<Solid>,
    width: Option<f64>,
    corner_radius: Option<CornerRadius>,
    placement: Option<Placement>,
    order: Option<Order>,
    hidpi: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Order {
    Above,
    Below,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
struct Solid(#[serde(deserialize_with = "paint::solid")] u32);

impl Style {
    pub fn resolve(self, base: Self) -> Self {
        Self {
            active: self.active.or(base.active),
            inactive: self.inactive.or(base.inactive),
            background: self.background.or(base.background),
            width: self.width.or(base.width),
            corner_radius: self.corner_radius.or(base.corner_radius),
            placement: self.placement.or(base.placement),
            order: self.order.or(base.order),
            hidpi: self.hidpi.or(base.hidpi),
        }
    }

    pub fn width(self) -> f64 { self.width.unwrap_or(3.) }

    pub fn radius(self) -> Option<f64> {
        if let Some(CornerRadius::Fixed(n)) = self.corner_radius {
            Some(n)
        } else {
            None
        }
    }

    pub fn placement(self) -> Placement { self.placement.unwrap_or(Placement::Center) }

    pub fn hidpi(self) -> bool { self.hidpi.unwrap_or(true) }

    pub fn below(self) -> bool { self.order == Some(Order::Below) }

    pub fn background(self) -> u32 { self.background.map_or(0, |c| c.0) }

    pub fn paint(self, focused: bool) -> Paint {
        (if focused {
            self.active.unwrap_or(Paint::Solid(0xff39a7ff))
        } else {
            self.inactive.unwrap_or_default()
        })
        .resolved()
    }

    pub fn draws(self, focused: bool) -> bool {
        self.paint(focused).visible() || (self.below() && self.background() >> 24 != 0)
    }
}

pub struct Update {
    pub window: Option<u32>,
    pub style: Style,
}

impl Config {
    pub fn filters_apps(&self) -> bool {
        !(self.exclude_apps.is_empty() && self.blacklist.is_empty() && self.whitelist.is_empty())
    }

    fn janky() -> Self {
        Self {
            style: Style {
                active: Some(Paint::Solid(0xffe1e3e4)),
                width: Some(4.),
                hidpi: Some(false),
                order: Some(Order::Below),
                placement: Some(Placement::Outside),
                ..Style::default()
            },
            ax_focus: crate::skylight::ax_trusted(),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Self> {
        let mut config = Self::default();
        config.update(toml::from_str(text)?, None)?;
        Ok(config)
    }

    pub fn apply<'a>(&mut self, args: impl IntoIterator<Item = &'a str>) -> Result<Update> {
        use toml::Value;
        let mut window = None;
        let mut settings = toml::Table::new();
        for arg in args {
            let (key, value) = arg.split_once('=').ok_or("expected key=value")?;
            if key == "apply-to" {
                window = Some(std::num::NonZeroU32::try_from(value.parse::<u32>()?)?.get());
                continue;
            }
            let (key, value) = match key {
                "active_color" => ("color", Value::String(value.into())),
                "style" | "corner_radius" => ("corner_radius", match value {
                    "round" | "auto" => Value::String("auto".into()),
                    "square" => Value::Float(0.),
                    "uniform" => Value::Float(9.),
                    _ if key == "corner_radius" => Value::Float(value.parse()?),
                    _ => return Err("expected round, square or uniform".into()),
                }),
                "width" => (key, Value::Float(value.parse()?)),
                "ax_focus" | "enabled" | "suppress_maximized" | "hidpi" => (
                    key,
                    Value::Boolean(match value {
                        "on" | "true" => true,
                        "off" | "false" => false,
                        _ => return Err("expected on or off".into()),
                    }),
                ),
                "exclude_apps" | "blacklist" | "whitelist" => (
                    key,
                    Value::Array(
                        value
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| Value::String(s.into()))
                            .collect(),
                    ),
                ),
                // Unknown keys are rejected by the shared TOML decoder.
                _ => (key, Value::String(value.into())),
            };
            settings.insert(key.to_owned(), value);
        }
        self.update(settings, window)
    }

    fn update(&mut self, mut table: toml::Table, window: Option<u32>) -> Result<Update> {
        let mut next = None;
        // One list defines the global-only keys and their typed decoding. Unknown keys still go to Style.
        macro_rules! globals {
            ($($field:ident),+ $(,)?) => { $(
                if let Some(value) = table.remove(stringify!($field)) {
                    next.get_or_insert_with(|| self.clone()).$field = value.try_into()?;
                }
            )+ };
        }
        globals!(
            enabled,
            ax_focus,
            suppress_maximized,
            exclude_apps,
            blacklist,
            whitelist
        );
        let style: Style = toml::Value::Table(table).try_into()?;
        let resolved = style.resolve(self.style);
        if !(0.1..=100.).contains(&resolved.width())
            || resolved.radius().is_some_and(|r| !(0. ..=500.).contains(&r))
        {
            return Err("width must be 0.1–100 and corner_radius 0–500 or auto".into());
        }
        if window.is_none() {
            if let Some(next) = next {
                *self = next;
            }
            self.style = resolved;
        } else if next.is_some() {
            return Err("apply-to only accepts style options".into());
        }
        Ok(Update { window, style })
    }

    pub fn path(home: &Path, explicit: Option<&Path>) -> Result<PathBuf> {
        if let Some(path) = explicit {
            return Ok(std::path::absolute(path)?);
        }
        Ok(std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"))
            .join("riftborders/config.toml"))
    }

    pub fn read(path: &Path, explicit: bool, args: &[String], legacy: bool) -> Result<Self> {
        let mut config = if legacy {
            Self::janky()
        } else {
            Self::default()
        };
        match OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path) {
            Ok(file) => {
                if !file.metadata()?.is_file() {
                    return Err("configuration must be a regular file".into());
                }
                let mut text = String::new();
                file.take(65537).read_to_string(&mut text)?;
                if text.len() > 65536 {
                    return Err("configuration exceeds 64 KiB".into());
                }
                config.update(toml::from_str(&text)?, None)?;
            }
            Err(error) if !explicit && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if config.apply(args.iter().map(String::as_str))?.window.is_some() {
            return Err("apply-to requires a running RiftBorders instance".into());
        }
        Ok(config)
    }
}

#[cfg(test)]
#[test]
fn config_contract() {
    let c = Config::parse("color = '#ff000080'\nwidth = 4").unwrap();
    assert_eq!(c.style.paint(true), Paint::Solid(0x80ff0000));
    for text in [
        "width = -1",
        "width = nan",
        "color = '#oops'",
        "unknown = 1",
    ] {
        assert!(Config::parse(text).is_err());
    }
}

#[cfg(test)]
#[test]
fn per_window_style_changes_compose_and_inherit_global_updates() {
    let mut changed = Config::default();
    let width = changed.apply(["apply-to=123", "width=8"]).unwrap();
    let color = changed.apply(["apply-to=123", "color=#ff0000"]).unwrap();
    assert_eq!(width.window, color.window);
    let styles = color.style.resolve(width.style);
    let global = Config::parse("width = 4\norder = 'below'\nhidpi = false").unwrap();
    let resolved = styles.resolve(global.style);
    assert_eq!(resolved.width(), 8.);
    assert_eq!(resolved.paint(true), Paint::Solid(0xffff0000));
    assert!(resolved.below());
    assert!(!resolved.hidpi());
}
