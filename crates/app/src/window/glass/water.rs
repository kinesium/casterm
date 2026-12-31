//! The surface of water, or of hot air over embers, that lies on the glass: how it bends what is behind, and where it
//! gathers the light. Two that drift over each other look like one that lives. The water is Booster's
//! (`internal/glass/water.go`).

use std::f64::consts::TAU;
use std::sync::OnceLock;

/// One wave: how often it goes over a tile in each direction, and its height.
struct Wave {
    across: f64,
    down: f64,
    height: f64,
}

const fn wave(across: i8, down: i8, height: f64) -> Wave {
    Wave { across: across as f64, down: down as f64, height }
}

/// What lies on the glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Water,
    /// Air that shimmers as it rises: its waves stand upright.
    Heat,
}

/// How many different layers of each there are.
pub const LAYERS: usize = 2;

const WATER: [&[Wave]; LAYERS] = [
    &[
        wave(1, 1, 1.0),
        wave(-1, 2, 0.9),
        wave(2, -1, 0.8),
        wave(3, 2, 0.5),
        wave(-3, 3, 0.4),
        wave(1, 5, 0.3),
        wave(6, -2, 0.2),
        wave(-4, 6, 0.16),
    ],
    &[
        wave(1, -1, 1.0),
        wave(2, 1, 0.9),
        wave(-1, -2, 0.8),
        wave(-2, 3, 0.5),
        wave(4, 2, 0.4),
        wave(5, -1, 0.3),
        wave(2, 6, 0.2),
        wave(-6, -4, 0.16),
    ],
];
const HEAT: [&[Wave]; LAYERS] = [
    &[wave(1, 1, 1.0), wave(-2, 1, 0.9), wave(3, -1, 0.6), wave(-1, 2, 0.6), wave(4, 1, 0.25), wave(-5, 2, 0.12)],
    &[wave(-1, 1, 1.0), wave(2, 1, 0.8), wave(-3, 1, 0.6), wave(1, -2, 0.6), wave(-4, 1, 0.25), wave(5, 1, 0.12)],
];

/// What the glass does to what lies behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sea {
    /// The radius of the blur, and how far the surface moves a point, from one side to the other, both in points.
    pub blur: f64,
    pub bend: f64,
    /// How much the light that the surface gathers shows, from 0 to 1.
    pub light: f64,
}

impl Sea {
    /// Takes the two settings of the glass, each from 0 to 100, in steps that look alike. The eye sees a blur by its share:
    /// from 5 to 10 is a large step, from 60 to 65 is none. A soft picture hides a small bend, so the bend grows with the
    /// blur.
    pub fn of(blur: f64, refraction: f64) -> Self {
        let (blur, refraction) = (blur.clamp(0.0, 100.0) / 100.0, refraction.clamp(0.0, 100.0) / 100.0);
        let radius = 100.0 * blur * blur;
        Self { blur: radius, bend: refraction * (120.0 + 6.0 * radius), light: refraction }
    }
}

/// A layer of a surface as pictures of a tile, which repeats without a seam: four bytes for each point.
pub struct Pictures {
    /// How it bends the light: red is how far a point behind it moves across, and green how far down, with the middle as no
    /// move. Blue is full, so nothing shows unbent.
    pub bends: Vec<u8>,
    /// Where it gathers the light and where it takes it away, as grays around the middle one, which changes nothing.
    pub gathers: Vec<u8>,
}

/// How large the picture of a tile is, in pixels.
pub const PICTURE: usize = 512;

impl Surface {
    /// The pictures of its layers, which are made once for all windows.
    pub fn all_pictures(self) -> &'static [Pictures] {
        static MADE: [OnceLock<Vec<Pictures>>; 2] = [const { OnceLock::new() }; 2];
        MADE[self as usize].get_or_init(|| {
            std::thread::scope(|scope| {
                let made = (0..LAYERS).map(|layer| scope.spawn(move || self.pictures(layer, PICTURE)));
                made.collect::<Vec<_>>().into_iter().filter_map(|it| it.join().ok()).collect()
            })
        })
    }

    pub fn pictures(self, layer: usize, size: usize) -> Pictures {
        let slopes = self.slopes(layer, size);
        let part = |slope: f64| (127.5 + 127.0 * slope).round() as u8;
        let bends = slopes.iter().flat_map(|[across, down]| [part(*across), part(*down), 255, 255]).collect();
        // Water draws the light together in lines, and air only softly.
        let (depth, soft, strong) = if self == Self::Water { (17.0, 3, 2.5) } else { (30.0, 14, 2.0) };
        let grays = gathered(&slopes, size, size as f64 / depth, soft).into_iter().map(|light| {
            let light = light.powf(strong);
            (255.0 * light / (1.0 + light)).round() as u8
        });
        Pictures { bends, gathers: grays.flat_map(|gray| [gray, gray, gray, 255]).collect() }
    }

    /// How steep the surface is at each point of its tile, across and down, from -1 to 1.
    fn slopes(self, layer: usize, size: usize) -> Vec<[f64; 2]> {
        let (waves, kind) = (if self == Self::Water { WATER } else { HEAT }[layer], layer as f64);
        let slope_at = |at: usize| {
            let (across, down) = (TAU * (at % size) as f64 / size as f64, TAU * (at / size) as f64 / size as f64);
            let (across, down) = (across + 0.25 * (down + kind).sin(), down + 0.25 * (across + 2.0 * kind).sin());
            waves.iter().enumerate().fold([0.0, 0.0], |[x, y], (index, wave)| {
                let phase = wave.across * across + wave.down * down + 2.1 * index as f64;
                let slope = wave.height * (phase.cos() + 0.35 * (2.0 * phase).cos()) / wave.across.hypot(wave.down);
                [x + slope * wave.across, y + slope * wave.down]
            })
        };
        let slopes: Vec<[f64; 2]> = (0..size * size).map(slope_at).collect();
        let most = slopes.iter().flatten().fold(0.0, |most: f64, slope| most.max(slope.abs()));
        slopes.into_iter().map(|slope| slope.map(|part| part / most)).collect()
    }
}

/// How much light falls on each point, `depth` below the surface: rays fall evenly on the tile, and each lands where the
/// slope under it sends it. Then it is softened some times.
fn gathered(slopes: &[[f64; 2]], size: usize, depth: f64, softened: usize) -> Vec<f64> {
    /// On each side of a point.
    const RAYS: usize = 3;
    let wrap = |at: usize| at % size;
    let mut light = vec![0.0; size * size];
    for (at, here) in slopes.iter().enumerate() {
        let (x, y) = (at % size, at / size);
        let (across, down) = (slopes[y * size + wrap(x + 1)], slopes[wrap(y + 1) * size + x]);
        for ray in 0..RAYS * RAYS {
            let (dx, dy) = ((ray % RAYS) as f64 / RAYS as f64, (ray / RAYS) as f64 / RAYS as f64);
            let lands = |from: usize, part: usize, d: f64| {
                let slope = here[part] + dx * (across[part] - here[part]) + dy * (down[part] - here[part]);
                from as f64 + d + depth * slope + size as f64
            };
            let (left, top) = (lands(x, 0, dx), lands(y, 1, dy));
            for corner in 0..4 {
                let (right, below) = (corner % 2, corner / 2);
                let share = (1.0 - right as f64 - left.fract()).abs() * (1.0 - below as f64 - top.fract()).abs();
                let place = wrap(top as usize + below) * size + wrap(left as usize + right);
                light[place] += share / (RAYS * RAYS) as f64;
            }
        }
    }
    for _ in 0..softened {
        let near = |at: usize| {
            let (x, y) = (at % size, at / size);
            let points = (0..9).map(|near| wrap(y + size + near / 3 - 1) * size + wrap(x + size + near % 3 - 1));
            points.map(|point| light[point]).sum::<f64>() / 9.0
        };
        light = (0..size * size).map(near).collect();
    }
    light
}

#[cfg(test)]
mod tests {
    use super::{LAYERS, Sea, Surface};

    #[test]
    fn the_settings_mean_what_they_do_in_booster() {
        assert_eq!(Sea::of(65.0, 50.0), Sea { blur: 42.25, bend: 186.75, light: 0.5 });
        assert_eq!(Sea::of(0.0, 0.0), Sea { blur: 0.0, bend: 0.0, light: 0.0 });
    }

    #[test]
    fn a_tile_goes_on_in_the_next_one() {
        const SIZE: usize = 64;
        for (surface, layer) in
            [Surface::Water, Surface::Heat].into_iter().flat_map(|it| (0..LAYERS).map(move |at| (it, at)))
        {
            let pictures = surface.pictures(layer, SIZE);
            let (bends, gathers) = (&pictures.bends, &pictures.gathers);
            assert_eq!((bends.len(), gathers.len()), (SIZE * SIZE * 4, SIZE * SIZE * 4));
            // From the last point of a row to the first of the next tile is as small a step as any within.
            let step = |a: usize, b: usize| bends[a * 4].abs_diff(bends[b * 4]);
            let within = (0..SIZE * SIZE).filter(|at| at % SIZE > 0).map(|at| step(at, at - 1)).max().unwrap();
            let seam = (0..SIZE).map(|y| step(y * SIZE, y * SIZE + SIZE - 1)).max().unwrap();
            assert!(seam <= within, "{surface:?} {layer}: {seam} at the seam, {within} within");
            // As much light is taken away as is gathered, so that the glass is as bright as without it.
            let mean = gathers.iter().step_by(4).map(|gray| f64::from(*gray)).sum::<f64>() / (SIZE * SIZE) as f64;
            assert!((100.0..156.0).contains(&mean), "{surface:?} {layer}: {mean}");
        }
    }
}
