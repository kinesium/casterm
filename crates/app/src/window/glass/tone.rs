//! What a theme makes of the light behind its glass. The light keeps its order, bright over dark, within a band in which
//! the theme's words can be read over anything, black or white. What has a color keeps it, and what has none takes the
//! theme's. It is Booster's (`internal/glass/tone.go`), so that a theme looks the same in both.

use crate::window::theme::{Color, Mode};

/// How much shows through unless the user says so, from 0 to 1.
pub const STANDARD: f64 = 0.5;

/// What the glass can be, in OKLab.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
    /// Its lightness over black, and over white. `bend` lifts what lies between them: most desktops are dark, and their
    /// parts would lie close together.
    from: f64,
    to: f64,
    bend: f64,
    /// The most color what lies behind gives it: a bright glass looks like neon with half of a dark one's.
    chroma: f64,
    /// How much it has of the theme's, and how much of that a full color behind keeps away.
    tint: f64,
    spared: f64,
}

/// The bands for how much shows through: nothing, the standard, and the most.
const DARK: [Band; 3] = [
    Band { from: 0.21, to: 0.21, bend: 1.0, chroma: 0.0, tint: 1.0, spared: 0.0 },
    Band { from: 0.17, to: 0.385, bend: 1.0, chroma: 0.16, tint: 1.0, spared: 0.85 },
    // A dark window behind stays about as dark as it is.
    Band { from: 0.04, to: 0.52, bend: 2.0, chroma: 0.2, tint: 0.5, spared: 0.85 },
];
const LIGHT: [Band; 3] = [
    Band { from: 0.92, to: 0.92, bend: 1.0, chroma: 0.0, tint: 1.0, spared: 0.0 },
    Band { from: 0.84, to: 0.975, bend: 1.0, chroma: 0.06, tint: 1.0, spared: 0.85 },
    Band { from: 0.74, to: 0.985, bend: 1.0, chroma: 0.1, tint: 0.5, spared: 0.85 },
];

impl Band {
    /// The band for how much shows through, between two of the three.
    fn at(mode: Mode, through: f64) -> Self {
        let bands = if mode == Mode::Light { LIGHT } else { DARK };
        let part = through.clamp(0.0, 1.0) / STANDARD;
        let first = (part as usize).min(1);
        let (a, b, share) = (bands[first], bands[first + 1], part - first as f64);
        let mix = |a: f64, b: f64| a + (b - a) * share;
        Self {
            from: mix(a.from, b.from),
            to: mix(a.to, b.to),
            bend: mix(a.bend, b.bend),
            chroma: mix(a.chroma, b.chroma),
            tint: mix(a.tint, b.tint),
            spared: mix(a.spared, b.spared),
        }
    }
}

/// The chroma of a clear sky, which gives the glass three quarters of its most: a pale color behind gets stronger, as in
/// light that comes through a pane.
const PALE: f64 = 0.107;

pub struct Tone {
    is_bright: bool,
    band: Band,
    /// The theme's color without its lightness, as strong as the glass has it.
    tint: (f64, f64),
}

impl Tone {
    /// The tint's alpha is how much of its color the glass has where nothing behind has one.
    pub fn new(mode: Mode, tint: Color, through: f64) -> Self {
        let band = Band::at(mode, through);
        // As a screen has it, which cannot show every color a theme may name.
        let (chroma, hue) = Color::of_screen(tint.rgb()).chroma_and_hue();
        let chroma = chroma * tint.alpha * band.tint;
        Self { is_bright: mode == Mode::Light, band, tint: (chroma * hue.cos(), chroma * hue.sin()) }
    }

    /// What a color behind the glass becomes.
    pub fn of(&self, behind: Color) -> Color {
        let Band { from, to, bend, .. } = self.band;
        let (chroma, mut hue) = behind.chroma_and_hue();
        // None for a gray, and all for as much color as the glass takes.
        let mut full = (chroma / PALE).tanh();
        let lightness = if self.is_bright {
            to - (to - from) * bent(1.0 - behind.lightness, bend)
        } else {
            (hue, full) = kept_clean(hue, full);
            from + (to - from) * bent(behind.lightness, bend)
        };
        let tint = 1.0 - self.band.spared * full;
        let (red, yellow) = (
            self.band.chroma * full * hue.cos() + self.tint.0 * tint,
            self.band.chroma * full * hue.sin() + self.tint.1 * tint,
        );
        let (chroma, hue) = (red.hypot(yellow), yellow.atan2(red).to_degrees());
        // A dark color can hold less chroma than a screen shows.
        let mut share = 1.0;
        loop {
            let held = Color::polar(lightness, chroma * share, hue);
            if share < 0.02 || held.light().iter().all(|part| (-0.0005..=1.0005).contains(part)) {
                return held;
            }
            share *= 0.94;
        }
    }

    /// The tone as one color to see through, for what the system draws behind the window: black and white there become what
    /// [`Self::of`] makes of them, or lie between the two.
    pub fn over(&self) -> Color {
        let (black, white) = (self.of(Color::BLACK), self.of(Color::WHITE));
        let gray = |color: Color| {
            let [r, g, b] = color.light();
            Color::of_light([0.2126 * r + 0.7152 * g + 0.0722 * b; 3]).screen()[0]
        };
        // Where a word can be read the least.
        let (hardest, behind) = if self.is_bright { (black, 0.0) } else { (white, 1.0) };
        let hardest = hardest.screen();
        // No part of the color can be below 0 or above 1.
        let shows = hardest.iter().fold((gray(white) - gray(black)).max(0.0), |shows, part| {
            shows.min(if self.is_bright { 1.0 - part } else { *part })
        });
        let laid = hardest.map(|part| ((part - behind * shows) / (1.0 - shows)).clamp(0.0, 1.0));
        Color::of_light(laid.map(crate::window::theme::to_light)).at(1.0 - shows)
    }
}

/// Keeps a warm color clean in the dark, where yellow would look olive and red brown: it turns towards red and gets paler.
fn kept_clean(hue: f64, full: f64) -> (f64, f64) {
    let near = |middle: f64, width: f64| {
        let away = (hue.to_degrees() - middle + 180.0).rem_euclid(360.0) - 180.0;
        (-(away / width).powi(2)).exp()
    };
    let turned = 42.0 * near(100.0, 28.0) + 10.0 * near(28.0, 22.0);
    (hue - turned.to_radians(), full * (1.0 - 0.3 * near(40.0, 45.0)))
}

/// Lifts a share from 0 to 1 and leaves its two ends.
fn bent(share: f64, bend: f64) -> f64 {
    (1.0 - (-bend * share.clamp(0.0, 1.0)).exp()) / (1.0 - (-bend).exp())
}

#[cfg(test)]
mod tests {
    use super::{Color, Mode, STANDARD, Tone};
    use crate::window::theme::Themes;

    fn deep_water(through: f64) -> Tone {
        Tone::new(Mode::Dark, Color::of_screen([0, 38, 68]).at(0.5), through)
    }

    #[test]
    fn each_theme_has_the_tone_booster_gives_it() {
        // As `glass.Tone.Over` answers for the same themes there.
        let known = [
            ("deep-water", 0.5, [1, 21, 44], 0.796),
            ("plum", 0.5, [31, 9, 45], 0.796),
            ("frost", 0.5, [243, 245, 247], 0.827),
            ("ember", 0.0, [37, 19, 15], 1.0),
            ("ember", 0.25, [37, 16, 11], 0.902),
            ("ember", 0.5, [39, 12, 6], 0.796),
            ("ember", 0.75, [30, 6, 0], 0.698),
            ("ember", 1.0, [24, 5, 0], 0.612),
        ];
        let themes = Themes::read(std::path::Path::new("/nowhere"));
        for (id, through, rgb, alpha) in known {
            let theme = themes.find(id).unwrap();
            let over = Tone::new(theme.mode, theme.glass.tint, through).over();
            let near = over.rgb().iter().zip(rgb).all(|(got, want): (&u8, u8)| got.abs_diff(want) <= 1);
            assert!(
                near && (over.alpha - alpha).abs() < 0.006,
                "{id} at {through} is {:?} of {:.3}",
                over.rgb(),
                over.alpha
            );
        }
    }

    #[test]
    fn dark_stays_darker_and_a_color_stays_that_color() {
        for through in [0.1, STANDARD, 1.0] {
            let tone = deep_water(through);
            let grays: Vec<f64> = (0..=20).map(|step| tone.of(Color::gray(f64::from(step) / 20.0)).lightness).collect();
            assert!(grays.is_sorted(), "{grays:?}");
        }
        let hue = |color: Color| color.chroma_and_hue().1.to_degrees();
        for color in
            [[230, 50, 40], [20, 160, 90], [30, 100, 240], [130, 60, 230], [250, 130, 30]].map(Color::of_screen)
        {
            let away = (hue(deep_water(STANDARD).of(color)) - hue(color) + 180.0).rem_euclid(360.0) - 180.0;
            assert!(away.abs() < 25.0, "{color:?} is turned by {away}");
        }
    }

    #[test]
    fn nothing_shows_through_what_is_solid_and_each_step_is_a_small_one() {
        let apart =
            |through| deep_water(through).of(Color::WHITE).lightness - deep_water(through).of(Color::BLACK).lightness;
        assert!(apart(0.0).abs() < 1e-9);
        assert_eq!(deep_water(0.0).over().alpha, 1.0);
        for step in 1..=100 {
            let (last, now) = (apart(f64::from(step - 1) / 100.0), apart(f64::from(step) / 100.0));
            assert!(now >= last && now <= last + 0.012, "at {step} it is {now:.3} after {last:.3}");
        }
    }
}
