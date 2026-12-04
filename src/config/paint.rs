use crate::Result;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Paint {
    Fixed(RenderPaint),
    Accent,
    Appearance { light: u32, dark: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderPaint {
    Solid(u32),
    Glow(u32),
    Gradient {
        left: u32,
        right: u32,
        descending: bool,
    },
}

impl RenderPaint {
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
            Self::Gradient { left, right, .. } => (left | right) >> 24 != 0,
        }
    }

    pub fn mask_color(self) -> u32 {
        match self {
            Self::Solid(color) | Self::Glow(color) => color,
            Self::Gradient { .. } => u32::MAX,
        }
    }
}

impl Paint {
    pub fn resolve(self) -> RenderPaint {
        match self {
            Self::Accent => RenderPaint::Solid(crate::skylight::system::appearance().accent),
            Self::Appearance { light, dark } => {
                RenderPaint::Solid(if crate::skylight::system::appearance().dark {
                    dark
                } else {
                    light
                })
            }
            Self::Fixed(paint) => paint,
        }
    }

    pub(super) fn parse(value: &str) -> Result<Self> {
        use RenderPaint::*;
        let call = value.strip_suffix(')').and_then(|value| value.split_once('('));
        Ok(match call {
            Some(("glow", color)) => Self::Fixed(Glow(argb(color)?)),
            Some(("appearance", colors)) => {
                let (light, dark) =
                    colors.split_once(',').ok_or("appearance requires two colors")?;
                Self::Appearance {
                    light: argb(light.trim())?,
                    dark: argb(dark.trim())?,
                }
            }
            Some(("gradient", stops)) => {
                let (a, b) = stops.split_once(',').ok_or("gradient needs two stops")?;
                let mut stops = [gradient_stop(a)?, gradient_stop(b)?];
                stops.sort_unstable_by_key(|(corner, _)| *corner);
                let [(first, first_color), (second, second_color)] = stops;
                let (left, right, descending) = match (first, second) {
                    ("bottom_right", "top_left") => (second_color, first_color, true),
                    ("bottom_left", "top_right") => (first_color, second_color, false),
                    _ => return Err("gradient needs opposite corners".into()),
                };
                Self::Fixed(Gradient { left, right, descending })
            }
            _ if value == "accent" => Self::Accent,
            _ => Self::Fixed(Solid(argb(value)?)),
        })
    }
}

fn gradient_stop(stop: &str) -> Result<(&str, u32)> {
    let (corner, color) = stop.split_once('=').ok_or("invalid gradient stop")?;
    Ok((corner.trim(), argb(color.trim())?))
}

pub(super) fn argb(value: &str) -> Result<u32> {
    let (digits, rgb) = if let Some(rgb) = value.strip_prefix('#') {
        if !matches!(rgb.len(), 6 | 8) {
            return Err("expected #RRGGBB or #RRGGBBAA".into());
        }
        (rgb, true)
    } else {
        let digits = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))
            .filter(|digits| (1..=8).contains(&digits.len()))
            .ok_or("expected 0xAARRGGBB")?;
        (digits, false)
    };
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("expected hexadecimal color".into());
    }
    let color = u32::from_str_radix(digits, 16)?;
    Ok(match (rgb, digits.len()) {
        (true, 6) => color | 0xff000000,
        (true, _) => color.rotate_right(8),
        _ => color,
    })
}
