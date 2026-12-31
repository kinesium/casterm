//! The sessions in their sidebar: this window's, each with its mark, and its agents hanging from that on a line, or every
//! agent there is, those that wait for the user first. One plate lies under the row the user is in, and goes with them to
//! the next.

use casterm_git::github::{CheckState, PullState};
use casterm_proto::request::Kind;
use casterm_proto::{AgentState, Pane, Request, Session, SessionId, State};
use gpui_kit::assets::IconName;
use gpui_kit::base::motion::spring;
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::agents::{self, Offer};
use super::carry::DraggedTab;
use super::commands::{Cast, OpenFolder};
use super::hub::{request, state};
use super::island::agents_of;
use super::light::placed;
use super::marks;
use super::motion::{self, glide};
use super::sidebar::{ASIDE, Bar};
use super::theme::ActiveTones;
use super::workspace::{Workspace, open_pull, rename_session};
use super::{standings, windows};
use crate::panes::TOOLS;
use crate::panes::pulls::look;
use crate::ui::{DragLabel, elapsed, icon_button, keys_of, width_of, written};

/// Between two sessions.
const APART: f32 = 9.0;
/// Beside what is in a row.
const WITHIN: f32 = 10.0;
/// From a row's left end: the mark of a session, the line that hangs from it, the marks of agents on that, and the names of
/// the two.
const TILE: Pixels = px(26.0);
const AT_TILE: f32 = 8.0;
const AT_LINE: f32 = 20.0;
const AT_LIGHT: f32 = 34.0;
const AT_NAME: f32 = 44.0;
const AT_AGENT: f32 = 51.0;
/// How round the line bends to an agent.
const BEND: Pixels = px(7.0);

const SESSION: f32 = 42.0;
const AGENT: f32 = 26.0;
const LINE: f32 = 17.0;
const ANSWERS: f32 = 33.0;
const TITLE: f32 = 26.0;
const NEW: f32 = 34.0;

const CORNER: Pixels = px(10.0);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Sessions,
    Agents,
}

#[derive(Clone)]
struct DraggedSession {
    id: SessionId,
    name: SharedString,
}

/// Rows that belong together.
struct Group {
    id: ElementId,
    rows: Vec<Row>,
    /// The session it is, and its place among the others, for what is dropped on it.
    session: Option<(SessionId, usize)>,
}

struct Row {
    id: ElementId,
    height: f32,
    /// Whether the user is in what it stands for.
    is_here: bool,
    content: AnyElement,
}

/// How an agent's row hangs in the list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hangs {
    /// On the line of its session, which goes on to the next one unless it is the last.
    Between,
    Last,
    /// By itself, with the session it is of.
    Alone,
}

impl Workspace {
    pub fn render_sessions(
        &self,
        width: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let state = state(cx);
        let tones = *cx.tones();
        let groups = match self.sidebars.view {
            View::Sessions => self.session_groups(&state, window, cx),
            View::Agents => self.agent_groups(&state, window, cx),
        };
        // Everything glides to its place as others come and go.
        let place = |id: ElementId, top: f32, height: f32, window: &mut Window, cx: &mut App| {
            window.with_id(id, |window| {
                let top = spring("top", top, motion::SHEET, window, cx);
                (px(top), px(spring("height", height, motion::SHEET, window, cx).max(0.0)))
            })
        };
        let (mut areas, mut rows, mut here) = (Vec::new(), Vec::new(), None);
        let (mut at, wide) = (0.0, width - px(2.0 * ASIDE));
        for group in groups {
            let mut end = at;
            for row in group.rows {
                let (top, height) = place(row.id, end, row.height, window, cx);
                if row.is_here {
                    here = Some(Bounds::new(point(px(0.0), px(end)), size(wide, px(row.height))));
                }
                rows.push(div().absolute().left_0().right_0().top(top).h(height).child(row.content));
                end += row.height;
            }
            let frame = Bounds::new(point(px(0.0), px(at)), size(wide, px(end - at)));
            areas.extend(group.session.map(|session| render_area(group.id, session, frame, cx)));
            at = end + APART;
        }
        // One piece that goes from row to row, below the words of all of them.
        let plate = here.map(|here| glide("users-row", here, None, motion::SHEET, window, cx));
        let plate = plate.map(|at| placed(at).rounded(CORNER).bg(tones.select.opacity(0.75)));
        let count = agents_of(&state).len();
        let view = |id: &'static str, view: View, count: Option<usize>| {
            let is_shown = self.sidebars.view == view;
            h_flex()
                .id(id)
                .h(px(26.0))
                .px(px(10.0))
                .gap(px(6.0))
                .rounded_full()
                .hover(|it| it.bg(tones.hover).text_color(tones.ink.text))
                .when(is_shown, |it| it.text_color(tones.ink.text).font_weight(FontWeight::SEMIBOLD))
                .child(id)
                .children(count.map(|count| div().text_color(tones.ink.faint).child(count.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebars.view = view;
                    cx.notify();
                }))
        };
        let views = [view("Sessions", View::Sessions, None), view("All agents", View::Agents, Some(count))];
        let views = h_flex().gap(px(2.0)).children(views).into_any_element();
        let cast = written(&Cast, cx);
        let tools = TOOLS.iter().filter(|tool| tool.kind.is_some_and(|kind| kind != Kind::Terminal)).map(|tool| {
            let keys = cast.as_ref().map(|cast| format!(" ({cast} {})", tool.letter.to_uppercase()));
            let tip = format!("{}{}", tool.name, keys.unwrap_or_default());
            let button = icon_button(tool.name, tool.icon, tip).size(px(30.0));
            let button = button.on_click(move |_, window, cx| window.dispatch_action((tool.command)(), cx));
            h_flex().justify_center().child(button)
        });
        let tools: Vec<_> = tools.collect();
        v_flex()
            .size_full()
            .text_color(tones.ink.faint)
            .child(self.bar_header(Bar::Sessions, views, cx))
            .child(
                div()
                    .id("rows")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(ASIDE))
                    .pt(px(6.0))
                    .child(div().relative().w_full().h(px(at)).children(areas).children(plate).children(rows)),
            )
            .child(
                // Two rows, one below the other.
                div()
                    .flex_none()
                    .grid()
                    .grid_cols(tools.len().div_ceil(2) as u16)
                    .px(px(8.0))
                    .pt(px(7.0))
                    .pb(px(10.0))
                    .children(tools),
            )
    }

    fn session_groups(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let (here, pane) = (self.here(state, cx).map(|(session, _)| session.id), self.pane(cx));
        let mut groups = Vec::new();
        for (index, session) in state.sessions.iter().enumerate() {
            let panes = self.panes(session, cx);
            if panes.is_empty() {
                continue;
            }
            let agents = panes.iter().filter_map(|pane| state.panes.get(pane)).filter(|pane| pane.agent.is_some());
            let agents: Vec<&Pane> = agents.collect();
            // The user is in the row of the agent they are in, or else in that of the session.
            let is_here = here == Some(session.id);
            let is_whole = is_here && !agents.iter().any(|agent| Some(agent.id) == pane);
            let mut rows = vec![Row {
                id: ("session", session.id).into(),
                height: SESSION,
                is_here: is_whole,
                content: self.render_session(session, is_here, !agents.is_empty(), cx),
            }];
            // How far below the middle of the session's mark each row begins.
            let mut above = SESSION / 2.0;
            for (place, pane) in agents.iter().enumerate() {
                let hangs = if place + 1 == agents.len() { Hangs::Last } else { Hangs::Between };
                rows.extend(self.agent_row(pane, hangs, above, state, window, cx));
                above += rows.last().map_or(0.0, |row| row.height);
            }
            groups.push(Group { id: ("area", session.id).into(), rows, session: Some((session.id, index)) });
        }
        let tones = *cx.tones();
        let new = h_flex()
            .id("new-session")
            .h_full()
            .pl(px(AT_TILE + 6.0))
            .pr(px(WITHIN))
            .gap(px(16.0))
            .rounded(CORNER)
            .hover(|row| row.bg(tones.hover).text_color(tones.ink.text))
            .child(Icon::new(IconName::Plus).size(px(14.0)))
            .child(div().flex_1().child("New session"))
            .children(keys_of(&OpenFolder, cx))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenFolder), cx));
        let new = Row { id: "new".into(), height: NEW, is_here: false, content: new.into_any_element() };
        groups.push(Group { id: "new-session".into(), rows: vec![new], session: None });
        groups
    }

    /// Every agent by what it needs, wherever it is.
    fn agent_groups(&self, state: &State, window: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let waiting: Vec<&Pane> = state.waiting().iter().map(|pane| &state.panes[pane]).collect();
        let others = agents_of(state).into_iter().filter(|pane| !waiting.iter().any(|it| it.id == pane.id));
        let (working, idle) = others.partition(|pane| pane.agent_state() == Some(AgentState::Working));
        let title = |words: &'static str, cx: &App| {
            let title = h_flex().h_full().px(px(WITHIN)).text_size(px(12.0));
            let title = title.text_color(cx.tones().ink.faint).child(words);
            Row { id: words.into(), height: TITLE, is_here: false, content: title.into_any_element() }
        };
        let mut groups = Vec::new();
        for (words, panes) in [("Waiting for you", waiting), ("Working", working), ("Idle", idle)] {
            if panes.is_empty() {
                continue;
            }
            let mut rows = vec![title(words, cx)];
            for pane in panes {
                rows.extend(self.agent_row(pane, Hangs::Alone, 0.0, state, window, cx));
            }
            groups.push(Group { id: format!("group {words}").into(), rows, session: None });
        }
        if groups.is_empty() {
            groups.push(Group { id: "none".into(), rows: vec![title("No agent is open", cx)], session: None });
        }
        groups
    }

    fn render_session(&self, session: &Session, is_here: bool, has_agents: bool, cx: &mut Context<Self>) -> AnyElement {
        let tones = *cx.tones();
        let (id, name, this) = (session.id, SharedString::from(session.name.clone()), cx.entity());
        let tile = marks::tile(&session.mark, TILE).absolute().left(px(AT_TILE)).top((px(SESSION) - TILE) / 2.0);
        let foot = placed(Bounds::new(point(px(AT_LINE), px(SESSION - 5.0)), size(px(1.0), px(5.0))));
        v_flex()
            .id(("session", id))
            .relative()
            .h_full()
            .justify_center()
            .pl(px(AT_NAME))
            .pr(px(WITHIN))
            .rounded(CORNER)
            .hover(|row| row.bg(tones.hover.opacity(0.8)))
            .child(tile)
            .children(has_agents.then(|| foot.bg(line_of(cx))))
            .child(
                div()
                    .truncate()
                    .text_size(px(13.5))
                    .line_height(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tones.ink.text)
                    .child(name.clone()),
            )
            .children(session.branch.clone().map(|branch| {
                let ink = if is_here { tones.ink.soft } else { tones.ink.faint };
                h_flex()
                    .gap(px(8.0))
                    .text_size(px(12.0))
                    .line_height(px(17.0))
                    .text_color(ink)
                    .child(div().flex_1().min_w_0().truncate().child(branch))
                    .children(render_pull(session, cx))
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_session(id, cx)))
            .on_drag(DraggedSession { id, name }, |dragged, grip, _, cx| {
                cx.new(|_| DragLabel::new(dragged.name.clone(), grip))
            })
            .context_menu(move |menu, _, _| {
                let this = this.clone();
                let rename = PopupMenuItem::new("Rename").on_click(move |_, _, cx| rename_session(id, cx));
                menu.item(rename).separator().item(PopupMenuItem::new("Close session").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.close(Request::CloseSession { session: id }, cx));
                }))
            })
            .into_any_element()
    }

    /// An agent: what it is, since when it does what it does, and its question with the answers to it.
    fn agent_row(
        &self,
        pane: &Pane,
        hangs: Hangs,
        above: f32,
        state: &State,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Row> {
        let (id, agent, here) = (pane.id, pane.agent.as_ref()?, self.pane(cx));
        let is_here = here == Some(id);
        let tones = *cx.tones();
        let within = state.place(id).and_then(|(session, _)| state.session(session)).filter(|_| hangs == Hangs::Alone);
        let (at_light, at_words) = if within.is_some() { (WITHIN, WITHIN + 17.0) } else { (AT_LIGHT, AT_AGENT) };
        // One with nothing to say of itself needs no line for that.
        let says = agents::own_words(agent);
        let beside = within.map_or_else(|| agents::state_in_words(agent.state), |session| session.name.clone().into());
        let beside = if within.is_none() && says.is_some() { SharedString::default() } else { beside };
        let says_in = match agent.state {
            AgentState::Blocked => tones.asks.ink,
            AgentState::Failed => tones.failed.ink,
            _ => tones.ink.faint,
        };
        // A question has room for a second line.
        let room = f32::from(self.sidebars.bars.width(Bar::Sessions, window)) - 2.0 * ASIDE - at_words - WITHIN;
        let is_long =
            |says: &SharedString| f32::from(width_of(says, FontWeight::NORMAL, window, cx)) * 12.0 / 13.0 > room;
        let lines = match &says {
            Some(says) if agent.state == AgentState::Blocked && is_long(says) => 2,
            Some(_) => 1,
            None => 0,
        };
        let answers = agents::answers(id, state, Offer::YesOrNo, here, cx);
        let below = LINE * lines as f32 + if answers.is_some() { ANSWERS } else { 0.0 };
        let height = AGENT + below + if below > 0.0 { 4.0 } else { 0.0 };
        let first = h_flex()
            .h(px(18.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex_none()
                    .text_color(if is_here { tones.ink.text } else { tones.ink.soft })
                    .when(is_here, |name| name.font_weight(FontWeight::MEDIUM))
                    .child(agents::name(agent)),
            )
            .children(within.map(|session| marks::small(&session.mark)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).child(beside))
            .child(div().flex_none().text_size(px(12.0)).text_color(tones.ink.hint).child(elapsed(agent.since)));
        let says = says.map(|says| {
            let line = div().text_size(px(12.0)).line_height(px(LINE)).text_color(says_in).child(says);
            if lines == 1 { line.truncate() } else { line.text_ellipsis().line_clamp(lines) }
        });
        let place = self.places.of_row(id, px(AT_LIGHT - AT_LINE + 3.0), px(above + AGENT / 2.0));
        let light = agents::light(agent.state, cx).children((hangs != Hangs::Alone).then_some(place));
        let light = div().absolute().left(px(at_light)).top(px((AGENT - 8.0) / 2.0)).child(light);
        let content = div()
            .id(("agent", id))
            .relative()
            .h_full()
            .overflow_hidden()
            .rounded(CORNER)
            .hover(|row| row.bg(tones.hover.opacity(0.8)))
            .children((hangs != Hangs::Alone).then(|| render_line(hangs == Hangs::Last, cx)))
            .child(light)
            .child(
                div()
                    .relative()
                    .pl(px(at_words))
                    .pr(px(WITHIN))
                    .pt(px((AGENT - 18.0) / 2.0))
                    .child(first)
                    .children(says)
                    .children(answers.map(|answers| answers.mt(px(5.0)))),
            )
            .on_click(move |_, _, cx| windows::go_to(id, cx));
        Some(Row { id: ("agent", id).into(), height, is_here, content: content.into_any_element() })
    }
}

/// The pull request of a session's branch, by its number and what became of its checks, or of itself.
fn render_pull(session: &Session, cx: &App) -> Option<impl IntoElement + use<>> {
    let (id, pull) = (session.id, standings::pull_of(session, cx)?);
    let words = SharedString::from(format!("{} ({})", pull.title, standings::words(&pull)));
    let sign = match (pull.state, pull.checks) {
        (PullState::Open, Some(checks)) if checks != CheckState::Skipped => look::of_check(checks, cx),
        (state, _) => look::of_pull(state, pull.draft, cx),
    };
    let lit = cx.tones().ink.text;
    Some(
        h_flex()
            .id(("pull", id))
            .flex_none()
            .gap(px(4.0))
            .hover(|it| it.text_color(lit))
            .child(sign.size(px(12.0)))
            .child(format!("#{}", pull.number))
            .tooltip(move |window, cx| Tooltip::new(words.clone()).build(window, cx))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                open_pull(id, &pull.url, cx);
            }),
    )
}

fn line_of(cx: &App) -> Hsla {
    cx.tones().ink.text.opacity(0.3)
}

/// The line on which an agent hangs, which bends to it and goes on to the next one.
fn render_line(is_last: bool, cx: &App) -> Div {
    let middle = px(AGENT / 2.0);
    let bend = div().absolute().left_0().top_0().w(px(AT_LIGHT - AT_LINE - 5.0)).h(middle);
    let bend = bend.border_l_1().border_b_1().rounded_bl(BEND).border_color(line_of(cx));
    let goes_on = div().absolute().left_0().top(middle - BEND).bottom_0().w(px(1.0)).bg(line_of(cx));
    div().absolute().left(px(AT_LINE)).top_0().bottom_0().child(bend).children((!is_last).then_some(goes_on))
}

/// The place of a session, on which others and tabs are put down.
fn render_area(id: ElementId, (session, index): (SessionId, usize), at: Bounds<Pixels>, cx: &App) -> AnyElement {
    let lit = cx.tones().accent.opacity(0.16);
    placed(at)
        .id(id)
        .rounded(CORNER)
        .drag_over::<DraggedSession>(move |area, _, _, _| area.bg(lit))
        .drag_over::<DraggedTab>(move |area, _, _, _| area.bg(lit))
        .on_drop(move |dragged: &DraggedSession, _, cx| {
            request(Request::MoveSession { session: dragged.id, index }, cx);
        })
        .on_drop(move |dragged: &DraggedTab, _, cx| {
            request(Request::MoveTab { tab: dragged.id, index: usize::MAX, session: Some(session) }, cx);
        })
        .into_any_element()
}
