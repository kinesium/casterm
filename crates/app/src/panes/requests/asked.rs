//! What agents want to send that waits for the user's word.

use std::time::{Duration, Instant};

use casterm_proto::Request;
use casterm_proto::http::{Details, Exchange, Outcome};
use casterm_proto::request::Exchanging;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::RequestsPane;
use crate::ui::{Pill, pill};
use crate::window::agents;
use crate::window::config::Config;
use crate::window::hub::{ask, request, state};
use crate::window::theme::ActiveTones;

/// A question that is there for less than this has not been read.
const READ_AFTER: Duration = Duration::from_millis(600);
/// Longer requests are cut in what asks about them.
const MOST_LINES: usize = 14;

impl RequestsPane {
    /// Finds out what is in the requests that wait for the user.
    pub fn follow_questions(&mut self, cx: &mut Context<Self>) {
        let waits = self.exchanges.sent.iter().filter(|it| it.outcome == Outcome::Waits).map(|it| it.id);
        let waits: Vec<u64> = waits.collect();
        self.questions.retain(|id, _| waits.contains(id));
        for id in waits.into_iter().filter(|id| !self.questions.contains_key(id)) {
            let asked = ask(Request::Exchange { root: self.root.clone(), action: Exchanging::Details { id } }, cx);
            cx.spawn(async move |this, cx| {
                let details = asked.await.ok().and_then(|details| serde_json::from_value::<Details>(details).ok());
                let _ = this.update(cx, |this, cx| {
                    this.questions.entry(id).or_insert_with(|| (details.unwrap_or_default(), Instant::now()));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn decide(&mut self, id: u64, agrees: bool, cx: &mut Context<Self>) {
        // A click that was on its way when the question came was for something else.
        if self.questions.get(&id).is_some_and(|(_, since)| since.elapsed() > READ_AFTER) {
            self.questions.remove(&id);
            request(Request::Exchange { root: self.root.clone(), action: Exchanging::Decide { id, agrees } }, cx);
        }
    }

    /// What agents want to send, each with all that is in it.
    pub fn render_questions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tones = *cx.tones();
        let state = state(cx);
        let question = |exchange: &Exchange| {
            let id = exchange.id;
            let (details, _) = self.questions.get(&id)?;
            let headers = details.sent.iter().map(|(name, value)| format!("{name}: {value}"));
            let body = details.sent_body.iter().flat_map(|body| std::iter::once("").chain(body.lines()));
            let lines: Vec<String> = std::iter::once(format!("{} {}", exchange.method, exchange.url))
                .chain(headers)
                .chain(body.map(str::to_owned))
                .collect();
            let more = lines.len().saturating_sub(MOST_LINES);
            let more =
                (more > 0).then(|| div().text_color(tones.ink.faint).child(format!("and {more} more lines, below")));
            let agent = exchange.agent.and_then(|pane| state.panes.get(&pane)?.agent.as_ref());
            let who = agent.map_or_else(|| "An agent".into(), agents::name);
            let answer = |words: &'static str, kind, agrees: bool| {
                pill((words, id as usize), words, kind)
                    .on_click(cx.listener(move |this, _, _, cx| this.decide(id, agrees, cx)))
            };
            let of = exchange.of.clone();
            let within = exchange.environment.as_ref().map(|name| format!(" in {name}")).unwrap_or_default();
            let request = v_flex()
                .font_family(cx.global::<Config>().window.font.clone())
                .text_size(px(12.5))
                .text_color(tones.ink.soft)
                .children(lines.into_iter().take(MOST_LINES).map(|line| div().min_h(px(17.0)).child(line)));
            let card = v_flex()
                .id(("asks", id as usize))
                .flex_none()
                .mx(px(10.0))
                .mb(px(8.0))
                .p(px(12.0))
                .gap(px(9.0))
                .rounded(px(10.0))
                .bg(tones.asks.light.opacity(0.13))
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("{who} wants to send this{within}")))
                .child(request)
                .children(more)
                .child(h_flex().gap(px(6.0)).child(answer("Send it", Pill::Lit, true)).child(answer(
                    "Refuse",
                    Pill::Soft,
                    false,
                )))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shows_list = false;
                    this.view = super::View::Sent;
                    this.choose(of.clone(), cx);
                }));
            Some(card.into_any_element())
        };
        self.exchanges.sent.iter().filter(|it| it.outcome == Outcome::Waits).filter_map(question).collect()
    }
}
