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
    fn default() -> Self {
        Self::Solid(0)
    }
}

impl Paint {
    pub fn visible(self) -> bool {
        match self {
            Self::Solid(c) | Self::Glow(c) => c >> 24 != 0,
            Self::Accent => true,
            Self::Appearance { light, dark } => (light | dark) >> 24 != 0,
            Self::Gradient { left, right, .. } => (left | right) >> 24 != 0,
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
        if value == "accent" {
            return Ok(Self::Accent);
        }
        if let Some(colors) = value
            .strip_prefix("appearance(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let (light, dark) = colors
                .split_once(',')
                .ok_or("appearance requires light and dark colors")?;
            return Ok(Self::Appearance {
                light: argb(light.trim())?,
                dark: argb(dark.trim())?,
            });
        }
        if let Some(color) = value
            .strip_prefix("glow(")
            .and_then(|s| s.strip_suffix(')'))
        {
            return Ok(Self::Glow(argb(color)?));
        }
        if let Some(stops) = value
            .strip_prefix("gradient(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let mut left = None;
            let mut right = None;
            for stop in stops.split(',') {
                let (corner, color) = stop.trim().split_once('=').ok_or("invalid gradient stop")?;
                let color = argb(color.trim())?;
                match corner.trim() {
                    "top_left" if left.is_none() => left = Some((color, true)),
                    "bottom_left" if left.is_none() => left = Some((color, false)),
                    "bottom_right" if right.is_none() => right = Some((color, true)),
                    "top_right" if right.is_none() => right = Some((color, false)),
                    _ => return Err("invalid gradient corner".into()),
                }
            }
            if let (Some((left, descending)), Some((right, other))) = (left, right)
                && descending == other
            {
                return Ok(Self::Gradient {
                    left,
                    right,
                    descending,
                });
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
