//! What agents ask the databases, as the user sees it: each statement with its rows, and those that wait for a word.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use casterm_proto::Request;
use casterm_proto::database::{Asked, Outcome, Rows};
use casterm_proto::request::Data;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;

use super::{DatabasePane, View, first_lines, rows_of};
use crate::ui::{Pill, nothing, pill};
use crate::window::agents;
use crate::window::hub::{Hub, fail, request, state};
use crate::window::theme::ActiveTones;

/// A question that is there for less than this has not been read.
const READ_AFTER: Duration = Duration::from_millis(600);
/// Longer statements are cut in what asks about them.
const MOST_LINES: usize = 12;

impl DatabasePane {
    /// What agents asked of this project's databases.
    pub fn asked<'a>(&self, all: &'a [Asked]) -> impl DoubleEndedIterator<Item = &'a Asked> + use<'a> {
        let root = self.root.clone();
        all.iter().filter(move |asked| asked.root == root)
    }

    /// Follows what agents ask, as long as the user has not chosen anything else to look at.
    pub fn follow_agents(&mut self, all: &[Asked], cx: &mut Context<Self>) {
        let now = Instant::now();
        let waits = self.asked(all).filter(|asked| asked.outcome == Outcome::Waits).map(|asked| asked.id);
        let waits: HashSet<u64> = waits.collect();
        self.seen.retain(|id, _| waits.contains(id));
        for id in waits {
            self.seen.entry(id).or_insert(now);
        }
        let mut asked = self.asked(all).rev().map(|asked| (asked.id, asked.outcome.clone()));
        let (last, before) = (asked.next(), asked.next().map(|(id, _)| id));
        let follows = |id: u64| match self.view {
            View::Nothing => true,
            // An earlier one is there because the user went back to it.
            View::Asked(shown) => shown == id || Some(shown) == before,
            View::Table(..) | View::Console => false,
        };
        if let Some((id, outcome)) = last
            && follows(id)
        {
            let is_new = self.view != View::Asked(id);
            self.view = View::Asked(id);
            if is_new || self.shown.is_none() && matches!(outcome, Outcome::Rows { .. }) {
                self.show_asked(id, cx);
            }
        }
        cx.notify();
    }

    pub fn show_asked(&mut self, id: u64, cx: &mut Context<Self>) {
        (self.view, self.shown, self.failed) = (View::Asked(id), None, None);
        self.clear_grid(cx);
        let all = Hub::of(cx).read(cx).queries.clone();
        let Some(asked) = all.iter().find(|asked| asked.id == id) else { return };
        match &asked.outcome {
            Outcome::Failed { error } => self.failed = Some(error.clone().into()),
            Outcome::Rows { .. } => {
                let rows = self.ask::<Rows>(Data::Asked { id }, cx);
                cx.spawn(async move |this, cx| {
                    let rows = rows.await;
                    let _ = this.update(cx, |this, cx| match rows {
                        Ok(mut rows) if this.view == View::Asked(id) => {
                            // They are what the agent got, and not a place to go on from.
                            (rows.has_more, rows.source) = (false, None);
                            this.show_rows(String::new(), rows, cx);
                            cx.notify();
                        }
                        Ok(_) => {}
                        Err(error) => this.failed = Some(error.into()),
                    });
                })
                .detach();
            }
            _ => {}
        }
        cx.notify();
    }

    fn decide(&mut self, id: u64, agrees: bool, cx: &mut Context<Self>) {
        // A click that was on its way when the question came was for something else.
        if self.seen.get(&id).is_some_and(|since| since.elapsed() > READ_AFTER) {
            self.seen.remove(&id);
            request(Request::Data { root: self.root.clone(), on: None, action: Data::Decide { id, agrees } }, cx);
        }
    }

    pub fn open_to_agents(&mut self, is_open: bool, cx: &mut Context<Self>) {
        let opened = self.ask::<Value>(Data::OpenToAgents { is_open }, cx);
        cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| match opened {
                Ok(_) => this.load(cx),
                Err(error) => fail(error, cx),
            });
        })
        .detach();
    }

    /// What agents want to change, each with the SQL that would do it.
    pub fn render_questions(&self, all: &[Asked], cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tones = *cx.tones();
        let state = state(cx);
        let question = |asked: &Asked| {
            let id = asked.id;
            let agent = asked.agent.and_then(|pane| state.panes.get(&pane)?.agent.as_ref());
            let who = agent.map_or_else(|| "An agent".into(), agents::name);
            let answer = |words: &'static str, kind, agrees: bool| {
                pill((words, id as usize), words, kind)
                    .on_click(cx.listener(move |this, _, _, cx| this.decide(id, agrees, cx)))
            };
            v_flex()
                .flex_none()
                .mx(px(10.0))
                .mb(px(8.0))
                .p(px(12.0))
                .gap(px(9.0))
                .rounded(px(10.0))
                .bg(tones.asks.light.opacity(0.13))
                .child(div().font_weight(FontWeight::MEDIUM).child(format!("{who} wants to change {}", asked.database)))
                .child(self.render_sql(first_lines(&asked.sql, MOST_LINES), cx))
                .child(h_flex().gap(px(6.0)).child(answer("Run it", Pill::Lit, true)).child(answer(
                    "Refuse",
                    Pill::Soft,
                    false,
                )))
                .into_any_element()
        };
        self.asked(all).filter(|asked| asked.outcome == Outcome::Waits).map(question).collect()
    }

    pub fn render_asked(&self, asked: Option<&Asked>, cx: &mut Context<Self>) -> AnyElement {
        let Some(asked) = asked else { return nothing("This is not kept any more", cx).into_any_element() };
        // What it is stands with the question already.
        if asked.outcome == Outcome::Waits {
            return nothing("It runs once you agree", cx).into_any_element();
        }
        let sql = asked.sql.clone();
        let words = match &asked.outcome {
            Outcome::Waits | Outcome::Runs => "runs".into(),
            Outcome::Rows { count, has_more: true } => format!("the first {count} rows"),
            Outcome::Rows { count, .. } => rows_of(*count as usize),
            Outcome::Changed { rows } => format!("changed {}", rows_of(*rows as usize)),
            Outcome::Failed { .. } => "failed".into(),
            Outcome::Refused { by_user: true } => "you refused it".into(),
            Outcome::Refused { .. } => "the agent waited no more".into(),
        };
        let take = pill("take", "Open in SQL", Pill::Soft).on_click(cx.listener(move |this, _, window, cx| {
            this.show_console(window, cx);
            if let Some(console) = &this.console {
                console.add(&sql, window, cx);
            }
        }));
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .flex_none()
                    .max_h(relative(0.4))
                    .px(px(14.0))
                    .pb(px(10.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("statement")
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(self.render_sql(asked.sql.clone(), cx)),
                    )
                    .child(
                        h_flex().flex_none().gap(px(8.0)).child(take).child(
                            div().text_color(cx.tones().ink.faint).child(format!("{}: {words}", asked.database)),
                        ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(self.render_rows(cx)))
            .children(self.render_whole(cx))
            .into_any_element()
    }
}
