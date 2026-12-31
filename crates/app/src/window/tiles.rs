//! A tab's panes, which lie in the window's glass. A thin rim of light is around the one the user is in, and goes with
//! them to the next. Frames glide to where they belong, while what is in them has its new size at once, or a program would
//! draw itself anew on every frame.

use std::rc::Rc;

use casterm_proto::request::{Kind, Open};
use casterm_proto::{AgentState, Axis, Layout, PaneId, Request, Side, Tab, TabId};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::agents::{self, Offer};
use super::carry::{self, Carried, DraggedPane, DraggedTab, GRIP};
use super::hub::{Hub, request, state};
use super::light::{self, IN_SHADE, placed};
use super::motion::{self, fade, glide};
use super::places::{Gap, Places, half};
use super::theme::{ActiveTones, Ground};
use super::windows;
use super::workspace::Workspace;
use crate::panes;
use crate::panes::browser::BrowserPane;
use crate::ui::icon_button;

/// The space between panes, and around them.
pub const GAP: Pixels = px(10.0);
pub const CORNER: Pixels = px(18.0);
pub const HEADER: Pixels = px(38.0);

/// The space of a tab's panes, in the part of the window the tab has.
pub fn space_in(stage: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds::from_corners(stage.origin + point(GAP, px(0.0)), stage.bottom_right() - point(GAP, GAP))
}

/// The panes of the tab that shows, as they were last drawn.
#[derive(Default)]
pub struct Drawn {
    pub tab: Option<TabId>,
    places: Places,
    /// Where the pane is that fills the tab, if one does.
    zoomed: Option<Places>,
    /// The window's size, with which panes change theirs at once.
    window: Size<Pixels>,
}

impl Drawn {
    /// The panes the user sees.
    fn seen(&self) -> &Places {
        self.zoomed.as_ref().unwrap_or(&self.places)
    }

    /// The pane at a point, and the side of it that is nearest.
    pub fn at(&self, point: Point<Pixels>) -> Option<(PaneId, Side)> {
        self.seen().at(point)
    }
}

/// A gap being dragged.
pub struct Resizing {
    tab: TabId,
    gap: Gap,
}

/// A pane's frame, which lies in the window's glass.
pub struct Sheet {
    pub frame: Bounds<Pixels>,
    pub corner: Pixels,
    pub ground: Ground,
    /// The light on its rim, and how much there is of it.
    pub rim: Option<(Hsla, f32)>,
    /// Whether it is only its content, as something with the same surface is behind it.
    pub is_bare: bool,
}

impl Sheet {
    pub fn render(self, content: impl IntoElement, cx: &App) -> Div {
        let Self { frame, corner, ground, rim, is_bare } = self;
        placed(frame)
            .rounded(corner)
            .when(!is_bare, |sheet| {
                let around = light::around_pane(corner, cx.look().tones(ground).dark, rim);
                sheet.bg(light::of_pane(ground, cx)).child(around)
            })
            .child(div().absolute().inset_0().rounded(corner).overflow_hidden().child(ground.holds(content)))
    }
}

/// A pane as it is drawn, and how far the user is in it.
struct Drawing {
    element: AnyElement,
    frame: Bounds<Pixels>,
    lit: f32,
}

/// How a pane is drawn: where it belongs, whether it has the user, and whether another one fills the tab.
#[derive(Clone, Copy)]
struct Tile {
    pane: PaneId,
    place: Bounds<Pixels>,
    is_active: bool,
    is_behind: bool,
}

impl Workspace {
    /// Whether something follows the pointer, which does not lag behind it.
    pub fn is_pulled(&self, window: &Window) -> bool {
        self.resizing.is_some() || self.sidebars.pulled.is_some() || self.drawn.window != window.viewport_size()
    }

    /// Draws a tab's panes, `seen` as far as they have taken the place of its picture from above.
    pub fn render_tiles(
        &mut self,
        tab: &Tab,
        space: Bounds<Pixels>,
        seen: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let places = Places::of(&tab.layout, space, GAP);
        let size = window.viewport_size();
        let follows = self.is_pulled(window);
        let place = |pane| if tab.zoomed == Some(pane) { space } else { places.place(pane).unwrap_or(space) };
        let mut tiles: Vec<Tile> = tab
            .layout
            .panes()
            .into_iter()
            .map(|pane| Tile {
                pane,
                place: place(pane),
                is_active: pane == tab.active_pane,
                is_behind: tab.zoomed.is_some_and(|zoomed| zoomed != pane),
            })
            .collect();
        // The one the user is in is over the others while they change places.
        tiles.sort_by_key(|tile| tile.is_active);

        let is_among_others = tiles.len() > 1 && tab.zoomed.is_none();
        let rim = fade(("rim", tab.id), is_among_others, motion::SHINE, window, cx);
        let tiles: Vec<_> =
            tiles.into_iter().filter_map(|tile| self.render_tile(tile, tab, follows, seen, window, cx)).collect();
        // As the light leaves one pane it comes to another, so between the two it is on its way.
        let whole = tiles.iter().map(|tile| tile.lit).sum::<f32>().max(f32::EPSILON);
        let along = |side: fn(&Bounds<Pixels>) -> Pixels| {
            tiles.iter().map(|tile| side(&tile.frame) * (tile.lit / whole)).fold(px(0.0), |sum, part| sum + part)
        };
        let lit = Bounds::from_corners(
            point(along(|it| it.left()), along(|it| it.top())),
            point(along(|it| it.right()), along(|it| it.bottom())),
        );
        let accent = cx.look().tones(Ground::Glass).accent;
        let rim = (rim > 0.0).then(|| placed(lit).child(light::rim(CORNER, accent, rim)));
        let gaps = places.gaps.iter().filter(|_| tab.zoomed.is_none()).map(|gap| render_gap(tab.id, gap, cx));
        let gaps: Vec<_> = gaps.collect();
        let zoomed = tab.zoomed.map(|pane| Places::of(&Layout::Pane(pane), space, GAP));
        self.drawn = Drawn { tab: Some(tab.id), places, zoomed, window: size };
        let lands = self.lands().and_then(|(pane, side)| Some(half(self.drawn.seen().place(pane)?, side)));
        let lands = lands.or_else(|| self.lands_here().then_some(space));
        let lands = lands.map(|half| glide("lands", half, None, motion::SHEET, window, cx));
        div()
            .id("tiles")
            .absolute()
            .inset_0()
            .opacity(seen)
            // Below the panes, through whose glass it shows as it passes.
            .children(rim)
            .children(tiles.into_iter().map(|tile| tile.element))
            .children(gaps)
            .children(lands.map(|half| light::landing(half, CORNER, cx)))
    }

    pub fn drag_gap(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Resizing { tab, gap }) = &self.resizing else { return };
        let (tab, path, index, share) = (*tab, gap.path.clone(), gap.index, gap.share(to));
        // Shown at once; the daemon's state says the same a moment later.
        Hub::of(cx).update(cx, |hub, cx| {
            if let Some(tab) = Rc::make_mut(&mut hub.state).tab_mut(tab) {
                tab.layout.resize(&path, index, share);
                cx.notify();
            }
        });
        request(Request::Resize { tab, path, index, share }, cx);
    }

    fn render_tile(
        &mut self,
        tile: Tile,
        tab: &Tab,
        follows: bool,
        seen: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Drawing> {
        let Tile { pane, place, is_active, is_behind } = tile;
        let id = ElementId::from(("tile", pane));
        let sheet = motion::SHEET.with_travel(!follows);
        let was_here = self.drawn.tab == Some(tab.id);
        let birth = was_here.then(|| self.drawn.places.birth(place)).flatten();
        let (frame, lit, shown) = window.with_id(id.clone(), |window| {
            let frame = glide("frame", place, birth, sheet, window, cx);
            let lit = fade("lit", is_active, motion::SHINE, window, cx);
            (frame, lit, fade("shown", !is_behind, motion::SHEET, window, cx))
        });
        let view = self.pane_view(pane, window, cx).filter(|_| shown > 0.0 || !is_behind)?;
        let is_alone = matches!(tab.layout, Layout::Pane(_));
        let state = state(cx);
        let shown_pane = state.panes.get(&pane)?;
        let (agent, kind) = (shown_pane.agent.as_ref(), shown_pane.content.kind());
        let ground = Ground::of(kind);
        let _on = ground.stand();
        // The tab says all there is to say of a pane that is alone in it and has no agent.
        let header = (!is_alone || agent.is_some()).then(|| self.render_header(tile, tab, cx));
        let asks = agent.is_some_and(|agent| agent.state == AgentState::Blocked) && !is_active;
        let tones = *cx.tones();
        let shows = IN_SHADE + (1.0 - IN_SHADE) * lit;
        let page = view.as_a::<BrowserPane>();
        if let Some(browser) = &page {
            browser.update(cx, |browser, cx| browser.dim(shows, cx));
        }
        // A bright page would turn dark for a moment if a surface came between it and its picture.
        let is_bare = page.is_some() && seen < 1.0;
        let burns = window.with_id(id.clone(), |window| fade("asks", asks, motion::LAMP, window, cx));
        let is_carried = self.carrying.is_some_and(|it| it.what == Carried::Pane(pane));
        let held = if is_carried { 0.5 } else { 1.0 };
        let content = v_flex()
            .w(place.size.width)
            .h(place.size.height)
            .opacity(shows)
            .text_color(tones.ink.text)
            // A screen without a header over it would begin in the corner.
            .when(header.is_none() && kind == Kind::Terminal, |it| it.pt(px(10.0)))
            .children(header)
            .child(div().flex_1().min_h_0().child(view.view));
        let rim = (burns > 0.0).then_some((tones.asks.light, burns));
        let sheet = Sheet { frame, corner: CORNER, ground, rim, is_bare };
        let element = sheet.render(content, cx).id(id).opacity(shown * held).into_any_element();
        Some(Drawing { element, frame, lit })
    }

    fn render_header(&self, tile: Tile, tab: &Tab, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = tile.pane;
        let state = state(cx);
        let pane = &state.panes[&id];
        let ink = cx.tones().ink;
        let title = pane.agent.as_ref().map_or_else(|| pane.title.clone().into(), agents::name);
        let mark = match &pane.agent {
            Some(agent) => agents::light(agent.state, cx).child(self.places.of_header(id)).into_any_element(),
            None => Icon::new(panes::icon(&pane.content)).xsmall().into_any_element(),
        };
        let says = pane.agent.as_ref().map(|agent| {
            let is_news = matches!(agent.state, AgentState::Blocked | AgentState::Failed);
            let lamp = agents::lamp(agent.state, cx).filter(|_| is_news);
            div().min_w_0().truncate().text_color(lamp.map_or(ink.faint, |lamp| lamp.ink)).child(agents::words(agent))
        });
        let split = |side| {
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                request(Request::Split { pane: Some(id), side, whole: false, open: Open::default() }, cx);
            }
        };
        let is_alone = matches!(tab.layout, Layout::Pane(_));
        let (zoom, zoom_tip) = if tab.zoomed.is_some() {
            (IconName::Minimize2, "Give it its size back")
        } else {
            (IconName::Maximize2, "Fill the tab")
        };
        let header = h_flex()
            .id(("header", id))
            .group("header")
            .flex_none()
            .h(HEADER)
            .pl(px(15.0))
            .pr_2()
            .gap(px(9.0))
            .text_color(ink.faint)
            .child(mark)
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.6))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink.text)
                    .child(title.clone()),
            )
            .children(says)
            .child(div().flex_1())
            .children(if tile.is_active { agents::answers(id, &state, Offer::YesOrNo, Some(id), cx) } else { None })
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover("header", |buttons| buttons.visible())
                    .child(icon_button("right", IconName::Columns2, "Split right").on_click(split(Side::Right)))
                    .child(icon_button("down", IconName::Rows2, "Split down").on_click(split(Side::Down)))
                    .children((!is_alone).then(|| {
                        icon_button("zoom", zoom, zoom_tip)
                            .on_click(move |_, _, cx| request(Request::Zoom { pane: Some(id) }, cx))
                    }))
                    .child(icon_button("close", IconName::X, "Close").on_click(
                        cx.listener(move |this, _, _, cx| this.close(Request::Close { pane: Some(id) }, cx)),
                    )),
            )
            .on_mouse_down(MouseButton::Left, move |_, _, cx| windows::go_to(id, cx))
            .test_support();
        let (this, of) = (cx.entity(), cx.entity());
        // One that is alone in its tab takes that along.
        let header = if is_alone {
            header.on_drag(DraggedTab { id: tab.id, title }, move |dragged, grip, _, cx| {
                carry::label(&this, &dragged.title, grip, GRIP, cx)
            })
        } else {
            header
                .on_click(move |event, _, cx| {
                    if event.click_count() == 2 {
                        request(Request::Zoom { pane: Some(id) }, cx);
                    }
                })
                .on_drag(DraggedPane { id, title }, move |dragged, grip, _, cx| {
                    carry::label(&this, &dragged.title, grip, GRIP, cx)
                })
        };
        header.context_menu(move |menu, _, _| {
            let of = of.clone();
            let item = |words: &'static str, wanted: Request| {
                PopupMenuItem::new(words).on_click(move |_, _, cx| request(wanted.clone(), cx))
            };
            let split = |side| Request::Split { pane: Some(id), side, whole: false, open: Open::default() };
            menu.item(item("Split right", split(Side::Right)))
                .item(item("Split down", split(Side::Down)))
                .when(!is_alone, |menu| {
                    menu.item(item(zoom_tip, Request::Zoom { pane: Some(id) }))
                        .item(item("Move to a tab of its own", Request::PaneToTab { pane: id, index: None }))
                })
                .separator()
                .item(PopupMenuItem::new("Close").on_click(move |_, _, cx| {
                    of.update(cx, |this, cx| this.close(Request::Close { pane: Some(id) }, cx));
                }))
        })
    }
}

/// A gap between panes, which drags them larger and smaller, and gives all of the tab the same space at a double click.
fn render_gap(tab: TabId, gap: &Gap, cx: &mut Context<Workspace>) -> impl IntoElement + use<> {
    let id = ElementId::Name(format!("gap-{:?}-{}", gap.path, gap.index).into());
    let dragged = gap.clone();
    render_grip(id, gap.bounds, gap.axis, cx).on_mouse_down(
        MouseButton::Left,
        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            if event.click_count == 2 {
                request(Request::Balance { tab }, cx);
            } else {
                this.resizing = Some(Resizing { tab, gap: dragged.clone() });
            }
            cx.stop_propagation();
        }),
    )
}

/// What the user takes to make what is beside it larger and smaller, which shows once the pointer is there.
pub fn render_grip(id: impl Into<ElementId>, bounds: Bounds<Pixels>, axis: Axis, cx: &App) -> Stateful<Div> {
    let handle = div().rounded(px(3.0)).group_hover("grip", |handle| handle.bg(cx.tones().accent.opacity(0.8)));
    let (cursor, handle) = match axis {
        Axis::Horizontal => (CursorStyle::ResizeLeftRight, handle.w(px(4.0)).h(px(40.0))),
        Axis::Vertical => (CursorStyle::ResizeUpDown, handle.w(px(40.0)).h(px(4.0))),
    };
    let grip = placed(bounds).id(id).group("grip").flex().items_center().justify_center();
    grip.cursor(cursor).child(handle)
}
