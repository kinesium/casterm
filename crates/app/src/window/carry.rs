//! What the user carries through the window: a tab, or a pane by its header. Among the tabs it is a tab and beside the
//! panes it is panes, so each becomes the other where it is put down.

use std::rc::Rc;

use casterm_proto::{PaneId, Request, Session, Side, State, Tab, TabId};
use gpui_kit::*;

use super::hub::{Hub, request, state};
use super::top::HEIGHT;
use super::windows;
use super::workspace::Workspace;
use crate::ui::DragLabel;

#[derive(Clone)]
pub struct DraggedTab {
    pub id: TabId,
    pub title: SharedString,
}

#[derive(Clone)]
pub struct DraggedPane {
    pub id: PaneId,
    pub title: SharedString,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Carried {
    Tab(TabId),
    Pane(PaneId),
}

/// What is carried, and where it goes when it is put down now.
#[derive(Clone, Copy)]
pub struct Carrying {
    pub what: Carried,
    goes: Option<Goes>,
}

#[derive(Clone, Copy)]
enum Goes {
    AmongTabs(Held),
    Beside(PaneId, Side),
}

/// Something that is held among the tabs, as one of them.
#[derive(Clone, Copy)]
pub struct Held {
    /// The tab's, or that of the pane which becomes one.
    pub id: u64,
    /// Its left end among all tabs.
    pub x: f32,
    /// Whether it is at the pointer. That may be elsewhere in the top, where it becomes the first tab or the last.
    pub is_at_pointer: bool,
}

/// How far from its left end the pointer has a tab that was no tab when it was picked up.
pub const GRIP: f32 = 24.0;
/// How far below the top something is still among the tabs that was there before.
const PULL: Pixels = px(30.0);

/// What is at the pointer once something is picked up: its name, until it is a tab among the others.
/// `grip` is where it was taken, and `along` how far from its left end the pointer has it as a tab.
pub fn label(
    of: &Entity<Workspace>,
    title: &SharedString,
    grip: Point<Pixels>,
    along: f32,
    cx: &mut App,
) -> Entity<DragLabel> {
    of.update(cx, |this, _| this.strip.grip = along);
    let of = of.clone();
    let is_shown = move |cx: &App| !of.read(cx).held().is_some_and(|held| held.is_at_pointer);
    cx.new(|_| DragLabel::new(title.clone(), grip).shown_if(is_shown))
}

/// Has Escape put back whatever is dragged. What has the keyboard hears nothing of it, or it would end what an agent does.
pub fn put_back_with_escape(cx: &mut App) {
    cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation();
        }
    })
    .detach();
}

impl Workspace {
    /// Follows what is carried, wherever in the window that is.
    pub fn with_carried(&self, root: Div, cx: &mut Context<Self>) -> Div {
        root.on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedTab>, _, cx| {
            this.carry(Carried::Tab(event.drag(cx).id), event.event.position, cx);
        }))
        .on_drag_move(cx.listener(|this, event: &DragMoveEvent<DraggedPane>, _, cx| {
            this.carry(Carried::Pane(event.drag(cx).id), event.event.position, cx);
        }))
    }

    /// Hears where the pointer takes what it has, also over a web page: that hides all that is behind it from the
    /// pointer, so the listeners of elements hear nothing there, and of a button let go only what listens in the capture
    /// phase does unless something is dragged.
    pub fn render_hearing(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (moved, let_go) = (cx.weak_entity(), cx.weak_entity());
        let hears = move |_: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    let _ = moved.update(cx, |this, cx| this.pull(event, window, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if event.button != MouseButton::Left {
                    return;
                }
                let _ = let_go.update(cx, |this, cx| {
                    if phase.capture() {
                        this.let_go(cx);
                    } else if cx.has_active_drag() {
                        // Nothing in the window has taken it, as a session does with a tab.
                        this.put_down(window, cx);
                        this.put_down_bar(cx);
                    }
                });
            });
        };
        canvas(|_, _, _| (), hears).absolute().size_0()
    }

    /// Makes what is beside a grip larger and smaller.
    fn pull(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left) {
            self.drag_gap(event.position, cx);
            self.pull_bars(event.position, window, cx);
        } else {
            self.let_go(cx);
        }
    }

    fn let_go(&mut self, cx: &mut Context<Self>) {
        if self.resizing.take().is_some() {
            cx.notify();
        }
        self.let_go_of_bars(cx);
    }

    /// What is held among the tabs.
    pub fn held(&self) -> Option<Held> {
        match self.carrying?.goes? {
            Goes::AmongTabs(held) => Some(held),
            Goes::Beside(..) => None,
        }
    }

    /// The pane beside which it goes, and on which side.
    pub fn lands(&self) -> Option<(PaneId, Side)> {
        match self.carrying?.goes? {
            Goes::Beside(pane, side) => Some((pane, side)),
            Goes::AmongTabs(_) => None,
        }
    }

    /// The tab whose panes show: the one the user is in, or the one beneath it while they carry that away from the tabs.
    pub fn shown<'a>(&self, state: &'a State, cx: &App) -> Option<(&'a Session, &'a Tab)> {
        let (session, here) = self.here(state, cx)?;
        let is_lifted = self.held().is_none() && self.carrying.is_some_and(|it| it.what == Carried::Tab(here.id));
        let beneath = is_lifted.then(|| self.beneath(session, here.id, cx)).flatten();
        Some((session, beneath.unwrap_or(here)))
    }

    /// The tab the user was in before the open one, or else the one beside that.
    fn beneath<'a>(&self, session: &'a Session, open: TabId, cx: &App) -> Option<&'a Tab> {
        let own = self.tabs(session, cx);
        let been = self.been.get(&session.id).into_iter().flatten().rev().filter(|tab| **tab != open);
        let last = been.filter_map(|id| own.iter().find(|tab| tab.id == *id)).next();
        let at = own.iter().position(|tab| tab.id == open)?;
        last.or(own.get(at + 1)).or(own.get(at.checked_sub(1)?)).copied()
    }

    fn carry(&mut self, what: Carried, at: Point<Pixels>, cx: &mut Context<Self>) {
        // What is among the tabs is pulled away from them before it is one of them no more.
        let reach = if self.held().is_some() { HEIGHT + PULL } else { HEIGHT };
        let goes = if self.above.is_open {
            None
        } else if at.y < reach {
            let (Carried::Tab(id) | Carried::Pane(id)) = what;
            Some(Goes::AmongTabs(self.strip.hold(id, at)))
        } else {
            // Nothing goes beside itself.
            let is_other = |pane: PaneId| match what {
                Carried::Tab(tab) => self.drawn.tab != Some(tab),
                Carried::Pane(carried) => carried != pane,
            };
            self.drawn.at(at).filter(|(pane, _)| is_other(*pane)).map(|(pane, side)| Goes::Beside(pane, side))
        };
        self.carrying = Some(Carrying { what, goes });
        cx.notify();
    }

    fn put_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Carrying { what, goes: Some(goes) }) = self.carrying.take() else { return };
        cx.notify();
        match (what, goes) {
            (Carried::Tab(tab), Goes::Beside(target, side)) => request(Request::TabToPane { tab, target, side }, cx),
            (Carried::Pane(pane), Goes::Beside(target, side)) => request(Request::MovePane { pane, target, side }, cx),
            (Carried::Tab(tab), Goes::AmongTabs(held)) => {
                let Some(index) = self.index_of(held, window, cx) else { return };
                // Shown at once; the daemon's state says the same a moment later.
                Hub::of(cx).update(cx, |hub, cx| {
                    let _ = Rc::make_mut(&mut hub.state).move_tab(tab, index, None);
                    cx.notify();
                });
                request(Request::MoveTab { tab, index, session: None }, cx);
            }
            (Carried::Pane(pane), Goes::AmongTabs(held)) => {
                let state = state(cx);
                let before = self.index_of(held, window, cx).zip(self.here(&state, cx));
                // A new tab goes to the window that has the one before it. Where that is another one, it stays behind the
                // tab the pane was in.
                let index = before.filter(|(index, (session, _))| {
                    let before = index.checked_sub(1).map(|before| session.tabs[before].id);
                    before.is_none_or(|before| windows::tabs_of(self.window, cx).contains(&before))
                });
                request(Request::PaneToTab { pane, index: index.map(|(index, _)| index) }, cx);
            }
        }
    }
}
