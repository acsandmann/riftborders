mod paint;

use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use paint::Paint;
pub use paint::RenderPaint;
use serde::Deserialize;
use toml::Value;

use crate::Result;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    Outside,
    Center,
    Inside,
}

#[derive(Clone, Copy, Debug)]
pub struct Style {
    active: Paint,
    inactive: Paint,
    pub background: u32,
    pub width: f64,
    pub radius: Option<f64>,
    pub placement: Placement,
    pub below: bool,
    pub hidpi: bool,
}

impl Style {
    pub fn paint(self, focused: bool) -> RenderPaint {
        if focused { self.active } else { self.inactive }.resolve()
    }

    pub fn draws(self, paint: RenderPaint) -> bool {
        paint.visible() || (self.below && self.background >> 24 != 0)
    }
}

#[derive(Debug)]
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
                active: Paint::Fixed(RenderPaint::Solid(0xff39a7ff)),
                inactive: Paint::Fixed(RenderPaint::Solid(0)),
                width: 3.,
                radius: None,
                placement: Placement::Center,
                below: false,
                background: 0,
                hidpi: true,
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

fn number(value: &Value, range: std::ops::RangeInclusive<f64>) -> Result<f64> {
    let number = value.as_float().or_else(|| value.as_integer().map(|n| n as f64));
    number.filter(|number| range.contains(number)).ok_or_else(|| {
        format!("expected a number from {} to {}", range.start(), range.end()).into()
    })
}

pub type StylePatch = toml::Table;

impl Style {
    pub fn patched(mut self, patch: &StylePatch) -> Result<Self> {
        for (key, value) in patch {
            self.apply(key, value)?;
        }
        Ok(self)
    }

    fn apply(&mut self, key: &str, value: &Value) -> Result<()> {
        match key {
            "color" => self.active = Paint::parse(as_string(value)?)?,
            "inactive_color" => self.inactive = Paint::parse(as_string(value)?)?,
            "background_color" => self.background = paint::argb(as_string(value)?)?,
            "width" => self.width = number(value, 0.1..=100.)?,
            "corner_radius" if value.as_str() == Some("auto") => self.radius = None,
            "corner_radius" => self.radius = Some(number(value, 0. ..=500.)?),
            "placement" => self.placement = Placement::deserialize(value.clone())?,
            "order" => {
                self.below = match as_string(value)? {
                    "above" => false,
                    "below" => true,
                    _ => return Err("expected above or below".into()),
                }
            }
            "hidpi" => self.hidpi = value.as_bool().ok_or("hidpi expects a boolean")?,
            _ => return Err(format!("unknown style setting {key}").into()),
        }
        Ok(())
    }
}

fn as_string(value: &Value) -> Result<&str> { Ok(value.as_str().ok_or("expected a string")?) }

pub enum Update {
    Global(toml::Table),
    Window(u32, StylePatch),
}

impl Update {
    pub fn parse<'a>(args: impl IntoIterator<Item = &'a str>) -> Result<Self> {
        let mut window = None;
        let mut settings = toml::Table::new();
        for arg in args {
            let (key, value) = arg.split_once('=').ok_or("expected key=value")?;
            if key == "apply-to" {
                window = Some(std::num::NonZeroU32::try_from(value.parse::<u32>()?)?.get());
                continue;
            }
            let value = match (key, value) {
                ("style" | "corner_radius", "round" | "auto") => Value::String("auto".into()),
                ("style" | "corner_radius", "square") => Value::Float(0.),
                ("style" | "corner_radius", "uniform") => Value::Float(9.),
                ("style", _) => return Err("expected round, square or uniform".into()),
                ("width" | "corner_radius", value) => Value::Float(value.parse()?),
                ("ax_focus" | "enabled" | "suppress_maximized" | "hidpi", value) => {
                    Value::Boolean(match value {
                        "on" | "true" => true,
                        "off" | "false" => false,
                        _ => return Err("expected on or off".into()),
                    })
                }
                ("exclude_apps" | "blacklist" | "whitelist", value) => Value::Array(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.into()))
                        .collect(),
                ),
                (_, value) => Value::String(value.into()),
            };
            let key = match key {
                "active_color" => "color",
                "style" => "corner_radius",
                key => key,
            };
            settings.insert(key.to_owned(), value);
        }
        match window {
            Some(_) if settings.is_empty() => Err("apply-to requires a style option".into()),
            Some(id) => Ok(Self::Window(id, settings)),
            None => Ok(Self::Global(settings)),
        }
    }
}

impl Config {
    pub fn filters_apps(&self) -> bool {
        !(self.exclude_apps.is_empty() && self.blacklist.is_empty() && self.whitelist.is_empty())
    }

    fn janky() -> Self {
        let mut config = Self::default();
        config.style.active = Paint::Fixed(RenderPaint::Solid(0xffe1e3e4));
        config.style.width = 4.;
        config.style.hidpi = false;
        config.style.below = true;
        config.style.placement = Placement::Outside;
        config.ax_focus = crate::skylight::ax_trusted();
        config
    }

    pub fn apply(&mut self, mut settings: toml::Table) -> Result<()> {
        if let Some(color) = settings.remove("active_color")
            && settings.insert("color".into(), color).is_some()
        {
            return Err("duplicate active color".into());
        }
        let mut style = self.style;
        let (mut enabled, mut ax_focus, mut suppress_maximized) =
            (self.enabled, self.ax_focus, self.suppress_maximized);
        let (mut exclude_apps, mut blacklist, mut whitelist) = (None, None, None);
        for (key, value) in settings {
            match key.as_str() {
                "enabled" => enabled = value.try_into()?,
                "ax_focus" => ax_focus = value.try_into()?,
                "suppress_maximized" => suppress_maximized = value.try_into()?,
                "exclude_apps" => exclude_apps = Some(value.try_into()?),
                "blacklist" => blacklist = Some(value.try_into()?),
                "whitelist" => whitelist = Some(value.try_into()?),
                _ => style.apply(&key, &value)?,
            }
        }
        self.style = style;
        [self.enabled, self.ax_focus, self.suppress_maximized] =
            [enabled, ax_focus, suppress_maximized];
        for (list, change) in [
            &mut self.exclude_apps,
            &mut self.blacklist,
            &mut self.whitelist,
        ]
        .into_iter()
        .zip([exclude_apps, blacklist, whitelist])
        {
            if let Some(change) = change {
                *list = change;
            }
        }
        Ok(())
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
        let Update::Global(startup) = Update::parse(args.iter().map(String::as_str))? else {
            return Err("apply-to requires a running RiftBorders instance".into());
        };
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
                config.apply(toml::from_str(&text)?)?;
            }
            Err(error) if !explicit && error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        config.apply(startup)?;
        Ok(config)
    }
}

#[cfg(test)]
#[test]
fn config_contract() {
    let mut config = Config::default();
    let parse = |text: &str| toml::from_str(text).unwrap();
    config.apply(parse("color = '#ff000080'\nwidth = 4")).unwrap();
    assert_eq!(config.style.paint(true), RenderPaint::Solid(0x80ff0000));
    for color in [
        "gradient(top_left=#112233,bottom_right=#445566)",
        "gradient(bottom_right=#445566,top_left=#112233)",
    ] {
        config.apply(parse(&format!("active_color = '{color}'"))).unwrap();
        assert_eq!(config.style.paint(true), RenderPaint::Gradient {
            left: 0xff112233,
            right: 0xff445566,
            descending: true,
        });
    }
    for text in [
        "width = -1",
        "width = nan",
        "corner_radius = inf",
        "color = '#oops'",
        "color = 'gradient(top_left=#112233,top_right=#445566)'",
        "unknown = 1",
    ] {
        assert!(config.apply(parse(text)).is_err(), "{text}");
    }
}

#[cfg(test)]
#[test]
fn per_window_style_changes_compose_and_inherit_global_updates() {
    let Update::Window(123, mut patch) = Update::parse(["apply-to=123", "width=8"]).unwrap() else {
        panic!("expected window patch");
    };
    let Update::Window(123, color) = Update::parse(["apply-to=123", "color=#ff0000"]).unwrap()
    else {
        panic!("expected window patch");
    };
    let mut global = Config::default();
    let file = "width = 4\norder = 'below'\nhidpi = false";
    global.apply(toml::from_str(file).unwrap()).unwrap();
    patch.extend(color);
    let style = global.style.patched(&patch).unwrap();
    assert_eq!(style.width, 8.);
    assert_eq!(style.paint(true), RenderPaint::Solid(0xffff0000));
    assert!(style.below);
    assert!(!style.hidpi);
}
