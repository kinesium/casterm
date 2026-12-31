//! Embers under the glass: a bed of them glows at the foot of the window, each part of it in its own time, and sparks rise
//! from it, sway in the hot air and go out. All of it is layers that the system moves on its own, slowly enough to need few
//! pictures a second, which its own particles would take at every refresh of the screen.

use std::f64::consts::TAU;

use objc2::rc::Retained;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::CGMutablePath;
use objc2_foundation::{NSArray, NSNumber, NSString, ns_string};
use objc2_quartz_core::{
    CAAutoresizingMask, CABasicAnimation, CAGradientLayer, CAKeyframeAnimation, CALayer, CAMediaTiming,
    CAMediaTimingFunction, CAReplicatorLayer, CATransform3D, kCAGradientLayerRadial,
    kCAMediaTimingFunctionEaseInEaseOut,
};

use super::system::{forever, paint, picture_of, show};
use crate::window::theme::Color;

/// The stretch of embers from which a group of sparks rises. The next one has the same, but at another time.
struct Group {
    wide: f64,
    sparks: usize,
    /// How large its sparks are, how high they climb, and how long that takes them.
    size: (f64, f64),
    climbs: (f64, f64),
    takes: (f64, f64),
    /// How bright they are at most.
    bright: f64,
    /// How much later each stretch is than the one before it.
    apart: f64,
}

/// Those far behind the glass, and those near to it.
const GROUPS: [Group; 2] = [
    Group {
        wide: 520.0,
        sparks: 14,
        size: (8.0, 14.0),
        climbs: (260.0, 820.0),
        takes: (15.0, 26.0),
        bright: 0.75,
        apart: 6.1,
    },
    Group {
        wide: 680.0,
        sparks: 8,
        size: (16.0, 30.0),
        climbs: (420.0, 1100.0),
        takes: (12.0, 21.0),
        bright: 1.0,
        apart: 4.3,
    },
];
/// Enough stretches for any screen.
const STRETCHES: isize = 10;
/// How high the glow of the bed reaches.
const BED: f64 = 340.0;
/// How many pixels the picture of a spark has on each side.
const PICTURE: usize = 48;

/// Lights embers in the color of a theme's warm light, for a window of some size.
pub fn kindled(color: Color, window: CGSize, moves: bool) -> Retained<CALayer> {
    let all = CALayer::new();
    all.setFrame(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: window });
    all.setAutoresizingMask(CAAutoresizingMask::LayerWidthSizable | CAAutoresizingMask::LayerHeightSizable);
    let color = color.at(1.0);
    for (place, reach, share, breath) in [(0.18, 0.5, 0.4, 7.0), (0.62, 0.42, 0.28, 9.4), (0.96, 0.38, 0.4, 11.8)] {
        all.addSublayer(&glow(color, window, (place, reach), share, moves.then_some(breath)));
    }
    let picture = picture_of(&spark(color), PICTURE, true);
    if let Some(picture) = picture.filter(|_| moves) {
        // Always the same ones, which nobody can tell.
        let mut chance = fastrand::Rng::with_seed(7);
        for group in &GROUPS {
            let stretch = CALayer::new();
            for _ in 0..group.sparks {
                let one = risen(group, &mut chance);
                show(&one, &picture);
                stretch.addSublayer(&one);
            }
            let stretches = CAReplicatorLayer::new();
            stretches.setInstanceCount(STRETCHES);
            stretches.setInstanceTransform(CATransform3D::new_translation(group.wide, 0.0, 0.0));
            stretches.setInstanceDelay(group.apart);
            stretches.addSublayer(&stretch);
            all.addSublayer(&stretches);
        }
    }
    all
}

/// A part of the bed, `at` a share of the window's width and as far as it reaches, which breathes in some seconds.
fn glow(
    color: Color,
    window: CGSize,
    (at, reach): (f64, f64),
    share: f64,
    breath: Option<f64>,
) -> Retained<CAGradientLayer> {
    let glow = CAGradientLayer::new();
    glow.setFrame(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: window.width, height: BED } });
    glow.setAutoresizingMask(CAAutoresizingMask::LayerWidthSizable | CAAutoresizingMask::LayerMaxYMargin);
    // SAFETY: The constant is one of Core Animation's own.
    glow.setType(unsafe { kCAGradientLayerRadial });
    glow.setStartPoint(CGPoint { x: at, y: -0.12 });
    glow.setEndPoint(CGPoint { x: at + reach, y: 0.92 });
    paint(&glow, &[color.at(share), color.at(share * 0.34), color.at(0.0)]);
    if let Some(breath) = breath {
        let animation = CABasicAnimation::animationWithKeyPath(Some(ns_string!("opacity")));
        // SAFETY: How much of a layer there is, is a number.
        unsafe {
            animation.setFromValue(Some(&NSNumber::new_f64(1.0)));
            animation.setToValue(Some(&NSNumber::new_f64(0.45)));
        }
        forever(&animation, breath / 2.0);
        animation.setAutoreverses(true);
        // SAFETY: The constant is one of Core Animation's own.
        let slowly = unsafe { kCAMediaTimingFunctionEaseInEaseOut };
        animation.setTimingFunction(Some(&CAMediaTimingFunction::functionWithName(slowly)));
        glow.addAnimation_forKey(&animation, Some(ns_string!("breath")));
    }
    glow
}

/// A spark on its way up, which it goes again and again.
fn risen(group: &Group, chance: &mut fastrand::Rng) -> Retained<CALayer> {
    let mut between = |(least, most): (f64, f64)| least + (most - least) * chance.f64();
    let (size, climbs, takes) = (between(group.size), between(group.climbs), between(group.takes));
    let (from, after, bright) =
        (between((0.0, group.wide)), between((0.0, takes)), group.bright * between((0.55, 1.0)));
    let (sway, phase, drift) = (between((10.0, 34.0)), between((0.0, TAU)), between((-60.0, 90.0)));
    let one = CALayer::new();
    one.setBounds(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: size, height: size } });
    one.setPosition(CGPoint { x: from, y: -2.0 * size });
    one.setOpacity(0.0);

    // It is slowed by nothing but the air, so it goes evenly, and the air sways it more as it cools.
    const STEPS: usize = 48;
    let path = CGMutablePath::new();
    for step in 0..=STEPS {
        let share = step as f64 / STEPS as f64;
        let swayed =
            sway * share.sqrt() * ((share * 2.3 * TAU + phase).sin() - 0.4 * (share * 5.1 * TAU + 2.0 * phase).sin());
        let (x, y) = (from + swayed + drift * share, climbs * share.powf(0.92) - 2.0 * size);
        // SAFETY: Without a transform there is nothing to point at.
        unsafe {
            if step == 0 {
                CGMutablePath::move_to_point(Some(&path), std::ptr::null(), x, y);
            } else {
                CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), x, y);
            }
        }
    }
    let way = CAKeyframeAnimation::animationWithKeyPath(Some(ns_string!("position")));
    way.setPath(Some(&path));
    // It flickers as it goes, and is gone before the end of its way.
    let flicker: Vec<f64> = (0..=24)
        .map(|step| {
            let share = f64::from(step) / 24.0;
            let comes = (share / 0.08).min(1.0);
            let goes = (1.0 - share).powf(0.8);
            bright * comes * goes * (0.72 + 0.28 * (share * 9.0 * TAU + 3.0 * phase).sin())
        })
        .collect();
    let shrinks: Vec<f64> = (0..=6).map(|step| 1.0 - 0.09 * f64::from(step)).collect();
    let numbers = [("opacity", flicker), ("transform.scale", shrinks)].map(|(key, values)| {
        let animation = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str(key)));
        let values: Vec<_> = values.into_iter().map(NSNumber::new_f64).collect();
        let values = NSArray::from_retained_slice(&values);
        // SAFETY: Both keys take numbers.
        unsafe { animation.setValues(Some(values.cast_unchecked())) };
        (key, animation)
    });
    for (key, animation) in [("way", way)].into_iter().chain(numbers) {
        forever(&animation, takes);
        // So that some are on their way from the first moment on.
        animation.setTimeOffset(after);
        one.addAnimation_forKey(&animation, Some(&NSString::from_str(key)));
    }
    one
}

/// The picture of a spark: gold and nearly white in the middle, and in the color of the embers around that.
fn spark(color: Color) -> Vec<u8> {
    let middle = (PICTURE as f64 - 1.0) / 2.0;
    let hot = color.turned(28.0).mixed(Color::WHITE, 0.55);
    let pixels = (0..PICTURE * PICTURE).flat_map(|at| {
        let away = ((at % PICTURE) as f64 - middle).hypot((at / PICTURE) as f64 - middle) / middle;
        let (core, halo) = ((-(away / 0.2).powi(2)).exp(), (-(away / 0.44).powi(2)).exp() * (1.0 - away).max(0.0));
        let alpha = (core + 0.55 * halo).min(1.0);
        let [r, g, b] = color.mixed(hot, core).screen();
        [r * alpha, g * alpha, b * alpha, alpha].map(crate::window::theme::byte)
    });
    pixels.collect()
}
