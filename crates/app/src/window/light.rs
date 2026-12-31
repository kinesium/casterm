//! What shines, and how things lie on what is under them. Light says something: a thin rim of it is around where the user
//! is and around what they opened, and it has the color of what goes on. How strong each is was tried by eye.

use casterm_proto::AgentState;
use gpui_kit::*;

use super::agents;
use super::theme::{ActiveTones, Color, Ground, Inks, Plate, Tones};

/// How much of a pane shows that the user is not in.
pub const IN_SHADE: f32 = 0.74;

/// A light all around something, in that thing's shape. GPUI's blur is a standard deviation, half of what CSS calls blur.
pub fn glow(color: Hsla, blur: f32, spread: f32) -> BoxShadow {
    BoxShadow::new(px(0.0), px(0.0), color).blur_radius(px(blur)).spread_radius(px(spread))
}

/// A line of light where something begins, or all around in it.
pub fn edge(color: Hsla) -> BoxShadow {
    glow(color, 0.0, 1.0).inset()
}

fn below(y: f32, blur: f32, spread: f32, color: Hsla) -> BoxShadow {
    BoxShadow::new(px(0.0), px(y), color).blur_radius(px(blur)).spread_radius(px(spread))
}

/// Shade on a bright ground, which is that of ink rather than black.
fn shade(share: f32) -> Hsla {
    Hsla::from(Color::of_screen([16, 24, 36])).opacity(share)
}

/// How something one can see through lies in the glass: a hairline is around it and light on its lower lip, or a rim of
/// light with its glow, as far as that is there. A shadow of GPUI's lies below the whole of a thing, which would show
/// through it, so all of this is drawn only where the thing is not.
pub fn around_pane(corner: Pixels, is_dark: bool, rim: Option<(Hsla, f32)>) -> impl IntoElement {
    let (lip, hairline) =
        if is_dark { (white().opacity(0.13), black().opacity(0.35)) } else { (white().opacity(0.6), shade(0.16)) };
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        let ring = |out: f32, width: f32, color: Hsla| {
            quad(bounds.dilate(px(out)), corner + px(out), transparent_black(), px(width), color, BorderStyle::Solid)
        };
        let (color, share) = rim.unwrap_or((lip, 0.0));
        let mut below = ring(1.0, 1.0, lip);
        below.bounds.origin.y += px(0.5);
        let foot = Bounds::from_corners(
            bounds.bottom_left() - point(px(1.0), corner * 0.7),
            bounds.bottom_right() + point(px(1.0), px(2.0)),
        );
        window.with_content_mask(Some(ContentMask { bounds: foot }), |window| window.paint_quad(below));
        window.paint_quad(ring(0.5, 0.5, hairline.opacity(1.0 - share)));
        if share > 0.0 {
            let glow = [glow(color.opacity(0.16 * share), 13.0, 0.0)];
            outside(bounds, corner, px(GLOW), window, |window| window.paint_drop_shadows(bounds, corner.into(), &glow));
            paint_rim(bounds.dilate(px(1.0)), corner + px(1.0), color, share, window);
        }
    };
    canvas(|_, _, _| (), paint).absolute().inset_0()
}

/// How far a glow is seen.
const GLOW: f32 = 40.0;

/// Draws something only outside a thing with round corners, piece by piece along those.
fn outside(at: Bounds<Pixels>, corner: Pixels, reach: Pixels, window: &mut Window, mut paint: impl FnMut(&mut Window)) {
    let (left, right, top, bottom) = (at.left() - reach, at.right() + reach, at.top(), at.bottom());
    let mut pieces = vec![
        (point(left, top - reach), point(right, top)),
        (point(left, bottom), point(right, bottom + reach)),
        (point(left, top + corner), point(at.left(), bottom - corner)),
        (point(at.right(), top + corner), point(right, bottom - corner)),
    ];
    let round = f32::from(corner);
    for row in 0..round.ceil() as usize {
        let (from, to) = (px(row as f32), px((row as f32 + 1.0).min(round)));
        let up = round - row as f32 - 0.5;
        let within = px(round - (round * round - up * up).max(0.0).sqrt());
        for (from, to) in [(top + from, top + to), (bottom - to, bottom - from)] {
            pieces.push((point(left, from), point(at.left() + within, to)));
            pieces.push((point(at.right() - within, from), point(right, to)));
        }
    }
    for (from, to) in pieces {
        window.with_content_mask(Some(ContentMask { bounds: Bounds::from_corners(from, to) }), &mut paint);
    }
}

/// What a pane's content lies on.
pub fn of_pane(ground: Ground, cx: &App) -> Hsla {
    if ground == Ground::Page { cx.look().page } else { cx.look().well }
}

/// A plate of light, which lies on a page as a thing of its own. One that asks is amber as a whole.
pub fn plate(asks: bool, tones: &Tones) -> Plate<Background> {
    let falls =
        |above: Hsla, below: Hsla| linear_gradient(180.0, linear_color_stop(above, 0.0), linear_color_stop(below, 1.0));
    match (asks, tones.dark) {
        (false, _) => Plate { rest: tones.card.rest.into(), lit: tones.card.lit.into() },
        (true, true) => {
            let amber = |share| tones.asks.light.opacity(share);
            Plate { rest: falls(amber(0.15), amber(0.09)), lit: falls(amber(0.21), amber(0.14)) }
        }
        (true, false) => {
            let [above, below] = [[255, 243, 220], [255, 235, 200]].map(|it| Hsla::from(Color::of_screen(it)));
            Plate { rest: falls(above.opacity(0.92), below.opacity(0.86)), lit: falls(above, below.opacity(0.95)) }
        }
    }
}

/// How a plate lies on what is under it, which shows through.
pub fn around_plate(asks: bool, tones: &Tones) -> Vec<BoxShadow> {
    match (asks, tones.dark) {
        (false, true) => vec![below(1.0, 0.0, 0.0, white().opacity(0.09)).inset()],
        (true, true) => {
            vec![below(1.0, 0.0, 0.0, tones.asks.light.opacity(0.32)).inset(), edge(tones.asks.light.opacity(0.13))]
        }
        (asks, false) => vec![edge(if asks { tones.asks.ink.opacity(0.24) } else { shade(0.09) })],
    }
}

/// What floats over everything is a piece of the window's own glass: lit from above, with a bright upper edge, a fine rim
/// and a shadow below it.
pub fn floating(cx: &App) -> (Background, Vec<BoxShadow>) {
    let [above, under] = cx.look().floats;
    let ground = linear_gradient(180.0, linear_color_stop(above, 0.0), linear_color_stop(under, 1.0));
    let (upper, rim, shadow) = if cx.look().tones(Ground::Glass).dark {
        (white().opacity(0.3), white().opacity(0.11), black().opacity(0.5))
    } else {
        (white(), shade(0.12), shade(0.35))
    };
    let around = vec![
        below(9.0, 20.0, -6.0, shadow),
        below(1.0, 1.0, 0.0, shadow.opacity(0.4)),
        below(1.0, 0.0, 0.0, upper).inset(),
        edge(rim),
    ];
    (ground, around)
}

/// The states whose light burns in the island, each with how much of it does.
pub struct Shines(pub Vec<(AgentState, f32)>);

impl Shines {
    /// The light of all of them together, and how much of it there is.
    fn light(&self, cx: &App) -> Option<(Hsla, f32)> {
        let (state, share) =
            self.0.iter().copied().max_by(|(_, a), (_, b)| a.total_cmp(b)).filter(|(_, share)| *share > 0.0)?;
        Some((agents::lamp(state, cx)?.light, share))
    }
}

/// What dims the window while the user has something open in the island.
pub fn scrim() -> Hsla {
    Hsla::from(Color::of_screen([4, 8, 12])).opacity(0.46)
}

/// What is around the island: a fine ring, what it hides of the light, and the glow of who asks, is done or failed, or that
/// of the accent as far as the user has opened something in it.
pub fn around_island(shines: &Shines, opened: f32, cx: &App) -> Vec<BoxShadow> {
    let mut around = vec![below(10.0, 17.0, 0.0, black().opacity(0.38)), glow(white().opacity(0.09), 0.0, 1.0)];
    around.extend(rim_of_island(shines, opened, cx).map(|(color, share)| glow(color.opacity(0.16 * share), 13.0, 0.0)));
    around
}

/// The light of the island's rim, and how much of it there is.
pub fn rim_of_island(shines: &Shines, opened: f32, cx: &App) -> Option<(Hsla, f32)> {
    shines.light(cx).or_else(|| (opened > 0.0).then(|| (cx.look().tones(Ground::Island).accent, opened)))
}

/// How the light of a rim falls off with the distance from the middle of its upper side.
const FALLS: [(f32, f32); 5] = [(0.0, 0.92), (0.18, 0.72), (0.42, 0.44), (0.64, 0.26), (1.0, 0.16)];

/// How much light there is on a rim, at a place that goes from 0 to 1 in both directions.
fn on_rim(x: f32, y: f32) -> f32 {
    let away = ((x - 0.5) / 1.2).hypot(y / 1.4).min(1.0);
    let after = FALLS.iter().position(|(at, _)| away <= *at).unwrap_or(FALLS.len() - 1).max(1);
    let ((from, bright), (to, dim)) = (FALLS[after - 1], FALLS[after]);
    bright + (dim - bright) * (away - from) / (to - from)
}

/// A thin rim of light around something, brightest at the middle of its upper side.
pub fn rim(corner: Pixels, color: Hsla, share: f32) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
        paint_rim(bounds.dilate(px(1.0)), corner + px(1.0), color, share, window);
    };
    canvas(|_, _, _| (), paint).absolute().inset_0()
}

/// A border has one color, so a rim is drawn piece by piece, each too small for its step to be seen.
fn paint_rim(bounds: Bounds<Pixels>, corner: Pixels, color: Hsla, share: f32, window: &mut Window) {
    const ACROSS: usize = 40;
    const DOWN: usize = 24;
    let head = (corner / bounds.size.height).min(0.5);
    let mut piece = |x: f32, y: f32, wide: f32, high: f32, light: f32| {
        let at = |x: f32, y: f32| bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
        let mask = Bounds::from_corners(at(x, y), at(x + wide, y + high));
        window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
            let color = color.opacity(light * share);
            window.paint_quad(quad(bounds, corner, transparent_black(), px(1.0), color, BorderStyle::Solid));
        });
    };
    for step in 0..ACROSS {
        let (x, wide) = (step as f32 / ACROSS as f32, 1.0 / ACROSS as f32);
        piece(x, 0.0, wide, head, on_rim(x + wide / 2.0, 0.0));
    }
    for step in 0..DOWN {
        let high = (1.0 - head) / DOWN as f32;
        let y = head + high * step as f32;
        piece(0.0, y, 1.0, high, on_rim(0.0, y + high / 2.0));
    }
}

/// What an agent has just used of a page, with the light of one that works around it. A shadow would lie over it too.
pub fn touched(at: Bounds<Pixels>, strength: f32, cx: &App) -> Div {
    let color = cx.look().tones(Ground::Well).works.light;
    let ring = |width: f32, out: f32, share: f32| {
        let line = placed(at.dilate(px(out))).rounded(px(4.0 + out)).border(px(width));
        line.border_color(color.opacity(share * strength))
    };
    div().absolute().inset_0().child(ring(5.0, 7.0, 0.3)).child(ring(2.0, 2.0, 0.95))
}

/// The place where what is dragged would land.
pub fn landing(at: Bounds<Pixels>, corner: Pixels, cx: &App) -> Div {
    let color = cx.look().tones(Ground::Glass).accent;
    placed(at).rounded(corner).bg(color.opacity(0.16)).shadow(vec![edge(color.opacity(0.8))])
}

/// Something at a place of its own.
pub fn placed(at: Bounds<Pixels>) -> Div {
    div().absolute().left(at.origin.x).top(at.origin.y).w(at.size.width).h(at.size.height)
}

/// Words on their way from one ground to another, or from the shade into the light.
pub fn between(shade: &Inks<Hsla>, light: &Inks<Hsla>, share: f32) -> Hsla {
    shade.text.blend(light.text.opacity(share))
}
