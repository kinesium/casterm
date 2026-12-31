//! Light on its way: a question sends it from its agent to the island, which opens as it comes in, and work that is done
//! sends it up the line to its session. So one sees what came from where. Each is a bright head with a tail that fades
//! evenly, and ends in a ring that goes out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use casterm_proto::{AgentState, PaneId, State};
use gpui_kit::*;

use super::agents;
use super::light::glow;
use super::sidebar::Bar;
use super::workspace::Workspace;

const TO_ISLAND: Duration = Duration::from_millis(620);
const UP_THE_LINE: Duration = Duration::from_millis(520);
/// How long the ring is seen that a light ends in.
const RINGS: Duration = Duration::from_millis(620);
/// How long the island waits for a light before it opens, so that the two meet.
pub const ARRIVES: Duration = Duration::from_millis(430);
/// How much of its way the tail of a light takes, but no more than this.
const TAIL: f32 = 0.45;
const LONGEST_TAIL: f32 = 150.0;
/// In how many pieces a way is drawn.
const PIECES: usize = 72;

/// Where the marks of agents are in the window, as it was last drawn, and that of the session each hangs from.
#[derive(Clone, Default)]
pub struct Places(Rc<RefCell<HashMap<PaneId, Place>>>);

#[derive(Clone, Copy, Default)]
struct Place {
    /// In the sidebar, with the line it hangs on and where that comes from.
    in_list: Option<(Point<Pixels>, Point<Pixels>)>,
    in_header: Option<Point<Pixels>>,
}

impl Places {
    /// Has an element tell where it is, as the mark of an agent in the header of its pane.
    pub fn of_header(&self, pane: PaneId) -> impl IntoElement + use<> {
        let places = self.0.clone();
        let tell = move |bounds: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            places.borrow_mut().entry(pane).or_default().in_header = Some(bounds.center());
        };
        canvas(tell, |_, (), _, _| ()).absolute().inset_0()
    }

    /// The same in the list, where the mark of its session is `up` above it and `aside` to its left.
    pub fn of_row(&self, pane: PaneId, aside: Pixels, up: Pixels) -> impl IntoElement + use<> {
        let places = self.0.clone();
        let tell = move |bounds: Bounds<Pixels>, _: &mut Window, _: &mut App| {
            let at = bounds.center();
            places.borrow_mut().entry(pane).or_default().in_list = Some((at, at - point(aside, up)));
        };
        canvas(tell, |_, (), _, _| ()).absolute().inset_0()
    }
}

/// A light on its way.
pub struct Flight {
    /// Its way, in pieces of one length.
    way: Vec<Point<Pixels>>,
    long: f32,
    color: Hsla,
    since: Instant,
    takes: Duration,
    /// The ring it ends in: how large it is at first, and how round.
    ring: Option<(f32, f32)>,
}

impl Flight {
    fn along(way: impl Fn(f32) -> Point<f32>, color: Hsla, takes: Duration, ring: Option<(f32, f32)>) -> Self {
        // Pieces of one length, or it would be slow where a curve bends.
        let points: Vec<Point<f32>> = (0..=PIECES * 4).map(|step| way(step as f32 / (PIECES * 4) as f32)).collect();
        let mut gone = vec![0.0];
        for pair in points.windows(2) {
            gone.push(gone[gone.len() - 1] + (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y));
        }
        let long = gone[gone.len() - 1];
        let even = (0..=PIECES).map(|piece| {
            let wanted = long * piece as f32 / PIECES as f32;
            let at = gone.partition_point(|gone| *gone < wanted).min(points.len() - 1);
            points[at].map(px)
        });
        Self { way: even.collect(), long, color, since: Instant::now(), takes, ring }
    }

    /// From a mark to the foot of the island.
    fn to_island(from: Point<Pixels>, to: Point<Pixels>, color: Hsla) -> Self {
        let (from, to) = (from.map(f32::from), to.map(f32::from));
        // It leaves to the side, and comes in from below.
        let aside = (to.x - from.x) * 0.55;
        let controls = [from, point(from.x + aside, from.y), point(to.x, to.y + (from.y - to.y) * 0.45), to];
        Self::along(move |at| on_curve(controls, at), color, TO_ISLAND, None)
    }

    /// From a mark up its line to the session it hangs from.
    fn up(from: Point<Pixels>, to: Point<Pixels>, color: Hsla) -> Self {
        const BEND: f32 = 7.0;
        const TILE: f32 = 26.0;
        let (from, to) = (from.map(f32::from), to.map(f32::from));
        let corner = point(to.x, from.y);
        let foot = to.y + TILE / 2.0;
        let (aside, rise) = ((from.x - corner.x - BEND).max(0.0), (corner.y - BEND - foot).max(0.0));
        let (bend, long) = (BEND * 1.62, aside + BEND * 1.62 + rise);
        let way = move |at: f32| {
            let gone = at * long;
            if gone < aside {
                point(from.x - gone, from.y)
            } else if gone < aside + bend {
                let share = (gone - aside) / bend;
                let start = point(corner.x + BEND, corner.y);
                let end = point(corner.x, corner.y - BEND);
                on_curve([start, corner, corner, end], share)
            } else {
                point(corner.x, corner.y - BEND - (gone - aside - bend))
            }
        };
        Self::along(way, color, UP_THE_LINE, Some((TILE, 8.5)))
    }

    /// The same way back, from the session down to the mark of its agent.
    fn turned(mut self) -> Self {
        self.way.reverse();
        Self { ring: self.ring.map(|_| (8.0, 4.0)), ..self }
    }

    fn is_over(&self) -> bool {
        self.since.elapsed() > self.takes + RINGS
    }

    fn paint(&self, window: &mut Window) {
        let gone = self.since.elapsed().as_secs_f32() / self.takes.as_secs_f32();
        let tail = TAIL.min(LONGEST_TAIL / self.long.max(1.0));
        // It starts softly, and its tail comes in after the head.
        let head = eased(gone.min(1.0)) * (1.0 + tail);
        for (piece, ends) in self.way.windows(2).enumerate() {
            let at = piece as f32 / PIECES as f32;
            let light = 1.0 - (head - at) / tail;
            if at > head || light <= 0.0 {
                continue;
            }
            let mut stroke = PathBuilder::stroke(px(1.0 + 1.4 * light));
            stroke.move_to(ends[0]);
            stroke.line_to(ends[1]);
            if let Ok(path) = stroke.build() {
                window.paint_path(path, self.color.opacity(light * light));
            }
        }
        let front = self.way[((head * PIECES as f32) as usize).min(PIECES)];
        if head <= 1.0 {
            let (point, halo) = (px(3.0), [glow(self.color.opacity(0.9), 5.0, 1.5)]);
            let at = Bounds::centered_at(front, size(point, point));
            window.paint_drop_shadows(at, (point / 2.0).into(), &halo);
            window.paint_quad(fill(at, self.color.blend(white().opacity(0.6))).corner_radii(point / 2.0));
        }
        let rung = (self.since.elapsed().as_secs_f32() - self.takes.as_secs_f32() * 0.86) / RINGS.as_secs_f32();
        if let Some((side, corner)) = self.ring.filter(|_| (0.0..1.0).contains(&rung))
            && let Some(end) = self.way.last()
        {
            let out = 1.0 + 11.0 * eased(rung);
            // It ends at the foot of a session's mark, and in the middle of an agent's.
            let middle = if side > 8.0 { *end - point(px(0.0), px(side / 2.0)) } else { *end };
            let around = Bounds::centered_at(middle, size(px(side), px(side))).dilate(px(out));
            let color = self.color.opacity(0.85 * (1.0 - rung));
            let ring = quad(around, px(corner + out), transparent_black(), px(1.75), color, BorderStyle::Solid);
            window.paint_quad(ring);
        }
    }
}

fn eased(share: f32) -> f32 {
    share * share * (3.0 - 2.0 * share)
}

fn on_curve([a, b, c, d]: [Point<f32>; 4], at: f32) -> Point<f32> {
    let rest = 1.0 - at;
    let mix = |a: f32, b: f32, c: f32, d: f32| {
        rest.powi(3) * a + 3.0 * rest * rest * at * b + 3.0 * rest * at * at * c + at.powi(3) * d
    };
    point(mix(a.x, b.x, c.x, d.x), mix(a.y, b.y, c.y, d.y))
}

impl Workspace {
    /// Where the light of a question leaves for the island, if its agent is in view.
    pub fn leaves_from(&self, pane: PaneId) -> Option<Point<Pixels>> {
        let place = self.places.0.borrow().get(&pane).copied()?;
        let in_list = place.in_list.filter(|_| self.is_beside(Bar::Sessions)).map(|(mark, _)| mark);
        in_list.or(place.in_header).filter(|_| !self.above.is_open)
    }

    /// Sends light on its way for each agent that came to another state.
    pub fn send_lights(&mut self, state: &State, cx: &mut Context<Self>) {
        let now: HashMap<PaneId, AgentState> =
            state.panes.iter().filter_map(|(id, pane)| Some((*id, pane.agent_state()?))).collect();
        let before = std::mem::replace(&mut self.agents, now.clone());
        if cx.reduce_motion() || self.above.is_open {
            return;
        }
        for (pane, state) in now {
            let Some(lamp) = before.get(&pane).filter(|before| **before != state).and_then(|_| agents::lamp(state, cx))
            else {
                continue;
            };
            let place = self.places.0.borrow().get(&pane).copied().unwrap_or_default();
            let on_line = place.in_list.filter(|_| self.is_beside(Bar::Sessions));
            self.flights.extend(match (state, on_line) {
                (AgentState::Blocked, _) => {
                    self.leaves_from(pane).map(|from| Flight::to_island(from, self.island.read(cx).foot(), lamp.light))
                }
                (AgentState::Done, Some((mark, session))) => Some(Flight::up(mark, session, lamp.light)),
                (AgentState::Working, Some((mark, session))) => Some(Flight::up(mark, session, lamp.light).turned()),
                _ => None,
            });
        }
    }

    /// The lights that are on their way, over everything but the island.
    pub fn render_flights(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.flights.retain(|flight| !flight.is_over());
        if self.flights.is_empty() {
            return None;
        }
        window.request_animation_frame();
        let this = cx.weak_entity();
        let paint = move |_: Bounds<Pixels>, (), window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, _| this.flights.iter().for_each(|flight| flight.paint(window)));
        };
        Some(canvas(|_, _, _| (), paint).absolute().inset_0())
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{hsla, point, px};

    use super::{Flight, PIECES};

    #[test]
    fn a_light_goes_evenly_from_the_mark_to_where_it_ends() {
        let color = hsla(0.0, 0.0, 1.0, 1.0);
        let (from, to) = (point(px(60.0), px(400.0)), point(px(720.0), px(45.0)));
        let session = point(px(40.0), px(300.0));
        for (flight, end) in
            [(Flight::to_island(from, to, color), to), (Flight::up(from, session, color), point(px(40.0), px(313.0)))]
        {
            assert_eq!(flight.way.len(), PIECES + 1);
            assert_eq!(flight.way[0], from);
            let last = flight.way[PIECES];
            assert!((f32::from(last.x - end.x)).hypot(f32::from(last.y - end.y)) < 1.0, "{last:?}");
            let piece = flight.long / PIECES as f32;
            for pair in flight.way.windows(2) {
                let long = f32::from(pair[1].x - pair[0].x).hypot(f32::from(pair[1].y - pair[0].y));
                assert!((long - piece).abs() < piece * 0.4 + 0.5, "{long} rather than {piece}");
            }
        }
    }
}
