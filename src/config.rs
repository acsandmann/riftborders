mod bordersrc;
mod paint;
pub mod watch;

use crate::Result;
pub use paint::Paint;
use paint::argb;
use serde::Deserialize;
use std::{
    fs::OpenOptions,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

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
impl CornerRadius {
    pub fn fixed(&self) -> Option<f64> {
        match self {
            Self::Fixed(n) => Some(*n),
            Self::Mode(RadiusMode::Auto) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum RadiusMode {
    Auto,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Style {
    pub placement: Placement,
    pub width: f64,
    pub corner_radius: CornerRadius,
    #[serde(rename = "color", alias = "active_color")]
    pub active: Paint,
    #[serde(rename = "inactive_color")]
    pub inactive: Paint,
    #[serde(rename = "background_color", deserialize_with = "paint::solid")]
    pub background: u32,
    pub hidpi: bool,
    #[serde(rename = "order", deserialize_with = "order")]
    pub below: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            placement: Placement::Outside,
            width: 3.,
            corner_radius: CornerRadius::Mode(RadiusMode::Auto),
            active: Paint::Solid(0xff39a7ff),
            inactive: Paint::default(),
            background: 0,
            hidpi: true,
            below: false,
        }
    }
}
impl Style {
    pub fn paint(self, focused: bool) -> Paint {
        if focused { self.active } else { self.inactive }.resolved()
    }

    pub fn draws(self, focused: bool) -> bool {
        self.paint(focused).visible() || (self.below && self.background >> 24 != 0)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(flatten)]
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
            style: Style::default(),
            exclude_apps: Vec::new(),
            enabled: true,
            suppress_maximized: false,
            ax_focus: false,
            blacklist: Vec::new(),
            whitelist: Vec::new(),
        }
    }
}
impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let c: Self = toml::from_str(text)?;
        if !(0.1..=100.).contains(&c.style.width)
            || c.style
                .corner_radius
                .fixed()
                .is_some_and(|n| !(0.0..=500.).contains(&n))
        {
            return Err("width must be 0.1–100 and corner_radius 0–500 or \"auto\"".into());
        }
        Ok(c)
    }
}

fn order<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    let value = String::deserialize(d)?;
    parse_order(&value).map_err(serde::de::Error::custom)
}

fn parse_order(value: &str) -> Result<bool> {
    match value {
        "below" => Ok(true),
        "above" => Ok(false),
        _ => Err("expected above or below".into()),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StylePatch {
    active: Option<Paint>,
    inactive: Option<Paint>,
    background: Option<u32>,
    width: Option<f64>,
    corner_radius: Option<CornerRadius>,
    placement: Option<Placement>,
    below: Option<bool>,
    hidpi: Option<bool>,
}

impl StylePatch {
    pub fn resolve(self, style: Style) -> Style {
        Style {
            active: self.active.unwrap_or(style.active),
            inactive: self.inactive.unwrap_or(style.inactive),
            background: self.background.unwrap_or(style.background),
            width: self.width.unwrap_or(style.width),
            corner_radius: self.corner_radius.unwrap_or(style.corner_radius),
            placement: self.placement.unwrap_or(style.placement),
            below: self.below.unwrap_or(style.below),
            hidpi: self.hidpi.unwrap_or(style.hidpi),
        }
    }

    pub fn merge(&mut self, patch: Self) {
        self.active = patch.active.or(self.active);
        self.inactive = patch.inactive.or(self.inactive);
        self.background = patch.background.or(self.background);
        self.width = patch.width.or(self.width);
        self.corner_radius = patch.corner_radius.or(self.corner_radius);
        self.placement = patch.placement.or(self.placement);
        self.below = patch.below.or(self.below);
        self.hidpi = patch.hidpi.or(self.hidpi);
    }
}

pub struct Update {
    pub window: Option<u32>,
    pub style: StylePatch,
}

impl Config {
    fn janky() -> Self {
        Self {
            style: Style {
                active: Paint::Solid(0xffe1e3e4),
                width: 4.,
                hidpi: false,
                below: true,
                ..Style::default()
            },
            ax_focus: crate::skylight::ax_trusted(),
            ..Self::default()
        }
    }

    pub fn apply<'a>(&mut self, args: impl IntoIterator<Item = &'a str>) -> Result<Update> {
        let mut result = Update {
            window: None,
            style: StylePatch::default(),
        };
        let mut global_option = None;
        for arg in args {
            let (key, value) = arg.split_once('=').ok_or("expected key=value")?;
            let boolean = || match value {
                "on" | "true" => Ok(true),
                "off" | "false" => Ok(false),
                _ => Err("expected on or off"),
            };
            let list = || {
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            };
            match key {
                "color" | "active_color" => result.style.active = Some(Paint::parse(value)?),
                "inactive_color" => result.style.inactive = Some(Paint::parse(value)?),
                "background_color" => result.style.background = Some(argb(value)?),
                "width" => {
                    let width = value.parse()?;
                    if !(0.1..=100.).contains(&width) {
                        return Err("width must be 0.1–100".into());
                    }
                    result.style.width = Some(width)
                }
                "style" | "corner_radius" => {
                    result.style.corner_radius = Some(match value {
                        "round" | "auto" => CornerRadius::Mode(RadiusMode::Auto),
                        "square" => CornerRadius::Fixed(0.),
                        "uniform" => CornerRadius::Fixed(9.),
                        _ if key == "corner_radius" => {
                            let radius = value.parse()?;
                            if !(0.0..=500.).contains(&radius) {
                                return Err("corner_radius must be 0–500 or auto".into());
                            }
                            CornerRadius::Fixed(radius)
                        }
                        _ => return Err("expected round, square or uniform".into()),
                    })
                }
                "placement" => {
                    result.style.placement = Some(match value {
                        "outside" => Placement::Outside,
                        "center" => Placement::Center,
                        "inside" => Placement::Inside,
                        _ => return Err("expected outside, center or inside".into()),
                    })
                }
                "order" => result.style.below = Some(parse_order(value)?),
                "hidpi" => result.style.hidpi = Some(boolean()?),
                "ax_focus" | "enabled" | "suppress_maximized" | "blacklist" | "whitelist"
                | "exclude_apps" => {
                    match key {
                        "ax_focus" => self.ax_focus = boolean()?,
                        "enabled" => self.enabled = boolean()?,
                        "suppress_maximized" => self.suppress_maximized = boolean()?,
                        "blacklist" => self.blacklist = list(),
                        "whitelist" => self.whitelist = list(),
                        _ => self.exclude_apps = list(),
                    }
                    global_option = Some(key);
                }
                "apply-to" => {
                    result.window =
                        Some(std::num::NonZeroU32::try_from(value.parse::<u32>()?)?.get());
                }
                _ => return Err(format!("unknown option: {key}").into()),
            };
        }
        if let Some(key) = global_option
            && result.window.is_some()
        {
            return Err(format!("{key} applies globally").into());
        }
        if result.window.is_none() {
            self.style = result.style.resolve(self.style);
        }
        Ok(result)
    }

    pub fn candidates(home: &Path, explicit: Option<&Path>, legacy: bool) -> Result<Vec<PathBuf>> {
        if let Some(path) = explicit {
            return Ok(vec![std::path::absolute(path)?]);
        }
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let mut paths = Vec::new();
        if !legacy {
            paths.push(base.join("riftborders/config.toml"));
        }
        paths.extend([
            base.join("borders/bordersrc"),
            home.join(".config/borders/bordersrc"),
            home.join(".bordersrc"),
        ]);
        Ok(paths)
    }

    pub fn load(
        home: &Path,
        explicit: Option<&Path>,
        args: &[String],
        legacy: bool,
    ) -> Result<Self> {
        let mut source = None;
        for path in Self::candidates(home, explicit, legacy)? {
            if explicit.is_some() || path.try_exists()? {
                source = Some(path);
                break;
            }
        }
        let mut config = if let Some(path) = source {
            let mut file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&path)?;
            if !file.metadata()?.is_file() {
                return Err("configuration must be a regular file".into());
            }
            let mut text = String::new();
            file.read_to_string(&mut text)?;
            if text.starts_with("#!")
                || path.extension().is_some_and(|ext| ext == "sh")
                || path
                    .file_name()
                    .is_some_and(|name| name == "bordersrc" || name == ".bordersrc")
            {
                bordersrc::load(&path, &text)?
            } else {
                Self::parse(&text)?
            }
        } else if legacy {
            Self::janky()
        } else {
            Self::default()
        };
        if config
            .apply(args.iter().map(String::as_str))?
            .window
            .is_some()
        {
            return Err("apply-to requires a running Rift Borders instance".into());
        }
        Ok(config)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn config_contract() {
        let c = super::Config::parse("color = '#ff000080'\nwidth = 4").unwrap();
        assert_eq!(c.style.active, super::Paint::Solid(0x80ff0000));
        for text in [
            "width = -1",
            "width = nan",
            "color = '#oops'",
            "unknown = 1",
        ] {
            assert!(super::Config::parse(text).is_err());
        }
    }
}

#[cfg(test)]
#[test]
fn per_window_style_changes_compose_and_inherit_global_updates() {
    let mut changed = Config::default();
    let width = changed.apply(["apply-to=123", "width=8"]).unwrap();
    let color = changed.apply(["apply-to=123", "color=#ff0000"]).unwrap();
    assert_eq!(width.window, color.window);
    let mut styles = width.style;
    styles.merge(color.style);
    let global = Config::parse("width = 4\norder = 'below'\nhidpi = false").unwrap();
    let resolved = styles.resolve(global.style);
    assert_eq!(resolved.width, 8.);
    assert_eq!(resolved.active, Paint::Solid(0xffff0000));
    assert!(resolved.below);
    assert!(!resolved.hidpi);
}
