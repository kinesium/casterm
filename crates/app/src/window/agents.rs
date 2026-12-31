//! How an agent's state looks, the same wherever it shows.

use std::time::Duration;

use casterm_proto::{Agent, AgentState, Ask, Pane, PaneId, Request, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::*;

use super::commands::{Answer, chord_of};
use super::hub::request;
use super::theme::{ActiveTones, Lamp};
use crate::ui::{Pill, pill};

/// The light of a state; none where an agent is idle.
pub fn lamp(state: AgentState, cx: &App) -> Option<Lamp<Hsla>> {
    let tones = cx.tones();
    match state {
        AgentState::Blocked => Some(tones.asks),
        AgentState::Failed => Some(tones.failed),
        AgentState::Done => Some(tones.done),
        AgentState::Working => Some(tones.works),
        AgentState::Idle => None,
    }
}

/// An agent's name as its makers write it, such as Claude Code.
pub fn name(agent: &Agent) -> SharedString {
    agent.name.split('-').map(capitalized).collect::<Vec<_>>().join(" ").into()
}

fn capitalized(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// An agent's own words about its state, or what it asks and what that is about, or else its state in words.
pub fn words(agent: &Agent) -> SharedString {
    own_words(agent).unwrap_or_else(|| state_in_words(agent.state))
}

/// What an agent says itself.
pub fn own_words(agent: &Agent) -> Option<SharedString> {
    if let Some(message) = agent.message.as_ref().filter(|_| agent.state != AgentState::Idle) {
        return Some(capitalized(message).into());
    }
    let Ask { question, detail, .. } = agent.ask.as_ref()?;
    Some(detail.as_ref().map_or_else(|| question.clone(), |detail| format!("{question} {detail}")).into())
}

pub fn state_in_words(state: AgentState) -> SharedString {
    match state {
        AgentState::Idle => "Idle",
        AgentState::Working => "Working",
        AgentState::Blocked => "Asks you something",
        AgentState::Done => "Done",
        AgentState::Failed => "Failed",
    }
    .into()
}

/// The agent that is answered by a key from wherever the user is: the one they are in if it asks, or else the one that has
/// waited longest.
pub fn next_to_answer(state: &State, here: Option<PaneId>) -> Option<PaneId> {
    let asks = |pane: &PaneId| state.panes.get(pane).is_some_and(|pane| ask_of(pane).is_some());
    here.filter(asks).or_else(|| state.waiting().into_iter().find(asks))
}

pub fn ask_of(pane: &Pane) -> Option<&Ask> {
    pane.agent.as_ref()?.ask.as_ref()
}

/// Which answers are offered.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// All, in their own words.
    All,
    /// What lets the agent go on and what does not, where the question is about that.
    YesOrNo,
}

/// The answers to an agent's question as buttons, none where it has none that can be given from elsewhere.
pub fn answers(pane: PaneId, state: &State, offer: Offer, here: Option<PaneId>, cx: &App) -> Option<Div> {
    let ask = ask_of(state.panes.get(&pane)?)?;
    if offer == Offer::YesOrNo && !ask.is_yes_or_no() {
        return None;
    }
    let keys = chord_of(&Answer, cx).filter(|_| ask.is_yes_or_no() && next_to_answer(state, here) == Some(pane));
    let last = ask.answers.len() - 1;
    let offered =
        ask.answers.iter().enumerate().filter(|(index, _)| offer == Offer::All || *index == 0 || *index == last);
    let buttons = offered.map(|(index, words)| {
        // What comes behind a dot only says more about it, and behind a comma where the answer is yes or no.
        let end = if offer == Offer::All { " · " } else { "," };
        let words = words.split(end).next().unwrap_or(words);
        let is_lit = index == 0 && ask.is_yes_or_no();
        let button = pill(("answer", index), words.to_owned(), if is_lit { Pill::Lit } else { Pill::Soft });
        let button = if offer == Offer::All { button.large() } else { button };
        button.keys(keys.clone().filter(|_| is_lit)).on_click(move |event, _, cx| {
            // The second click of a double one may fall on the next question, which nobody has read.
            if event.click_count() < 2 {
                request(Request::Reply { pane, answer: index + 1 }, cx);
            }
        })
    });
    Some(h_flex().flex_none().gap(px(6.0)).children(buttons.collect::<Vec<_>>()))
}

/// A state as a mark, whose shape says what its color says again: a light with a halo where an agent asks, one that breathes
/// while it works, a ring that is not lit where it is idle, and a tick or a cross once it is done or failed.
pub fn light(state: AgentState, cx: &App) -> Div {
    let tones = cx.tones();
    let mark = || div().flex_none().relative().size(px(SIZE));
    let sign = |icon, color| {
        let at = px((SIZE - SIGN) / 2.0);
        div().absolute().left(at).top(at).size(px(SIGN)).text_color(color).child(Icon::new(icon).size(px(SIGN)))
    };
    let lit = |color: Hsla| mark().rounded_full().bg(color);
    match state {
        AgentState::Idle => mark().rounded_full().border(px(1.5)).border_color(tones.idle),
        AgentState::Done => mark().child(sign(IconName::Check, tones.done.light)),
        AgentState::Failed => mark().child(sign(IconName::X, tones.failed.light)),
        AgentState::Working if cx.reduce_motion() => lit(tones.works.light),
        AgentState::Working => {
            // A picture rather than a shape, since the window's scene can change how bright that is on its own. Nothing is
            // laid out or drawn anew for an agent that works.
            let light = svg().absolute().inset_0().size(px(SIZE)).text_color(tones.works.light).data(LIT);
            mark().child(light.with_timed_transformation(breath()))
        }
        AgentState::Blocked => {
            let halo = |out: f32, color: Hsla| {
                let side = px(SIZE + 2.0 * out);
                div().absolute().left(px(-out)).top(px(-out)).size(side).rounded_full().bg(color)
            };
            // Amber that is bright enough to mean that is too pale for a bright ground, so it has a dark ring there.
            let halos = if tones.dark {
                vec![halo(3.5, tones.asks.light.opacity(0.26))]
            } else {
                vec![halo(4.0, tones.asks.light.opacity(0.4)), halo(1.5, tones.asks.ink)]
            };
            mark().children(halos).child(div().relative().size_full().rounded_full().bg(tones.asks.light))
        }
    }
}

const SIZE: f32 = 8.0;
/// How large a tick is, whose lines leave most of that free.
const SIGN: f32 = 13.0;

const LIT: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><circle cx="4" cy="4" r="4"/></svg>"#;

/// How a light goes down and comes back while an agent works.
fn breath() -> TimedTransformation {
    TimedTransformation::new(Duration::from_millis(2400))
        .from(Transformation::alpha(1.0))
        .to(Transformation::alpha(0.34))
        .with_easing(Easing::EaseInOut)
        .alternate()
        // It changes too slowly for more to be seen.
        .with_max_fps(20.0)
}
