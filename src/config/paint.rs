use crate::Result;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Solid(u32),
    Glow(u32),
    Accent,
    Appearance {
        light: u32,
        dark: u32,
    },
    Gradient {
        left: u32,
        right: u32,
        descending: bool,
    },
}

impl Default for Paint {
    fn default() -> Self { Self::Solid(0) }
}

impl Paint {
    pub fn padding(self) -> f64 {
        if matches!(self, Self::Glow(_)) {
            24.
        } else {
            0.
        }
    }

    pub fn visible(self) -> bool {
        match self {
            Self::Solid(c) | Self::Glow(c) => c >> 24 != 0,
            Self::Accent => true,
            Self::Appearance { light, dark } | Self::Gradient { left: light, right: dark, .. } => {
                (light | dark) >> 24 != 0
            }
        }
    }

    pub fn resolved(self) -> Self {
        match self {
            Self::Accent => Self::Solid(crate::skylight::system::colors().0),
            Self::Appearance { light, dark } => {
                Self::Solid(if crate::skylight::system::colors().1 {
                    dark
                } else {
                    light
                })
            }
            paint => paint,
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self> {
        let args = |prefix: &str| value.strip_prefix(prefix).and_then(|s| s.strip_suffix(')'));
        if value == "accent" {
            return Ok(Self::Accent);
        }
        if let Some(color) = args("glow(") {
            return Ok(Self::Glow(argb(color)?));
        }
        if let Some(colors) = args("appearance(") {
            let (light, dark) = colors.split_once(',').ok_or("appearance requires two colors")?;
            return Ok(Self::Appearance {
                light: argb(light.trim())?,
                dark: argb(dark.trim())?,
            });
        }
        if let Some(stops) = args("gradient(") {
            let mut left = None;
            let mut right = None;
            for stop in stops.split(',') {
                let (corner, color) = stop.trim().split_once('=').ok_or("invalid gradient stop")?;
                let color = argb(color.trim())?;
                let (slot, descending) = match corner.trim() {
                    "top_left" => (&mut left, true),
                    "bottom_left" => (&mut left, false),
                    "bottom_right" => (&mut right, true),
                    "top_right" => (&mut right, false),
                    _ => return Err("invalid gradient corner".into()),
                };
                if slot.replace((color, descending)).is_some() {
                    return Err("duplicate gradient side".into());
                }
            }
            if let (Some((left, descending)), Some((right, other))) = (left, right)
                && descending == other
            {
                return Ok(Self::Gradient { left, right, descending });
            }
            return Err("gradient needs opposite corners".into());
        }
        Ok(Self::Solid(argb(value)?))
    }
}

impl<'de> serde::Deserialize<'de> for Paint {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let value = <String as serde::Deserialize>::deserialize(d)?;
        Self::parse(&value).map_err(serde::de::Error::custom)
    }
}

pub(super) fn solid<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u32, D::Error> {
    let value = <String as serde::Deserialize>::deserialize(d)?;
    argb(&value).map_err(serde::de::Error::custom)
}

pub(super) fn argb(value: &str) -> Result<u32> {
    if let Some(rgb) = value.strip_prefix('#') {
        if !matches!(rgb.len(), 6 | 8) || !rgb.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("expected #RRGGBB or #RRGGBBAA".into());
        }
        let value = u32::from_str_radix(rgb, 16)?;
        return Ok(if rgb.len() == 6 {
            value | 0xff000000
        } else {
            value.rotate_right(8)
        });
    }
    let digits = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
        .filter(|s| (1..=8).contains(&s.len()) && s.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or("expected 0xAARRGGBB")?;
    Ok(u32::from_str_radix(digits, 16)?)
}
