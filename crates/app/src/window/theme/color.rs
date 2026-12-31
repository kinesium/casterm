//! Colors as the eye tells them apart (OKLab), in which they are mixed, as a theme's file writes them in CSS, and how well
//! one can be read on another.

use std::str::FromStr;

use gpui_kit::{Hsla, Rgba};
use serde::Deserialize;

/// A color by its lightness, from 0 to 1, by how far it is from gray towards red and towards yellow, and by how much of it
/// there is.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Color {
    pub lightness: f64,
    red: f64,
    yellow: f64,
    pub alpha: f64,
}

/// Red, green and blue as light adds them up, each from 0 to 1 where a screen can show it.
type Light = [f64; 3];

impl Color {
    pub const BLACK: Self = Self::gray(0.0);
    pub const WHITE: Self = Self::gray(1.0);

    pub const fn gray(lightness: f64) -> Self {
        Self { lightness, red: 0.0, yellow: 0.0, alpha: 1.0 }
    }

    /// The color CSS calls `oklch`, whose hue is in degrees.
    pub fn polar(lightness: f64, chroma: f64, hue: f64) -> Self {
        let (sin, cos) = hue.to_radians().sin_cos();
        Self { lightness, red: chroma * cos, yellow: chroma * sin, alpha: 1.0 }
    }

    pub fn of_screen(rgb: [u8; 3]) -> Self {
        Self::of_light(rgb.map(|channel| to_light(f64::from(channel) / 255.0)))
    }

    pub fn of_light([r, g, b]: Light) -> Self {
        let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
        let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
        let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
        Self {
            lightness: 0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
            red: 1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
            yellow: 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
            alpha: 1.0,
        }
    }

    /// The light of it, which has a part outside 0 to 1 for a color no screen shows.
    pub fn light(self) -> Light {
        let Self { lightness, red: a, yellow: b, .. } = self;
        let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
        let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
        let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
        [
            4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
            -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
            -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s,
        ]
    }

    /// How colorful it is, and its hue in radians.
    pub fn chroma_and_hue(self) -> (f64, f64) {
        (self.red.hypot(self.yellow), self.yellow.atan2(self.red))
    }

    /// With this much of it there.
    pub fn at(self, alpha: f64) -> Self {
        Self { alpha, ..self }
    }

    /// With a share of what is there of it.
    pub fn faded(self, share: f64) -> Self {
        self.at(self.alpha * share)
    }

    /// With some of another color in it, as CSS mixes the two in `oklab`.
    pub fn mixed(self, other: Self, share: f64) -> Self {
        let alpha = self.alpha + (other.alpha - self.alpha) * share;
        // Each counts for as much as there is of it.
        let part = if alpha > 0.0 { other.alpha * share / alpha } else { share };
        let mix = |a: f64, b: f64| a + (b - a) * part;
        Self {
            lightness: mix(self.lightness, other.lightness),
            red: mix(self.red, other.red),
            yellow: mix(self.yellow, other.yellow),
            alpha,
        }
    }

    /// Its hue turned by some degrees.
    pub fn turned(self, by: f64) -> Self {
        let (sin, cos) = by.to_radians().sin_cos();
        Self { red: self.red * cos - self.yellow * sin, yellow: self.red * sin + self.yellow * cos, ..self }
    }

    /// What is seen where it lies on something, of which a screen mixes the numbers rather than the light.
    pub fn over(self, ground: Self) -> Self {
        let (own, below) = (self.screen(), ground.screen());
        let mixed = std::array::from_fn(|i| own[i] * self.alpha + below[i] * (1.0 - self.alpha));
        Self::of_light(mixed.map(to_light)).at(ground.alpha + (1.0 - ground.alpha) * self.alpha)
    }

    /// How much this and another color differ in brightness, from 1 to 21, as WCAG has it.
    pub fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn luminance(self) -> f64 {
        let [r, g, b] = self.screen().map(to_light);
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// Red, green and blue as a screen counts them, from 0 to 1.
    pub fn screen(self) -> [f64; 3] {
        self.light().map(to_screen)
    }

    pub fn rgb(self) -> [u8; 3] {
        self.screen().map(byte)
    }

    /// As the kit and CSS read it, with how much of it there is unless that is all.
    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb();
        match byte(self.alpha) {
            255 => format!("#{r:02x}{g:02x}{b:02x}"),
            alpha => format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}"),
        }
    }
}

/// A part of a color from 0 to 1 as one of 256.
pub fn byte(part: f64) -> u8 {
    (part.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A part of a color as a screen counts it, as light.
pub fn to_light(part: f64) -> f64 {
    if part <= 0.040_45 { part / 12.92 } else { ((part + 0.055) / 1.055).powf(2.4) }
}

/// Light as a screen counts it, held within what that can show.
pub fn to_screen(light: f64) -> f64 {
    let light = light.clamp(0.0, 1.0);
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

impl From<Color> for Hsla {
    fn from(color: Color) -> Self {
        let [r, g, b] = color.screen().map(|part| part as f32);
        Rgba { r, g, b, a: color.alpha as f32 }.into()
    }
}

impl TryFrom<String> for Color {
    type Error = String;

    fn try_from(css: String) -> Result<Self, String> {
        css.parse()
    }
}

impl FromStr for Color {
    type Err = String;

    /// Reads a color as CSS writes it: `#1d2132`, `oklch(0.88 0.07 42 / 0.5)`, `rgb(255 255 255 / 0.07)` and the like.
    fn from_str(css: &str) -> Result<Self, String> {
        let css = css.trim();
        let read = || match css.strip_prefix('#') {
            Some(digits) => of_digits(digits),
            None => {
                let (name, parts) = css.strip_suffix(')')?.split_once('(')?;
                of_function(&name.to_ascii_lowercase(), parts)
            }
        };
        read().ok_or_else(|| format!("{css} is no color, as #1d2132 and oklch(0.88 0.07 42) are"))
    }
}

fn of_digits(digits: &str) -> Option<Color> {
    let values: Vec<u8> = digits.chars().map(|digit| digit.to_digit(16).map(|it| it as u8)).collect::<Option<_>>()?;
    let bytes: Vec<u8> = match values.len() {
        3 | 4 => values.iter().map(|digit| digit * 17).collect(),
        6 | 8 => values.chunks(2).map(|pair| pair[0] * 16 + pair[1]).collect(),
        _ => return None,
    };
    let alpha = bytes.get(3).map_or(1.0, |alpha| f64::from(*alpha) / 255.0);
    Some(Color::of_screen([bytes[0], bytes[1], bytes[2]]).at(alpha))
}

/// A number with its unit.
type Part<'a> = (f64, &'a str);

fn of_function(name: &str, parts: &str) -> Option<Color> {
    let parts = parts.replace([',', '/'], " ");
    let parts: Vec<Part> = parts.split_whitespace().map(number).collect::<Option<_>>()?;
    let ([a, b, c], rest) = parts.split_first_chunk::<3>()?;
    let alpha = match rest {
        [] => 1.0,
        [alpha] => share(*alpha, 1.0)?.clamp(0.0, 1.0),
        _ => return None,
    };
    let color = match name {
        "rgb" | "rgba" => {
            let part = |part| Some(to_light((share(part, 255.0)? / 255.0).clamp(0.0, 1.0)));
            Color::of_light([part(*a)?, part(*b)?, part(*c)?])
        }
        "hsl" | "hsla" => of_hsl(degrees(*a)?, share(*b, 100.0)? / 100.0, share(*c, 100.0)? / 100.0),
        "hwb" => of_hwb(degrees(*a)?, share(*b, 100.0)? / 100.0, share(*c, 100.0)? / 100.0),
        "oklab" => Color { lightness: share(*a, 1.0)?, red: share(*b, 0.4)?, yellow: share(*c, 0.4)?, alpha: 1.0 },
        "oklch" => Color::polar(share(*a, 1.0)?, share(*b, 0.4)?, degrees(*c)?),
        "lab" => of_lab(share(*a, 100.0)?, share(*b, 125.0)?, share(*c, 125.0)?),
        "lch" => {
            let (chroma, hue) = (share(*b, 150.0)?, degrees(*c)?.to_radians());
            of_lab(share(*a, 100.0)?, chroma * hue.cos(), chroma * hue.sin())
        }
        _ => return None,
    };
    Some(color.at(alpha))
}

fn number(written: &str) -> Option<Part<'_>> {
    if written == "none" {
        return Some((0.0, ""));
    }
    let end = written.find(|it: char| it == '%' || it.is_ascii_alphabetic()).unwrap_or(written.len());
    Some((written[..end].parse().ok()?, &written[end..]))
}

/// A number, or a percentage of what counts as the whole.
fn share((value, unit): Part, whole: f64) -> Option<f64> {
    match unit {
        "" => Some(value),
        "%" => Some(value / 100.0 * whole),
        _ => None,
    }
}

fn degrees((value, unit): Part) -> Option<f64> {
    let whole = match unit {
        "" | "deg" => 360.0,
        "grad" => 400.0,
        "rad" => std::f64::consts::TAU,
        "turn" => 1.0,
        _ => return None,
    };
    Some(value / whole * 360.0)
}

fn of_hsl(hue: f64, saturation: f64, lightness: f64) -> Color {
    let part = |shift: f64| {
        let at = (shift + hue / 30.0).rem_euclid(12.0);
        lightness - saturation * lightness.min(1.0 - lightness) * (at - 3.0).min(9.0 - at).clamp(-1.0, 1.0)
    };
    Color::of_light([part(0.0), part(8.0), part(4.0)].map(to_light))
}

fn of_hwb(hue: f64, white: f64, black: f64) -> Color {
    let (white, black) =
        if white + black > 1.0 { (white / (white + black), black / (white + black)) } else { (white, black) };
    let full = of_hsl(hue, 1.0, 0.5).screen();
    Color::of_light(full.map(|part| to_light(part * (1.0 - white - black) + white)))
}

/// A color of the older CIELAB, whose white is that of paper rather than of a screen.
fn of_lab(lightness: f64, red: f64, yellow: f64) -> Color {
    let middle = (lightness + 16.0) / 116.0;
    let part = |at: f64| if at > 6.0 / 29.0 { at.powi(3) } else { (at - 4.0 / 29.0) * 3.0 * (6.0_f64 / 29.0).powi(2) };
    let (x, y, z) = (0.964_296 * part(middle + red / 500.0), part(middle), 0.825_105 * part(middle - yellow / 200.0));
    Color::of_light([
        3.134_136 * x - 1.617_386 * y - 0.490_662 * z,
        -0.978_795 * x + 1.916_254 * y + 0.033_443 * z,
        0.071_955 * x - 0.228_977 * y + 1.405_386 * z,
    ])
}

#[cfg(test)]
mod tests {
    use super::Color;

    fn read(css: &str) -> Color {
        css.parse().unwrap()
    }

    #[test]
    fn every_form_of_a_color_is_read() {
        // Each of these is the same orange, as browsers write it.
        let forms = [
            "#ff8a3d",
            "#ff8a3dff",
            "rgb(255 138 61)",
            "rgba(255, 138, 61, 1)",
            "rgb(100% 54.12% 23.92%)",
            "hsl(23.81 100% 61.96%)",
            "hsl(0.06614turn, 100%, 61.96%)",
            "hwb(23.81 23.92% 0%)",
            "oklch(0.7509 0.1674 50.74)",
            "oklab(75.09% 0.106 0.1296)",
            "lab(70 41.59 59.6)",
            "lch(70 72.68 55.09)",
        ];
        for form in forms {
            let (rgb, wanted) = (read(form).rgb(), [255, 138, 61]);
            assert!(rgb.iter().zip(wanted).all(|(got, want)| got.abs_diff(want) <= 1), "{form} is {rgb:?}");
        }
        assert_eq!(read("#fff8").hex(), "#ffffff88");
        assert_eq!(read("rgb(0 0 0 / 30%)").alpha, 0.3);
        assert_eq!(read("oklch(1 0 none / 0.4)").hex(), "#ffffff66");
        for broken in
            ["", "#12", "#12345", "red", "rgb(1 2)", "rgb(1 2 3 4 5)", "oklch(a b c)", "rgb(1 2 3", "hsl(2px 1% 1%)"]
        {
            assert!(broken.parse::<Color>().is_err(), "{broken}");
        }
    }

    #[test]
    fn a_color_is_mixed_as_much_as_there_is_of_it() {
        let clear = Color::BLACK.at(0.0);
        let mixed = Color::WHITE.mixed(clear, 0.3);
        assert!((mixed.lightness - 1.0).abs() < 1e-9 && (mixed.alpha - 0.7).abs() < 1e-9, "{mixed:?}");
        assert_eq!(Color::WHITE.at(0.6).over(Color::BLACK).rgb(), [153; 3]);
        assert!((Color::WHITE.contrast(Color::BLACK) - 21.0).abs() < 0.01);
    }

    #[test]
    fn a_hue_is_turned() {
        let (chroma, hue) = Color::polar(0.7, 0.1, 350.0).turned(30.0).chroma_and_hue();
        assert!((chroma - 0.1).abs() < 1e-9 && (hue.to_degrees() - 20.0).abs() < 1e-9);
    }
}
