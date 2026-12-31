//! What a thing lies on, by which it gets its colors: words on light glass need another ink than those in a dark well.
//!
//! Buttons, rows and lights are made by functions that know nothing of the place they are for. So the ground is known while
//! something is made and drawn, all of which happens in one go on the window's thread, and [`ActiveTones::tones`] answers
//! with the colors of that one.

use std::cell::Cell;

use casterm_proto::request::Kind;
use gpui_kit::*;

use super::{Look, Tones};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ground {
    /// The window's own, on which lies what leads somewhere: the top, the sidebars, and the sessions from above.
    #[default]
    Glass,
    /// Smoked glass, for terminals and code, which is dark in every theme.
    Well,
    /// Everything else in a pane, which is light in a light theme.
    Page,
    /// The island, which is black in every theme.
    Island,
}

thread_local! {
    static NOW: Cell<Ground> = const { Cell::new(Ground::Glass) };
}

/// Holds a ground until it is dropped, and leaves the one before it.
pub struct Standing(Ground);

impl Drop for Standing {
    fn drop(&mut self) {
        NOW.set(self.0);
    }
}

impl Ground {
    pub const ALL: [Self; 4] = [Self::Glass, Self::Well, Self::Page, Self::Island];
    pub const COUNT: usize = Self::ALL.len();

    /// What a pane's content lies on.
    pub fn of(kind: Kind) -> Self {
        match kind {
            Kind::Terminal | Kind::Editor | Kind::Browser | Kind::Notes | Kind::Review | Kind::Proposal => Self::Well,
            _ => Self::Page,
        }
    }

    /// Has what is made from now on lie on it, for as long as the answer is kept.
    #[must_use]
    pub fn stand(self) -> Standing {
        Standing(NOW.replace(self))
    }

    /// Has an element lie on it, also with what that makes only as it is laid out or drawn.
    pub fn holds(self, child: impl IntoElement) -> Held {
        Held { ground: self, child: child.into_any_element() }
    }
}

pub trait ActiveTones {
    /// The colors of the ground that is stood on.
    fn tones(&self) -> &Tones;
    fn look(&self) -> &Look;
}

impl ActiveTones for App {
    fn tones(&self) -> &Tones {
        self.look().tones(NOW.get())
    }

    fn look(&self) -> &Look {
        self.global::<Look>()
    }
}

/// An element on a ground.
pub struct Held {
    ground: Ground,
    child: AnyElement,
}

impl Element for Held {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let _on = self.ground.stand();
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let _on = self.ground.stand();
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let _on = self.ground.stand();
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{Ground, NOW};

    #[test]
    fn a_ground_holds_until_it_is_let_go() {
        let island = Ground::Island.stand();
        {
            let _page = Ground::Page.stand();
            assert_eq!(NOW.get(), Ground::Page);
        }
        assert_eq!(NOW.get(), Ground::Island);
        drop(island);
        assert_eq!(NOW.get(), Ground::Glass);
    }
}
