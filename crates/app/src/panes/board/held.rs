//! A card in the user's hand: it is carried whole, where it was taken, while the columns that take it are lit and the
//! others step into the shade. What letting go of it means is said on it.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::*;

use crate::window::light::glow;
use crate::window::motion::{QUICK, fade};
use crate::window::theme::ActiveTones;

/// A board whose cards are carried between its columns.
pub trait Holds: Sized + 'static {
    type Card: Clone + PartialEq + 'static;

    fn hand(&self) -> &Hand<Self::Card>;
    fn hand_mut(&mut self) -> &mut Hand<Self::Card>;
    /// The card as it looks, without what it does.
    fn face(&self, card: &Self::Card, cx: &App) -> Stateful<Div>;
    fn stands(&self, card: &Self::Card, column: usize, cx: &App) -> Stands;
    fn put_down(&mut self, card: Self::Card, column: usize, cx: &mut Context<Self>);
}

/// What a column is to a card.
#[derive(Clone, Debug, PartialEq)]
pub enum Stands {
    /// The card is in it.
    Own,
    /// It takes the card, with what that means where it is more than another place.
    Takes(Option<&'static str>),
    /// It does not, with where the card can go.
    Refuses(SharedString),
}

/// What the user holds over a board, and where.
pub struct Hand<T> {
    card: Option<T>,
    at: Point<Pixels>,
    /// One that was let go of, until the board shows it where it went.
    pub lands: Option<T>,
    scroll: ScrollHandle,
    /// When the board was last moved along, while the card is held at its edge.
    crept: Option<Instant>,
}

impl<T: PartialEq> Hand<T> {
    pub fn new() -> Self {
        Self { card: None, at: Point::default(), lands: None, scroll: ScrollHandle::new(), crept: None }
    }

    /// The column that is under the pointer, of those in view.
    fn over(&self) -> Option<usize> {
        let x = self.at.x - self.scroll.offset().x;
        let is_there = |column: &usize| {
            self.scroll.bounds_for_item(*column).is_some_and(|bounds| bounds.left() <= x && x < bounds.right())
        };
        let columns = 0..self.scroll.children_count();
        self.scroll.bounds().contains(&self.at).then_some(columns)?.find(is_there)
    }

    /// Whether a card's place is empty, as the user has it or has just put it elsewhere.
    fn has(&self, card: &T) -> bool {
        self.card.as_ref() == Some(card) || self.lands.as_ref() == Some(card)
    }

    /// Moves the board along while a card is held at its edge, or nothing could be put into a column out of view.
    fn creep(&mut self, window: &Window) {
        let (view, offset) = (self.scroll.bounds(), self.scroll.offset());
        let pull = if self.card.is_none() || !view.contains(&self.at) {
            0.0
        } else {
            let near = |edge: Pixels| 1.0 - (f32::from((self.at.x - edge).abs()) / EDGE).min(1.0);
            near(view.left()) - near(view.right())
        };
        let last = self.crept.take();
        let to = |by: f32| (offset.x + px(by)).clamp(-self.scroll.max_offset().x, px(0.0));
        if to(pull) == offset.x {
            return;
        }
        let now = Instant::now();
        let since = last.map_or(Duration::ZERO, |last| now - last).min(Duration::from_millis(50));
        self.scroll.set_offset(point(to(pull * CREEP * since.as_secs_f32()), offset.y));
        self.crept = Some(now);
        window.request_animation_frame();
    }
}

/// How near to the board's edge a card moves it along, and by how much in a second at most.
const EDGE: f32 = 56.0;
const CREEP: f32 = 900.0;
/// How much of a card is left in its place while the user has it.
const LEFT_BEHIND: f32 = 0.3;
/// How much a column shows that does not take what is held.
const SHUT: f32 = 0.35;

/// Has a card be carried by its board.
pub fn carried<B: Holds>(card: Stateful<Div>, what: B::Card, board: &B, cx: &Context<B>) -> Stateful<Div> {
    let left = if board.hand().has(&what) { LEFT_BEHIND } else { 1.0 };
    let (board, width) = (cx.entity(), Rc::new(Cell::new(px(0.0))));
    let measured = width.clone();
    let measure = canvas(move |bounds, _, _| measured.set(bounds.size.width), |_, _, _, _| ());
    card.opacity(left).child(measure.absolute().inset_0()).on_drag(what, move |card, grip, window, cx| {
        let at = window.mouse_position();
        board.update(cx, |board, cx| {
            let hand = board.hand_mut();
            (hand.card, hand.at) = (Some(card.clone()), at);
            cx.notify();
        });
        let (board, card, width) = (board.clone(), card.clone(), width.get());
        cx.new(|_| Lifted { board, card, grip, width })
    })
}

/// The columns beside each other, which show where what is held can go.
pub fn board<B: Holds>(this: &mut B, columns: Vec<AnyElement>, window: &mut Window, cx: &mut Context<B>) -> Div {
    let hand = this.hand_mut();
    if !cx.has_active_drag() {
        hand.card = None;
    }
    hand.creep(window);
    let (over, held) = (hand.over(), hand.card.clone());
    let columns = columns.into_iter().enumerate().map(|(index, column)| {
        let stands = held.as_ref().map(|card| this.stands(card, index, cx));
        let takes = matches!(stands, Some(Stands::Takes(_)));
        let open = fade(("open", index), takes, QUICK, window, cx);
        let lit = fade(("lit", index), takes && over == Some(index), QUICK, window, cx);
        let shut = fade(("shut", index), matches!(stands, Some(Stands::Refuses(_))), QUICK, window, cx);
        let tones = cx.tones();
        // Light would not show on a bright ground, so there it is a shadow.
        let light = if tones.dark { tones.shine } else { tones.ink.text.opacity(0.45) };
        let ground = div().absolute().inset(px(-6.0)).rounded(px(16.0)).bg(light.opacity(0.07 * open + 0.05 * lit));
        div()
            .relative()
            .flex_1()
            .min_w(px(190.0))
            .max_w(px(340.0))
            .h_full()
            .child(ground.shadow(vec![glow(light.opacity(0.08 * lit), 14.0, 1.0)]))
            .child(div().size_full().opacity(1.0 - (1.0 - SHUT) * shut).child(column))
    });
    let columns: Vec<_> = columns.collect();
    // Each scrolls along its own axis only: otherwise the board takes scrolling down a column as scrolling sideways, and
    // moves with it.
    let row = h_flex().id("board").size_full().items_start().overflow_x_scroll().restrict_scroll_to_axis();
    let row = row.track_scroll(&this.hand().scroll).p(px(14.0)).gap(px(14.0)).children(columns);
    let row = row
        .on_drag_move(cx.listener(|this, event: &DragMoveEvent<B::Card>, window, cx| {
            this.hand_mut().at = event.event.position;
            let is_refused = matches!(under(this, cx), Some(Stands::Refuses(_)));
            let cursor = if is_refused { CursorStyle::OperationNotAllowed } else { CursorStyle::ClosedHand };
            cx.set_active_drag_cursor_style(cursor, window);
            cx.notify();
        }))
        .on_drop(cx.listener(|this, card: &B::Card, _, cx| {
            if let Some(column) = this.hand().over()
                && let Stands::Takes(_) = this.stands(card, column, cx)
            {
                this.put_down(card.clone(), column, cx);
            }
        }));
    div().size_full().child(row)
}

/// What the column under the pointer is to the card that is held.
fn under<B: Holds>(board: &B, cx: &App) -> Option<Stands> {
    let hand = board.hand();
    Some(board.stands(hand.card.as_ref()?, hand.over()?, cx))
}

/// A card at the pointer, held where it was taken.
struct Lifted<B: Holds> {
    board: Entity<B>,
    card: B::Card,
    grip: Point<Pixels>,
    width: Pixels,
}

impl<B: Holds> Render for Lifted<B> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tones, theme) = (*cx.tones(), cx.theme());
        let board = self.board.read(cx);
        let (icon, words, ground, ink) = match under(board, cx) {
            Some(Stands::Takes(Some(words))) => {
                (IconName::ArrowRight, words.into(), theme.primary, theme.primary_foreground)
            }
            Some(Stands::Refuses(words)) => (IconName::Ban, words, tones.raised, tones.ink.soft),
            _ => (IconName::ArrowRight, SharedString::default(), tones.raised, tones.ink.soft),
        };
        let below = |y: f32, blur: f32| BoxShadow::new(px(0.0), px(y), tones.shadow).blur_radius(px(blur));
        let edge = glow(tones.shine.opacity(0.2), 0.0, 1.0);
        let says = h_flex()
            .h(px(26.0))
            .px(px(10.0))
            .gap(px(6.0))
            .rounded_full()
            .bg(ground)
            .text_color(ink)
            .text_size(px(12.5))
            .whitespace_nowrap()
            .shadow(vec![below(5.0, 9.0), edge.clone()])
            .child(Icon::new(icon).size(px(13.0)))
            .child(words.clone());
        // On the card's upper edge, where it hides nothing of it, and in the window wherever that is.
        let corner = window.mouse_position() - self.grip;
        let left = (self.width - px(SAYS)) / 2.0;
        let room = window.viewport_size().width - px(SAYS) - corner.x;
        let says = h_flex()
            .absolute()
            .w(px(SAYS))
            .left(left.min(room).max(-corner.x))
            .top(px(-18.0).max(px(8.0) - corner.y))
            .justify_center()
            .child(says);
        let card = div()
            .rounded(px(10.0))
            .bg(tones.raised)
            .shadow(vec![below(4.0, 6.0), below(16.0, 20.0), edge])
            .child(board.face(&self.card, cx));
        div()
            .w(self.width)
            .text_size(theme.font_size)
            .text_color(tones.ink.text)
            .child(card)
            .children((!words.is_empty()).then_some(says))
    }
}

/// The room for what is said on a card.
const SAYS: f32 = 240.0;
