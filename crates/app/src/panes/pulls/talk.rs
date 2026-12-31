//! What is said of a pull request: its own words, comments, reviews, and conversations about lines, in the order in
//! which they came.

use casterm_git::github::{Comment, GitHub, Lines, OpinionState, Pull, Thread, Trouble};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::look;
use super::page::PullPage;
use crate::ui::{Pill, icon_button, marked, pill};
use crate::window::config::Config;
use crate::window::hub::tell_agent_near;
use crate::window::theme::ActiveTones;

/// Something in the conversation, by its place in the pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Body,
    Comment(usize),
    Review(usize),
    Thread(usize),
}

/// Something the user writes that is not about the pull request as a whole.
pub struct Writing {
    pub about: About,
    text: Entity<TextareaState>,
    _keys: Subscription,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum About {
    Lines(Lines),
    /// An answer in a conversation.
    Thread(String),
}

impl Writing {
    /// What is in it, if there is anything.
    pub fn draft(&self, cx: &App) -> Option<(About, String)> {
        let text = self.text.read(cx).value().to_string();
        (!text.trim().is_empty()).then(|| (self.about.clone(), text))
    }
}

/// How many of a conversation's lines show where the changes themselves do not.
const AROUND: usize = 5;

/// What there is in the conversation, the first at the top.
fn items(pull: &Pull) -> Vec<Item> {
    let comments = pull.comments.iter().enumerate().map(|(at, comment)| (comment.created, Item::Comment(at)));
    // One that says nothing as a whole is only what holds its comments on lines.
    let says = |state, body: &str| match state {
        OpinionState::Pending => false,
        OpinionState::Commented => !body.trim().is_empty(),
        _ => true,
    };
    let reviews = pull.reviews.iter().enumerate().filter(|(_, review)| says(review.state, &review.body));
    let reviews = reviews.map(|(at, review)| (review.sent.unwrap_or_default(), Item::Review(at)));
    let threads = pull.threads.iter().enumerate();
    let threads = threads.filter_map(|(at, thread)| Some((thread.comments.first()?.created, Item::Thread(at))));
    let mut items: Vec<(u64, Item)> = comments.chain(reviews).chain(threads).collect();
    items.sort_by_key(|(time, _)| *time);
    std::iter::once(Item::Body).chain(items.into_iter().map(|(_, item)| item)).collect()
}

/// Markdown as it is read, without what its author hid in it.
fn as_read(markdown: &str) -> String {
    let (mut read, mut rest) = (String::new(), markdown);
    while let Some((before, hidden)) = rest.split_once("<!--") {
        read.push_str(before);
        rest = hidden.split_once("-->").map_or("", |(_, after)| after);
    }
    read.push_str(rest);
    read.trim().to_owned()
}

/// The end of a hunk, which is what a conversation is about.
fn last_lines(hunk: &str) -> impl Iterator<Item = &str> {
    let count = hunk.lines().count().saturating_sub(1);
    hunk.lines().skip(1 + count.saturating_sub(AROUND))
}

/// Where a conversation is, as a place in a file.
fn place(thread: &Thread) -> String {
    let line = thread.line.or(thread.first_line);
    line.map_or_else(|| thread.path.clone(), |line| format!("{}:{line}", thread.path))
}

fn document(id: String, markdown: &str, cx: &App) -> impl IntoElement + use<> {
    marked(SharedString::from(id), as_read(markdown), cx).selectable(true)
}

impl PullPage {
    /// Brings the conversation to what is said by now, and leaves the user where they read.
    pub fn lay_out(&mut self, pull: &Pull) {
        self.talk = items(pull);
        if self.scroll.item_count() == self.talk.len() {
            self.scroll.remeasure();
            return;
        }
        let top = self.scroll.logical_scroll_top();
        self.scroll.reset(self.talk.len());
        if top.item_ix < self.talk.len() {
            self.scroll.scroll_to(top);
        }
    }

    pub fn render_talk(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = cx.processor(|this, index: usize, _, cx| {
            let (Some(page), Some(item)) = (this.page.clone(), this.talk.get(index).copied()) else {
                return div().into_any_element();
            };
            let content = this.render_item(&page.pull, item, cx);
            div().w_full().px(px(15.0)).pb(px(14.0)).child(div().max_w(px(860.0)).child(content)).into_any_element()
        });
        list(self.scroll.clone(), item).size_full()
    }

    fn render_item(&self, pull: &Pull, item: Item, cx: &mut Context<Self>) -> AnyElement {
        let ink = cx.tones().ink;
        match item {
            Item::Body if as_read(&pull.body).is_empty() => {
                div().text_color(ink.faint).child("It has no description").into_any_element()
            }
            Item::Body => document(format!("body-{}", pull.number), &pull.body, cx).into_any_element(),
            Item::Comment(at) => match pull.comments.get(at) {
                Some(comment) => self.render_comment(comment, cx).into_any_element(),
                None => div().into_any_element(),
            },
            Item::Review(at) => {
                let Some(review) = pull.reviews.get(at) else { return div().into_any_element() };
                let words = match review.state {
                    OpinionState::Approved => "approved it",
                    OpinionState::ChangesRequested => "asked for changes",
                    OpinionState::Dismissed => "had a word on it, which counts no more",
                    OpinionState::Commented | OpinionState::Pending => "looked at it",
                };
                let sign = look::of_opinion(review.state, cx);
                let sign = sign.unwrap_or_else(|| Icon::new(IconName::Eye).size(px(14.0)).text_color(ink.faint));
                let body = (!as_read(&review.body).is_empty()).then(|| document(review.id.clone(), &review.body, cx));
                v_flex()
                    .gap(px(5.0))
                    .child(
                        h_flex()
                            .gap(px(7.0))
                            .child(sign)
                            .child(div().font_weight(FontWeight::MEDIUM).child(review.author.clone()))
                            .child(div().text_color(ink.soft).child(words))
                            .children(review.sent.map(|sent| div().text_color(ink.faint).child(look::ago(sent)))),
                    )
                    .children(body)
                    .into_any_element()
            }
            Item::Thread(at) => match pull.threads.get(at) {
                Some(thread) => self.render_thread(thread, false, cx).into_any_element(),
                None => div().into_any_element(),
            },
        }
    }

    fn render_comment(&self, comment: &Comment, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let id = comment.id.clone();
        let unsent = comment.is_unsent().then(|| {
            h_flex().gap(px(4.0)).child(div().text_color(cx.tones().modified).child("not sent yet")).child(
                icon_button(SharedString::from(format!("take-back-{id}")), IconName::X, "Take it back")
                    .size(px(20.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.act("Taking it back", cx, move |github, _| github.take_back(&id), |_, _| ());
                    })),
            )
        });
        v_flex()
            .gap(px(3.0))
            .child(
                h_flex()
                    .gap(px(7.0))
                    .child(div().font_weight(FontWeight::MEDIUM).child(comment.author.clone()))
                    .child(div().text_color(tones.ink.faint).child(look::ago(comment.created)))
                    .children(unsent),
            )
            .child(document(comment.id.clone(), &comment.body, cx))
    }

    /// A conversation about lines, which come with it where it does not stand below them.
    pub fn render_thread(
        &self,
        thread: &Thread,
        is_in_place: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let id = thread.id.clone();
        let is_folded = thread.resolved && !self.unfolded.contains(&id);
        let turns = id.clone();
        let fold = thread.resolved.then(|| {
            let first = thread.comments.first().map(|first| {
                let line = as_read(&first.body).lines().next().unwrap_or_default().to_owned();
                format!("{}: {line}", first.author)
            });
            h_flex()
                .id(SharedString::from(format!("fold-{id}")))
                .gap(px(7.0))
                .text_color(tones.ink.faint)
                .child(Icon::new(IconName::Check).flex_none().size(px(13.0)))
                .child(div().flex_none().child("Resolved"))
                .when(is_folded, |row| row.child(div().min_w_0().truncate().children(first)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.unfolded.remove(&turns) {
                        this.unfolded.insert(turns.clone());
                    }
                    this.scroll.remeasure();
                    cx.notify();
                }))
        });
        let around = (!is_in_place && !is_folded).then(|| {
            let hunk = thread.comments.first().map(|first| first.hunk.clone()).unwrap_or_default();
            let tones = cx.tones();
            let lines = last_lines(&hunk).map(|line| {
                let color = match line.chars().next() {
                    Some('+') => tones.done.ink.opacity(0.13),
                    Some('-') => tones.failed.ink.opacity(0.13),
                    _ => transparent_black(),
                };
                div().px(px(9.0)).bg(color).truncate().child(line.replace('\t', "    "))
            });
            v_flex()
                .py(px(6.0))
                .overflow_hidden()
                .rounded(px(8.0))
                .bg(tones.hollow)
                .font_family(cx.global::<Config>().window.font.clone())
                .text_size(px(12.0))
                .children(lines.collect::<Vec<_>>())
        });
        let (path, is_there) = (thread.clone(), thread.line.is_some());
        let head = (!is_in_place).then(|| {
            h_flex()
                .id(SharedString::from(format!("place-{id}")))
                .gap(px(7.0))
                .text_color(tones.ink.soft)
                .child(Icon::new(IconName::MessageSquareCode).flex_none().size(px(14.0)).text_color(tones.ink.faint))
                .child(div().min_w_0().truncate().child(place(thread)))
                .children(
                    thread
                        .outdated
                        .then(|| div().flex_none().text_color(tones.ink.faint).child("the lines are others by now")),
                )
                .when(is_there, |head| {
                    head.hover(|head| head.text_color(tones.ink.text))
                        .on_click(cx.listener(move |this, _, _, cx| this.show_lines(&path, cx)))
                })
        });
        let comments: Vec<_> =
            thread.comments.iter().filter(|_| !is_folded).map(|comment| self.render_comment(comment, cx)).collect();
        let answer = self.writings.iter().find(|writing| writing.about == About::Thread(id.clone()));
        let answer = answer.filter(|_| !is_folded).map(|writing| self.render_writing(writing, cx).into_any_element());
        let acts = (!is_folded && answer.is_none()).then(|| self.render_acts(thread, cx));
        v_flex()
            .gap(px(8.0))
            .when(is_in_place, |it| {
                it.px(px(13.0)).py(px(10.0)).my(px(4.0)).mx(px(8.0)).rounded(px(10.0)).bg(tones.over)
            })
            .children(head)
            .children(fold)
            .children(around)
            .children(comments)
            .children(answer)
            .children(acts)
    }

    fn render_acts(&self, thread: &Thread, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let named = |name: &str| SharedString::from(format!("{name}-{}", thread.id));
        let (id, resolved) = (thread.id.clone(), thread.resolved);
        let reply = thread.may_reply.then(|| {
            pill(named("reply"), "Reply", Pill::Soft).on_click(cx.listener(move |this, _, window, cx| {
                this.write(About::Thread(id.clone()), window, cx);
            }))
        });
        let id = thread.id.clone();
        let may_turn = if resolved { thread.may_reopen } else { thread.may_resolve };
        let resolve = may_turn.then(|| {
            pill(named("resolve"), if resolved { "Open it again" } else { "Resolve" }, Pill::Soft).on_click(
                cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    let doing = if resolved { "Opening it again" } else { "Resolving" };
                    this.act(doing, cx, move |github, _| github.resolve(&id, !resolved), |_, _| ());
                }),
            )
        });
        let (pane, words) = (self.pane, self.words_of(thread));
        let send = pill(named("send"), "Send to the agent", Pill::Soft)
            .on_click(move |_, _, cx| tell_agent_near(pane, words.clone(), cx));
        h_flex().gap(px(6.0)).children(reply).children(resolve).child(send)
    }

    /// A conversation as an agent reads it.
    fn words_of(&self, thread: &Thread) -> String {
        let number = self.page.as_ref().map(|page| page.pull.number).unwrap_or_default();
        let hunk = thread.comments.first().map(|first| last_lines(&first.hunk).collect::<Vec<_>>().join("\n"));
        let said = thread.comments.iter().map(|comment| format!("{}: {}\n", comment.author, as_read(&comment.body)));
        let said: String = said.collect();
        let place = place(thread);
        format!(
            "A review of pull request #{number} says of {place}\n```diff\n{}\n```\n{said}",
            hunk.unwrap_or_default()
        )
    }

    /// Gives the user a place to write something in, or goes to the one there is for it.
    pub fn write(&mut self, about: About, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(there) = self.writings.iter().find(|writing| writing.about == about) {
            return there.text.update(cx, |text, cx| text.focus(window, cx));
        }
        let text = self.add_writing(about, String::new(), window, cx);
        text.update(cx, |text, cx| text.focus(window, cx));
        self.scroll.remeasure();
        cx.notify();
    }

    pub fn add_writing(
        &mut self,
        about: About,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TextareaState> {
        let placeholder = if matches!(about, About::Lines(_)) { "Say something about these lines" } else { "Answer" };
        let text = cx.new(|cx| {
            let field = TextareaState::new(window, cx).auto_grow(2, 14).default_value(text);
            field.placeholder(placeholder)
        });
        let keys = cx.subscribe(&text, |this, text, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => {
                let at = this.writings.iter().position(|writing| writing.text == text);
                at.into_iter().for_each(|at| this.send_writing(at, false, cx));
            }
            _ => this.keep(cx),
        });
        self.writings.push(Writing { about, text: text.clone(), _keys: keys });
        text
    }

    /// Lets go of something that is sent, or that the user takes back.
    fn drop_writing(&mut self, about: &About, cx: &mut Context<Self>) {
        self.writings.retain(|writing| writing.about != *about);
        self.scroll.remeasure();
        self.keep(cx);
    }

    /// Sends something about lines: at once, or with the review.
    fn send_writing(&mut self, at: usize, in_review: bool, cx: &mut Context<Self>) {
        let writing = &self.writings[at];
        let (about, body) = (writing.about.clone(), writing.text.read(cx).value().trim().to_owned());
        if body.is_empty() {
            return;
        }
        let sent = (about.clone(), body.clone());
        let work = move |github: &GitHub, pull: &Pull| -> Result<(), Trouble> {
            match &about {
                About::Lines(lines) => github.comment_on(pull, lines, &body, in_review),
                About::Thread(thread) => github.reply(pull, thread, &body),
            }
        };
        self.act("Sending", cx, work, move |this, cx| {
            let (about, sent) = &sent;
            let there = this.writings.iter().find(|writing| writing.about == *about);
            // What was written meanwhile is not sent.
            if there.is_some_and(|there| there.text.read(cx).value().trim() == sent) {
                this.drop_writing(about, cx);
            }
        });
    }

    pub fn render_writing(&self, writing: &Writing, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let is_empty = writing.text.read(cx).value().trim().is_empty();
        let has_begun = self.page.as_ref().is_some_and(|page| page.pull.has_begun());
        let of = writing.about.clone();
        let button = |words: &'static str, in_review: bool, kind: Pill| {
            let of = of.clone();
            let button = pill(words, words, kind).on_click(cx.listener(move |this, _, _, cx| {
                let at = this.writings.iter().position(|writing| writing.about == of);
                at.into_iter().for_each(|at| this.send_writing(at, in_review, cx));
            }));
            div().opacity(if is_empty { 0.45 } else { 1.0 }).child(button)
        };
        // Once a review is begun, GitHub takes nothing past it.
        let buttons = match (&writing.about, has_begun) {
            (_, true) => vec![button("Add to the review", true, Pill::Main)],
            (About::Lines(_), false) => {
                vec![button("Comment", false, Pill::Main), button("Begin a review with it", true, Pill::Soft)]
            }
            (About::Thread(_), false) => vec![button("Reply", false, Pill::Main)],
        };
        let of = writing.about.clone();
        let leave =
            pill("leave", "Cancel", Pill::Soft).on_click(cx.listener(move |this, _, _, cx| this.drop_writing(&of, cx)));
        v_flex()
            .gap(px(7.0))
            .child(
                div()
                    .rounded(px(9.0))
                    .bg(tones.hollow)
                    .px(px(3.0))
                    .child(Textarea::new(&writing.text).text_color(cx.tones().ink.text).appearance(false)),
            )
            .child(h_flex().gap(px(6.0)).children(buttons).child(leave))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::page::tests::pull;
    use super::{Item, as_read, items, last_lines};

    #[test]
    fn what_is_said_comes_in_its_order_without_reviews_that_only_hold_comments() {
        let comment = |id: &str, time: &str, state: &str| json!({ "id": id, "author": { "login": "bob" }, "body": "Why?", "created": time, "hunk": "@@", "state": state });
        let review = |id: &str, time: &str, state: &str, body: &str| json!({ "id": id, "author": null, "body": body, "state": state, "sent": time });
        let (one, two, three) = ("2026-12-27T11:00:00Z", "2026-12-27T12:00:00Z", "2026-12-27T13:00:00Z");
        let thread = json!({
            "id": "T", "resolved": false, "outdated": false, "path": "a.rs", "line": 3, "first_line": 3, "side": "RIGHT",
            "may_reply": true, "may_resolve": true, "may_reopen": false,
            "comments": { "nodes": [comment("t1", two, "SUBMITTED"), comment("t2", three, "PENDING")] },
        });
        let reviews = json!({ "nodes": [
            review("r1", two, "COMMENTED", ""), review("r2", three, "APPROVED", ""), review("r3", one, "PENDING", "Hm"),
        ] });
        let said = pull(json!({
            "comments": { "nodes": [comment("c1", one, "")] }, "reviews": reviews, "threads": { "nodes": [thread] },
        }));
        assert_eq!(items(&said), [Item::Body, Item::Comment(0), Item::Thread(0), Item::Review(1)]);
        assert_eq!(said.unsent(), 1);
        assert_eq!(said.reviews[0].author, "ghost");
    }

    #[test]
    fn what_an_author_hides_is_not_read() {
        assert_eq!(as_read("<!-- what is\nasked --> Why\n<!-- a --> not<!-- b"), "Why\n not");
        assert_eq!(as_read("<!-- nothing -->\n"), "");
    }

    #[test]
    fn a_conversation_comes_with_the_last_lines_before_it() {
        let hunk = "@@ -1,2 +1,8 @@ fn a\n 1\n 2\n+3\n+4\n+5\n+6\n+7";
        assert_eq!(last_lines(hunk).collect::<Vec<_>>(), ["+3", "+4", "+5", "+6", "+7"]);
        assert_eq!(last_lines("@@ -1 +1 @@\n+1").collect::<Vec<_>>(), ["+1"]);
        assert_eq!(last_lines("").count(), 0);
    }
}
