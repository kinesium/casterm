//! What a pull request says of itself, as it is opened from a branch or put in other words.

use casterm_git::Commit;
use casterm_git::github::{GitHub, Words};
use gpui_kit::assets::IconName;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::drafts::{Drafts, New};
use crate::ui::{Pill, bar, icon_button, pill};
use crate::window::hub::{fail, tell};
use crate::window::island::Note;
use crate::window::theme::ActiveTones;

pub struct Form {
    github: GitHub,
    purpose: Purpose,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    base: Entity<InputState>,
    is_draft: bool,
    /// The commits a new one would have, and how many files have changes that are in none.
    commits: Vec<Commit>,
    changes: usize,
    is_busy: bool,
    /// What was put into it, which other words may replace as long as the user has written none.
    offered: Words,
    _read: Task<()>,
    _act: Task<()>,
    _subscriptions: [Subscription; 3],
}

enum Purpose {
    /// Opens one from a branch of the checkout. What is written for it is kept until it is.
    Open {
        branch: String,
        drafts: Entity<Drafts>,
    },
    Reword {
        number: u64,
    },
}

/// How the user is done with it.
pub enum Done {
    Opened(u64),
    Reworded,
    Left,
}

impl EventEmitter<Done> for Form {}

/// Commits that are listed by their first lines.
const LISTED: usize = 12;

impl Form {
    /// The form for a new one from a branch, as it was left the last time.
    pub fn to_open(
        github: GitHub,
        branch: String,
        base: String,
        drafts: Entity<Drafts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let left = drafts.read(cx).of_branch(&branch);
        let is_draft = left.as_ref().is_some_and(|left| left.is_draft);
        let words = left.map_or_else(|| Words { base, ..Words::default() }, |left| left.words);
        let purpose = Purpose::Open { branch, drafts };
        let mut form = Self { is_draft, ..Self::new(github, purpose, words, window, cx) };
        // What was left there is the user's own, and what the commits say does not replace it.
        form.offered = Words::default();
        form.read(window, cx);
        form
    }

    pub fn to_reword(github: GitHub, number: u64, words: Words, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new(github, Purpose::Reword { number }, words, window, cx)
    }

    fn new(github: GitHub, purpose: Purpose, words: Words, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let offered = words.clone();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("What it does").default_value(words.title));
        let body = cx.new(|cx| {
            let body = TextareaState::new(window, cx).auto_grow(8, 26).default_value(words.body);
            body.placeholder("Why, and what to look at. Markdown.")
        });
        let base = cx.new(|cx| InputState::new(window, cx).default_value(words.base));
        let sends = |event: &InputEvent| matches!(event, InputEvent::PressEnter { secondary: true, .. });
        let subscriptions = [
            cx.subscribe(&title, move |this, _, event, cx| if sends(event) { this.send(cx) } else { this.keep(cx) }),
            cx.subscribe(&body, move |this, _, event, cx| if sends(event) { this.send(cx) } else { this.keep(cx) }),
            // Another base has other commits before it.
            cx.subscribe_in(&base, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.read(window, cx);
                }
            }),
        ];
        Self {
            github,
            purpose,
            title,
            body,
            base,
            is_draft: false,
            commits: Vec::new(),
            changes: 0,
            is_busy: false,
            offered,
            _read: Task::ready(()),
            _act: Task::ready(()),
            _subscriptions: subscriptions,
        }
    }

    /// The branch it is about to be opened from.
    pub fn branch(&self) -> Option<&str> {
        if let Purpose::Open { branch, .. } = &self.purpose { Some(branch) } else { None }
    }

    /// Keeps what the user has written for a new one.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if let Purpose::Open { branch, drafts } = &self.purpose {
            let words = self.words(cx);
            let is_own = (&words.title, &words.body) != (&self.offered.title, &self.offered.body);
            let new = is_own.then_some(New { words, is_draft: self.is_draft });
            drafts.update(cx, |drafts, cx| drafts.keep_new(branch, new, cx));
        }
        cx.notify();
    }

    /// Reads which commits would go in, and begins with their words until the user has some.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Purpose::Open { branch, .. } = &self.purpose else { return };
        let (github, branch, base) = (self.github.clone(), branch.clone(), self.base.read(cx).value().to_string());
        let reading = cx.background_spawn(async move {
            let changes = github.repo.status().map(|status| status.changes.len()).unwrap_or_default();
            (github.opening(&branch, base.trim()), changes)
        });
        self._read = cx.spawn_in(window, async move |this, cx| {
            let (opening, changes) = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                (this.commits, this.changes) = (opening.commits, changes);
                let now = this.words(cx);
                if (now.title, now.body) == (this.offered.title.clone(), this.offered.body.clone()) {
                    this.offered = opening.words;
                    let Words { title, body, .. } = this.offered.clone();
                    this.title.update(cx, |input, cx| input.set_value(title, window, cx));
                    this.body.update(cx, |input, cx| input.set_value(body, window, cx));
                }
                cx.notify();
            });
        });
    }

    fn words(&self, cx: &App) -> Words {
        let text = |text: SharedString| text.trim().to_owned();
        let (title, base) = (text(self.title.read(cx).value()), text(self.base.read(cx).value()));
        Words { title, body: self.body.read(cx).value().to_string(), base }
    }

    fn may_send(&self, cx: &App) -> bool {
        let Words { title, base, .. } = self.words(cx);
        !self.is_busy && !title.is_empty() && !base.is_empty()
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        if !self.may_send(cx) {
            return;
        }
        self.is_busy = true;
        cx.notify();
        let (github, words, is_draft) = (self.github.clone(), self.words(cx), self.is_draft);
        let sending = match &self.purpose {
            Purpose::Open { branch, .. } => {
                let branch = branch.clone();
                cx.background_spawn(async move { github.open(&branch, &words, is_draft).map(Done::Opened) })
            }
            Purpose::Reword { number } => {
                let number = *number;
                cx.background_spawn(async move { github.reword(number, &words).map(|()| Done::Reworded) })
            }
        };
        self._act = cx.spawn(async move |this, cx| {
            let sent = sending.await;
            let _ = this.update(cx, |this, cx| {
                this.is_busy = false;
                match sent {
                    Ok(done) => {
                        if let (Done::Opened(number), Purpose::Open { branch, drafts }) = (&done, &this.purpose) {
                            drafts.update(cx, |drafts, cx| drafts.keep_new(branch, None, cx));
                            tell(Note::done(format!("Opened #{number}")), cx);
                        }
                        cx.emit(done);
                    }
                    Err(trouble) => fail(trouble, cx),
                }
                cx.notify();
            });
        });
    }

    fn render_commits(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        self.branch()?;
        let ink = cx.tones().ink;
        let words = match self.commits.len() {
            0 => "No commit is on this branch that the other one does not have.".to_owned(),
            1 => "One commit goes in:".to_owned(),
            count => format!("{count} commits go in:"),
        };
        let listed = self.commits.iter().take(LISTED).map(|commit| {
            h_flex()
                .gap(px(9.0))
                .child(div().flex_none().text_color(ink.faint).child(commit.hash.chars().take(7).collect::<String>()))
                .child(div().min_w_0().truncate().child(commit.subject().to_owned()))
        });
        let more = self.commits.len().checked_sub(LISTED + 1).map(|more| format!("and {} more", more + 1));
        let left = match self.changes {
            0 => None,
            1 => Some("One file has changes that are in no commit. They stay here.".to_owned()),
            count => Some(format!("{count} files have changes that are in no commit. They stay here.")),
        };
        Some(
            v_flex()
                .gap(px(3.0))
                .text_color(ink.soft)
                .child(words)
                .children(listed)
                .children(more)
                .children(left.map(|left| div().mt(px(6.0)).child(left))),
        )
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tones = *cx.tones();
        let (title, verb) = match (&self.purpose, self.is_busy) {
            (Purpose::Open { .. }, true) => ("New pull request".to_owned(), "Opening…"),
            (Purpose::Open { .. }, false) => ("New pull request".to_owned(), "Open it"),
            (Purpose::Reword { number }, true) => (format!("#{number}"), "Saving…"),
            (Purpose::Reword { number }, false) => (format!("#{number}"), "Save"),
        };
        let field =
            |content: AnyElement| div().rounded(px(9.0)).bg(tones.hollow).px(px(4.0)).py(px(2.0)).child(content);
        let into = h_flex()
            .gap(px(8.0))
            .children(self.branch().map(|branch| div().min_w_0().truncate().child(branch.to_owned())))
            .child(div().flex_none().text_color(tones.ink.faint).child("goes into"))
            .child(
                field(Input::new(&self.base).text_color(cx.tones().ink.text).appearance(false).into_any_element())
                    .w(px(190.0)),
            );
        let draft = self.branch().is_some().then(|| {
            Checkbox::new("draft")
                .text_color(cx.tones().ink.text)
                .label("A draft, which cannot be merged yet")
                .checked(self.is_draft)
                .on_click(cx.listener(|this, is_draft: &bool, _, cx| {
                    this.is_draft = *is_draft;
                    this.keep(cx);
                }))
        });
        let may_send = self.may_send(cx);
        let send = pill("send", verb, Pill::Main).large();
        let send = if may_send { send.on_click(cx.listener(|this, _, _, cx| this.send(cx))) } else { send };
        v_flex()
            .size_full()
            .child(
                bar()
                    .child(
                        icon_button("back", IconName::ArrowLeft, "Leave it for later")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Done::Left))),
                    )
                    .child(title),
            )
            .child(
                div().id("form").flex_1().min_h_0().overflow_y_scroll().child(
                    v_flex()
                        .w_full()
                        .max_w(px(760.0))
                        .mx_auto()
                        .px(px(18.0))
                        .pb(px(24.0))
                        .gap(px(12.0))
                        .child(field(
                            Input::new(&self.title)
                                .text_color(cx.tones().ink.text)
                                .appearance(false)
                                .into_any_element(),
                        ))
                        .child(field(
                            Textarea::new(&self.body)
                                .text_color(cx.tones().ink.text)
                                .appearance(false)
                                .into_any_element(),
                        ))
                        .child(into)
                        .children(draft)
                        .children(self.render_commits(cx))
                        .child(h_flex().child(div().opacity(if may_send { 1.0 } else { 0.5 }).child(send))),
                ),
            )
    }
}
