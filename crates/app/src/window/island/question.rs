//! What has to be known before something goes on, such as what becomes of text that cannot be saved.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::faces::{card, headline};
use super::{Island, Opened};
use crate::ui::{Pill, pill};
use crate::window::commands::ISLAND;
use crate::window::light::glow;
use crate::window::theme::ActiveTones;

pub struct Question {
    question: SharedString,
    detail: SharedString,
    choices: Cow<'static, [&'static str]>,
    /// The one Enter takes at first, and the one it takes now that the user may have gone to another.
    usual: usize,
    chosen: usize,
    choose: flume::Sender<usize>,
    /// When it came, or the user last typed something that is no answer to it.
    since: Instant,
}

impl Question {
    /// Whether something would be gone for good, so that Enter leaves everything as it is.
    pub fn is_about_loss(&self) -> bool {
        self.usual == self.choices.len()
    }
}

/// Whoever goes on typing has not seen it yet, and their Enter is meant for what they were typing into.
const READ_AFTER: Duration = Duration::from_millis(300);
/// What leaves everything as it is.
const LEAVE: &str = "Cancel";

/// Asks the user what to do, and answers with the place of what they chose, or with `None` when they leave everything as
/// it is. Enter does the first, once the user can have read what they are asked.
pub fn ask_which<D: Into<SharedString>, C: Into<Cow<'static, [&'static str]>>>(
    question: String,
    detail: D,
    choices: C,
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<usize>> + use<D, C> {
    ask(question, detail.into(), choices.into(), 0, window, cx)
}

/// Asks before something is gone for good, such as data: Enter leaves it there.
pub fn ask_before_loss(
    question: String,
    detail: String,
    choices: &'static [&'static str],
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<usize>> + use<> {
    ask(question, detail.into(), choices.into(), choices.len(), window, cx)
}

fn ask(
    question: String,
    detail: SharedString,
    choices: Cow<'static, [&'static str]>,
    usual: usize,
    window: &mut Window,
    cx: &mut App,
) -> impl Future<Output = Option<usize>> + use<> {
    let (choose, chosen) = flume::bounded(1);
    if let Some(island) = super::of(window, cx) {
        let question =
            Question { question: question.into(), detail, choices, usual, chosen: usual, choose, since: now(cx) };
        island.update(cx, |island, cx| island.open(Opened::Question(question), window, cx));
    }
    // A question that is closed otherwise lets go of `choose`.
    async move { chosen.recv_async().await.ok() }
}

impl Question {
    pub fn render(&self, focus: &FocusHandle, cx: &mut Context<Island>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let buttons = self.choices.iter().copied().chain([LEAVE]).enumerate().map(|(index, words)| {
            let kind = if index == self.usual { Pill::Main } else { Pill::Soft };
            let button = pill(words, words, kind)
                .large()
                .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)));
            let ring = vec![glow(tones.accent.opacity(0.8), 0.0, 2.0)];
            let is_other = index == self.chosen && index != self.usual;
            div().rounded_full().when(is_other, |it| it.shadow(ring)).child(button)
        });
        card(px(480.0))
            .key_context(ISLAND)
            .track_focus(focus)
            .on_key_down(cx.listener(Island::key_in_question))
            .child(headline(self.question.clone()).mt(px(3.0)))
            .child(div().mb(px(13.0)).text_color(tones.ink.soft).child(self.detail.clone()))
            .child(h_flex().gap(px(7.0)).children(buttons.collect::<Vec<_>>()))
    }
}

impl Island {
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Opened::Question(question)) = &self.opened
            && index < question.choices.len()
        {
            let _ = question.choose.try_send(index);
        }
        self.close(window, cx);
    }

    fn key_in_question(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Opened::Question(question)) = &mut self.opened else { return };
        let (last, now) = (question.choices.len(), now(cx));
        let is_read = now.duration_since(question.since) >= READ_AFTER;
        let step = |by: usize| (question.chosen + by) % (last + 1);
        match (event.keystroke.key.as_str(), event.keystroke.modifiers.shift) {
            ("enter", _) if is_read => {
                let chosen = question.chosen;
                self.choose(chosen, window, cx);
            }
            ("escape", _) => self.close(window, cx),
            ("tab", false) | ("right", _) => question.chosen = step(1),
            ("tab", true) | ("left", _) => question.chosen = step(last),
            ("enter", _) => question.since = now,
            _ => {
                question.since = now;
                return;
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}

/// The time as tests have it too.
fn now(cx: &App) -> Instant {
    cx.background_executor().now()
}
