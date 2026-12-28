//! One pull request: what it says, what is said of it, what it changes and what is checked of it, with all that can be
//! done with it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;

use casterm_git::github::{
    self, CheckState, Decision, GitHub, MergeState, Method, Page, Pull, PullState, Trouble, Verdict, When, Words,
};
use casterm_proto::request::NewReview;
use casterm_proto::{PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::diff::DiffLinePosition;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Icon, Sizable, button::*, h_flex, v_flex};
use gpui_kit::*;

use super::checks::ChecksView;
use super::drafts::{Draft, Drafts};
use super::form::{self, Form};
use super::fresh::{Fresh, KeepsUp};
use super::look;
use super::talk::{Item, Writing};
use crate::panes::InLight;
use crate::panes::patch::Patch;
use crate::ui::{Pill, bar, icon_button, line_counts, nothing, pill, tab};
use crate::window::commands::SendToAgent;
use crate::window::hub::{ask_for_text, checked, fail, request, tell};
use crate::window::island::{Note, ask_which};
use crate::window::theme::ActiveTones;

pub struct PullPage {
    pub(super) pane: PaneId,
    pub(super) github: GitHub,
    number: u64,
    pub(super) page: Option<Rc<Page>>,
    trouble: Option<Trouble>,
    /// The checkout that is on its branch: this one, or one of the repository's worktrees.
    pub(super) checkout: Option<PathBuf>,
    view: View,
    /// What GitHub is asked to do.
    busy: Option<SharedString>,
    /// What the user is about to say of it as a whole.
    pub(super) said: Entity<TextareaState>,
    /// What they are about to say about lines, or in answer to others.
    pub(super) writings: Vec<Writing>,
    /// Where both stay until they are sent.
    drafts: Entity<Drafts>,
    pub(super) talk: Vec<Item>,
    pub(super) scroll: ListState,
    /// The conversations that show though they are resolved.
    pub(super) unfolded: HashSet<String>,
    pub(super) patch: Patch,
    /// The commit whose changes are read, and why there are none to show.
    pub(super) read_for: Option<String>,
    pub(super) unread: Option<SharedString>,
    /// The line the user goes to as soon as the changes are there.
    pub(super) wanted: Option<DiffLinePosition>,
    checks: Entity<ChecksView>,
    /// Its words, while the user puts them in others.
    form: Option<Entity<Form>>,
    fresh: Fresh,
    _load: Task<()>,
    pub(super) _diff: Task<()>,
    _act: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// What its pane should know.
pub enum Said {
    /// The user goes back to the list.
    Back,
    /// Its title is known, or is another one.
    Title,
    /// Something was done with it that the list shows too.
    Changed,
}

impl EventEmitter<Said> for PullPage {}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Talk,
    Changes,
    Checks,
}

/// Something that can be done to have a pull request go in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Offer {
    Merge(When),
    StopWaiting,
    LeaveDraft,
    Update,
    Reopen,
}

impl Offer {
    fn words(self) -> &'static str {
        match self {
            Self::Merge(When::Now) => "Merge",
            Self::Merge(When::Ready) => "Merge once ready",
            Self::Merge(When::Regardless) => "Merge regardless",
            Self::StopWaiting => "Do not merge by itself",
            Self::LeaveDraft => "Ready for review",
            Self::Update => "Update the branch",
            Self::Reopen => "Open it again",
        }
    }
}

/// How a pull request stands to its base, and what can be done about it, the first being what one most likely wants.
fn standing(page: &Page) -> (String, Vec<Offer>) {
    let Page { pull, rules } = page;
    let ended = pull.ended.map(look::ago).unwrap_or_default();
    match pull.state {
        PullState::Merged => {
            let by = pull.merged_by.as_ref().map(|by| format!(" by {by}")).unwrap_or_default();
            return (format!("Merged into {}{by}, {ended}", pull.base), Vec::new());
        }
        PullState::Closed => {
            let reopen = pull.may_reopen.then_some(Offer::Reopen);
            return (format!("Closed {ended}, without being merged"), reopen.into_iter().collect());
        }
        PullState::Open => {}
    }
    if pull.draft {
        let ready = pull.may_reword.then_some(Offer::LeaveDraft);
        return ("A draft, which cannot be merged yet".into(), ready.into_iter().collect());
    }
    if pull.queued {
        return ("In the merge queue".into(), Vec::new());
    }
    if let Some(auto) = &pull.auto {
        let stop = pull.may_stop_waiting.then_some(Offer::StopWaiting);
        return (format!("Is merged by itself once it can be, as {} wants", auto.by), stop.into_iter().collect());
    }
    let may = rules.may_merge();
    let wait = (may && pull.may_wait).then_some(Offer::Merge(When::Ready));
    let regardless = (may && pull.may_override).then_some(Offer::Merge(When::Regardless));
    let now = may.then_some(Offer::Merge(When::Now));
    let checks = github::worst(&pull.checks);
    match pull.merging {
        MergeState::Clean | MergeState::HasHooks => ("Ready to be merged".into(), now.into_iter().collect()),
        MergeState::Unstable => {
            let words = match checks {
                Some(state) if state.is_bad() => "It can be merged, though not all checks passed",
                _ => "It can be merged, though its checks still run",
            };
            (words.into(), now.into_iter().collect())
        }
        MergeState::Dirty => (format!("It conflicts with {}", pull.base), Vec::new()),
        MergeState::Behind => {
            let update = pull.may_update.then_some(Offer::Update);
            let words = format!("{} has moved on, and has to be in it first", pull.base);
            (words, update.into_iter().chain(wait).chain(regardless).collect())
        }
        MergeState::Blocked | MergeState::Draft => {
            let words = match (pull.decision, checks) {
                (Some(Decision::ChangesRequested), _) => "It waits until the changes that were asked for are made",
                (Some(Decision::ReviewRequired), _) => "It waits for someone to approve it",
                (_, Some(state)) if state.is_bad() => "It waits for checks that did not pass",
                (_, Some(state)) if !state.is_over() => "It waits for its checks",
                _ => "It waits for something its repository asks for",
            };
            (words.into(), wait.into_iter().chain(regardless).collect())
        }
        MergeState::Unknown => ("GitHub works out whether it can be merged".into(), wait.into_iter().collect()),
    }
}

fn method_words(method: Method) -> &'static str {
    match method {
        Method::Merge => "Merge",
        Method::Squash => "Squash and merge",
        Method::Rebase => "Rebase and merge",
    }
}

impl PullPage {
    pub fn new(
        pane: PaneId,
        github: GitHub,
        number: u64,
        light: InLight,
        drafts: Entity<Drafts>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft = drafts.read(cx).of_pull(number);
        let said = cx.new(|cx| {
            let said = TextareaState::new(window, cx).auto_grow(1, 12).default_value(draft.said);
            said.placeholder("Say something about it")
        });
        let patch = Patch::new(light, cx);
        let of = format!("pull request #{number}");
        let checks = cx.new(|cx| ChecksView::new(pane, github.clone(), of, Vec::new(), cx));
        let subscriptions = [
            cx.subscribe(&said, |this, _, _: &InputEvent, cx| this.keep(cx)),
            cx.observe(&patch.view, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            pane,
            github,
            number,
            page: None,
            trouble: None,
            checkout: None,
            view: View::Talk,
            busy: None,
            said,
            writings: Vec::new(),
            drafts,
            talk: Vec::new(),
            scroll: ListState::new(0, ListAlignment::Top, px(600.0)),
            unfolded: HashSet::new(),
            patch,
            read_for: None,
            unread: None,
            wanted: None,
            checks,
            form: None,
            fresh: Fresh::default(),
            _load: Task::ready(()),
            _diff: Task::ready(()),
            _act: Task::ready(()),
            _subscriptions: subscriptions,
        };
        for (about, text) in draft.writings {
            page.add_writing(about, text, window, cx);
        }
        page.load(cx);
        page
    }

    /// Keeps what is written and not sent, which also says what can be sent.
    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        let said = self.said.read(cx).value().to_string();
        let writings = self.writings.iter().filter_map(|writing| writing.draft(cx)).collect();
        let number = self.number;
        self.drafts.update(cx, |drafts, cx| drafts.keep(number, Draft { said, writings }, cx));
        cx.notify();
    }

    pub fn title(&self) -> Option<&str> {
        self.page.as_ref().map(|page| page.pull.title.as_str())
    }

    fn take(&mut self, page: Page, checkout: Option<PathBuf>, cx: &mut Context<Self>) {
        let ran = self.runs();
        let is_retitled = self.title() != Some(&page.pull.title);
        let of = page.pull.checks.clone();
        self.checks.update(cx, |checks, cx| checks.follow(of, cx));
        self.checkout = checkout;
        self.lay_out(&page.pull);
        self.page = Some(Rc::new(page));
        let checks = self.page.as_ref().map(|page| page.pull.checks.clone()).unwrap_or_default();
        if ran && github::worst(&checks).is_some_and(CheckState::is_over) {
            checked(self.pane, &format!("#{}", self.number), &checks, cx);
        }
        if self.view == View::Changes {
            self.read_changes(cx);
        }
        if is_retitled {
            cx.emit(Said::Title);
        }
    }

    pub(super) fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        if view == View::Changes {
            self.read_changes(cx);
        }
        cx.notify();
    }

    /// Has GitHub do something, one thing at a time, and reads the pull request again. Once it worked, `then` goes on.
    pub(super) fn act(
        &mut self,
        doing: impl Into<SharedString>,
        cx: &mut Context<Self>,
        work: impl FnOnce(&GitHub, &Pull) -> Result<(), Trouble> + Send + 'static,
        then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let (Some(page), None) = (&self.page, &self.busy) else { return };
        self.busy = Some(doing.into());
        cx.notify();
        let (github, pull) = (self.github.clone(), page.pull.clone());
        let doing = cx.background_spawn(async move { work(&github, &pull) });
        self._act = cx.spawn(async move |this, cx| {
            let done = doing.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match done {
                    Ok(()) => then(this, cx),
                    Err(trouble) => fail(trouble, cx),
                }
                this.load(cx);
                cx.emit(Said::Changed);
                cx.notify();
            });
        });
    }

    fn take_up(&mut self, offer: Offer, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.number;
        match offer {
            Offer::Merge(when) => self.merge(when, window, cx),
            Offer::StopWaiting => self.act(
                "Taking it back",
                cx,
                move |github, _| github.stop_auto_merge(number),
                |this, cx| tell(Note::done(format!("#{} waits for you again", this.number)), cx),
            ),
            Offer::LeaveDraft => {
                self.act("Marking it ready", cx, move |github, _| github.leave_draft(number), |_, _| ());
            }
            Offer::Update => self.act("Updating", cx, move |github, _| github.update_branch(number), |_, _| ()),
            Offer::Reopen => self.act("Opening it again", cx, move |github, _| github.reopen(number), |_, _| ()),
        }
    }

    /// Asks how to merge it, which cannot be undone, and does that.
    fn merge(&mut self, when: When, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Page { pull, rules }) = self.page.as_deref() else { return };
        let (number, base) = (self.number, pull.base.clone());
        let methods = rules.methods();
        let question = match when {
            When::Ready => format!("Merge #{number} into {base} as soon as it can be?"),
            _ => format!("Merge #{number} into {base}?"),
        };
        let checks = github::words(&pull.checks);
        let detail = match when {
            When::Regardless => format!("{base} asks for more than it has, which you may pass over. {checks}."),
            _ if pull.has_queue => format!("It goes into the merge queue. {checks}."),
            _ => format!("{checks}."),
        };
        // With a queue it is the queue that says how.
        let choices = if pull.has_queue && when != When::Regardless {
            vec!["Add it to the queue"]
        } else {
            methods.iter().map(|method| method_words(*method)).collect()
        };
        let answer = ask_which(question, detail, choices, window, cx);
        cx.spawn(async move |this, cx| {
            let Some(chosen) = answer.await else { return };
            let Some(method) = methods.get(chosen).copied() else { return };
            let _ = this.update(cx, |this, cx| {
                this.act(
                    "Merging",
                    cx,
                    move |github, pull| github.merge(number, &pull.commit, method, when),
                    move |_, cx| {
                        let done = match when {
                            When::Ready => format!("#{number} is merged into {base} as soon as it can be"),
                            _ => format!("Merged #{number} into {base}"),
                        };
                        tell(Note::done(done), cx);
                    },
                );
            });
        })
        .detach();
    }

    /// Sends what is written, with what was said about lines since the review began.
    pub(super) fn send(&mut self, verdict: Verdict, window: &mut Window, cx: &mut Context<Self>) {
        let body = self.said.read(cx).value().trim().to_owned();
        let unsent = self.page.as_ref().map_or(0, |page| page.pull.unsent());
        if !may_send(verdict, &body, unsent) {
            return;
        }
        let doing = match verdict {
            Verdict::Comment => "Sending",
            Verdict::Approve => "Approving",
            Verdict::AskForChanges => "Asking for changes",
        };
        let (window, sent) = (window.window_handle(), body.clone());
        let work = move |github: &GitHub, pull: &Pull| match verdict {
            // With nothing about lines it is a comment like any other.
            Verdict::Comment if unsent == 0 => github.comment(&pull.id, &body),
            verdict => github.review(pull, verdict, &body),
        };
        self.act(doing, cx, work, move |this, cx| {
            // What was written meanwhile is not sent.
            if this.said.read(cx).value().trim() == sent {
                let _ = window.update(cx, |_, window, cx| {
                    this.said.update(cx, |said, cx| said.set_value("", window, cx));
                });
            }
        });
    }

    fn check_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let (number, branch) = (self.number, page.pull.head.clone());
        let question = format!("Check out {branch}?");
        let detail = "Here, the files become those of the pull request, also for the agents in this project.";
        let answer = ask_which(question, detail, &["In a worktree of its own", "Here"], window, cx);
        cx.spawn(async move |this, cx| {
            let Some(chosen) = answer.await else { return };
            let _ = this.update(cx, |this, cx| match chosen {
                0 => this.check_out_beside(cx),
                _ => this.act(
                    "Checking out",
                    cx,
                    move |github, _| github.check_out(number),
                    move |_, cx| tell(Note::done(format!("On {branch}")), cx),
                ),
            });
        })
        .detach();
    }

    /// Opens a session on its branch in a worktree of its own.
    fn check_out_beside(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        if self.busy.is_some() {
            return;
        }
        self.busy = Some("Checking out".into());
        cx.notify();
        let (github, pull) = (self.github.clone(), page.pull.clone());
        let making = cx.background_spawn(async move { github.check_out_beside(&pull) });
        self._act = cx.spawn(async move |this, cx| {
            let made = making.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = None;
                match made {
                    Ok(folder) => crate::window::windows::open(Request::open_session(folder), cx),
                    Err(trouble) => fail(trouble, cx),
                }
                this.load(cx);
                cx.notify();
            });
        });
    }

    /// Shows its changes in the review pane, where they can be reverted and opened, from the checkout that has them.
    fn review(&self, cx: &mut Context<Self>) {
        let (Some(page), Some(checkout)) = (&self.page, &self.checkout) else { return };
        let title = Some(format!("#{} {}", self.number, page.pull.title));
        let (base, cwd) = (page.pull.base_commit.clone(), Some(checkout.clone()));
        request(Request::Review(NewReview { base, title, cwd, pane: Some(self.pane), ..NewReview::default() }), cx);
    }

    fn reword(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.page else { return };
        let (pull, number) = (&page.pull, self.number);
        let words = Words { title: pull.title.clone(), body: pull.body.clone(), base: pull.base.clone() };
        let github = self.github.clone();
        let form = cx.new(|cx| Form::to_reword(github, number, words, window, cx));
        cx.subscribe(&form, |this, _, event: &form::Done, cx| {
            this.form = None;
            if matches!(event, form::Done::Reworded) {
                this.load(cx);
                cx.emit(Said::Changed);
            }
            cx.notify();
        })
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn ask_someone(&self, cx: &mut Context<Self>) {
        let (this, number) = (cx.entity(), self.number);
        ask_for_text("Who is to review it, by their names at GitHub", "", cx, move |names, _, cx| {
            if names.trim().is_empty() {
                return;
            }
            this.update(cx, |this, cx| {
                let asked = names.clone();
                this.act(
                    "Asking",
                    cx,
                    move |github, _| github.ask_for_review(number, &asked),
                    move |_, cx| tell(Note::done(format!("Asked {} to review it", names.trim())), cx),
                );
            });
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let number = self.number;
        let question = format!("Close #{number} without merging it?");
        let answer = ask_which(question, "It can be opened again.", &["Close it"], window, cx);
        cx.spawn(async move |this, cx| {
            if answer.await.is_some() {
                let _ = this.update(cx, |this, cx| {
                    this.act("Closing", cx, move |github, _| github.close(number), |_, _| ());
                });
            }
        })
        .detach();
    }

    /// What else can be done with it.
    fn render_menu(&self, page: &Page, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, url) = (cx.entity(), page.pull.url.clone());
        let is_open = page.pull.state == PullState::Open;
        let (may_reword, may_close) = (page.pull.may_reword, page.pull.may_close && is_open);
        let may_ask = is_open && (page.pull.own || page.rules.may_merge());
        let is_checked_out = self.checkout.is_some();
        type Act = fn(&mut PullPage, &mut Window, &mut Context<PullPage>);
        Button::new("more").ghost().small().icon(IconName::Ellipsis).dropdown_menu_with_anchor(
            Anchor::TopRight,
            move |menu, _, _| {
                let item = |words: &'static str, act: Act| {
                    let this = this.clone();
                    PopupMenuItem::new(words)
                        .on_click(move |_, window, cx| this.update(cx, |this, cx| act(this, window, cx)))
                };
                let (open, copied) = (url.clone(), url.clone());
                let mut menu = menu
                    .item(PopupMenuItem::new("Open on GitHub").on_click(move |_, _, cx| cx.open_url(&open)))
                    .item(PopupMenuItem::new("Copy its address").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                    }))
                    .separator();
                menu = match is_checked_out {
                    true => menu.item(item("Go through it in the review pane", |this, _, cx| this.review(cx))),
                    false => menu.item(item("Check it out…", PullPage::check_out)),
                };
                if may_reword {
                    menu = menu.item(item("Edit title and description", PullPage::reword));
                }
                if may_ask {
                    menu = menu.item(item("Ask someone to review it…", |this, _, cx| this.ask_someone(cx)));
                }
                if may_close {
                    menu = menu.separator().item(item("Close it…", PullPage::close));
                }
                menu
            },
        )
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let pull = self.page.as_ref().map(|page| &page.pull);
        let tab = |words: &'static str, view: View, count: usize| {
            tab(words, self.view == view, cx)
                .children((count > 0).then(|| div().text_color(tones.ink.faint).child(count.to_string())))
                .on_click(cx.listener(move |this, _, _, cx| this.show(view, cx)))
        };
        let checks = pull.and_then(|pull| github::worst(&pull.checks)).map(|state| look::of_check(state, cx));
        let stale = self.trouble.as_ref().filter(|_| pull.is_some()).map(|trouble| {
            icon_button("trouble", IconName::TriangleAlert, format!("Not up to date: {trouble}"))
                .color(tones.failed.ink)
                .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
        });
        bar()
            .child(
                icon_button("back", IconName::ArrowLeft, "All pull requests")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Said::Back))),
            )
            .child(tab("Conversation", View::Talk, self.talk.len().saturating_sub(1)))
            .child(tab("Changes", View::Changes, pull.map_or(0, |pull| pull.files)))
            .child(tab("Checks", View::Checks, 0).children(checks))
            .child(div().flex_1().min_w_0())
            .children(self.busy.clone().map(|doing| div().px_2().truncate().text_color(tones.ink.faint).child(doing)))
            .children(stale)
            .child(
                icon_button("again", IconName::RefreshCw, "Ask GitHub again")
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
            .children(self.page.as_ref().map(|page| self.render_menu(page, cx)))
    }

    /// Its title, whose it is and where it goes, and how it stands.
    fn render_head(&self, page: &Page, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (pull, ink) = (&page.pull, cx.tones().ink);
        let labels = pull.labels.iter().map(|label| {
            let color = u32::from_str_radix(&label.color, 16).map_or(ink.faint, |color| rgb(color).into());
            h_flex()
                .flex_none()
                .gap(px(5.0))
                .child(div().size(px(8.0)).rounded_full().bg(color))
                .child(label.name.clone())
        });
        let facts = h_flex()
            .flex_wrap()
            .gap(px(10.0))
            .text_size(px(12.5))
            .text_color(ink.faint)
            .child(format!("#{} by {}, {}", pull.number, pull.author, look::ago(pull.created)))
            .child(div().max_w_full().truncate().child(format!("{} → {}", pull.head, pull.base)))
            .child(line_counts(pull.added, pull.removed, cx))
            .children(labels);
        v_flex()
            .flex_none()
            .px(px(15.0))
            .pb(px(10.0))
            .gap(px(4.0))
            .child(
                h_flex().gap(px(9.0)).child(look::of_pull(pull.state, pull.draft, cx).size(px(17.0))).child(
                    div().min_w_0().text_size(px(15.0)).font_weight(FontWeight::MEDIUM).child(pull.title.clone()),
                ),
            )
            // Beside code and logs, every line counts.
            .children((self.view == View::Talk).then_some(facts))
            .child(self.render_standing(page, cx))
    }

    fn render_standing(&self, page: &Page, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (pull, tones) = (&page.pull, *cx.tones());
        let (words, offers) = standing(page);
        let decided = pull.opinions.iter().filter_map(|opinion| {
            let sign = look::of_opinion(opinion.state, cx)?;
            Some(h_flex().flex_none().gap(px(5.0)).child(sign.size(px(13.0))).child(opinion.author.clone()))
        });
        let asked = pull.reviewers().map(|name| {
            let sign = Icon::new(IconName::Hourglass).size(px(12.0)).text_color(tones.ink.faint);
            h_flex().flex_none().gap(px(5.0)).child(sign).child(name.to_owned())
        });
        let is_open = pull.state == PullState::Open;
        let people: Vec<Div> = decided.chain(asked).collect();
        let offers = offers.into_iter().enumerate().map(|(index, offer)| {
            let kind = if index == 0 && offer != Offer::StopWaiting { Pill::Main } else { Pill::Soft };
            pill(offer.words(), offer.words(), kind)
                .on_click(cx.listener(move |this, _, window, cx| this.take_up(offer, window, cx)))
        });
        h_flex()
            .flex_wrap()
            .mt(px(5.0))
            .px(px(11.0))
            .py(px(7.0))
            .gap(px(10.0))
            .rounded(px(10.0))
            .bg(tones.well)
            .child(div().text_color(tones.ink.soft).child(words))
            .children(is_open.then_some(people).into_iter().flatten())
            .child(h_flex().flex_none().ml_auto().gap(px(7.0)).children(offers))
    }

    /// Where the user says something of it as a whole, with their word on it if it is not their own.
    fn render_box(&self, pull: &Pull, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let body = self.said.read(cx).value().trim().to_owned();
        let unsent = pull.unsent();
        let button = |words: &'static str, verdict: Verdict, kind: Pill| {
            let may = may_send(verdict, &body, unsent);
            let button = pill(words, words, kind);
            let button = if may {
                button.on_click(cx.listener(move |this, _, window, cx| this.send(verdict, window, cx)))
            } else {
                button
            };
            div().opacity(if may { 1.0 } else { 0.45 }).child(button)
        };
        let judges = !pull.own && pull.state == PullState::Open;
        let waiting = match unsent {
            0 => None,
            1 => Some("One comment on lines goes with it".to_owned()),
            count => Some(format!("{count} comments on lines go with it")),
        };
        let field = gpui_kit::component::input::Textarea::new(&self.said).appearance(false);
        v_flex()
            .flex_none()
            .p(px(10.0))
            .gap(px(8.0))
            .child(div().rounded(px(10.0)).bg(tones.well).px(px(3.0)).child(field))
            .child(
                h_flex()
                    .gap(px(7.0))
                    .child(div().flex_1().min_w_0().truncate().text_color(cx.theme().blue).children(waiting))
                    .children(judges.then(|| button("Ask for changes", Verdict::AskForChanges, Pill::Soft)))
                    .children(judges.then(|| button("Approve", Verdict::Approve, Pill::Soft)))
                    .child(button(
                        if unsent > 0 { "Send the review" } else { "Comment" },
                        Verdict::Comment,
                        Pill::Main,
                    )),
            )
    }
}

/// Whether GitHub takes a word on a pull request: only an approval says enough by itself, or what was said about lines.
fn may_send(verdict: Verdict, body: &str, unsent: usize) -> bool {
    verdict == Verdict::Approve || !body.is_empty() || unsent > 0
}

impl KeepsUp for PullPage {
    fn fresh(&mut self) -> &mut Fresh {
        &mut self.fresh
    }

    fn runs(&self) -> bool {
        let Some(Page { pull, .. }) = self.page.as_deref() else { return false };
        pull.state == PullState::Open && github::worst(&pull.checks).is_some_and(|state| !state.is_over())
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (github, number) = (self.github.clone(), self.number);
        let asked = cx.background_spawn(async move {
            let page = github.page(number)?;
            let checkout = github.checkout_of(&page.pull);
            Ok::<_, Trouble>((page, checkout))
        });
        self._load = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok((page, checkout)) => {
                        this.trouble = None;
                        this.take(page, checkout, cx);
                    }
                    Err(trouble) => this.trouble = Some(trouble),
                }
                this.ask_later(cx);
                cx.notify();
            });
        });
    }
}

impl Render for PullPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.seen(cx);
        if let Some(form) = &self.form {
            return form.clone().into_any_element();
        }
        let content = match (&self.page, &self.trouble) {
            (None, Some(trouble)) => nothing(trouble.to_string(), cx).into_any_element(),
            (None, None) => nothing("Asking GitHub…", cx).into_any_element(),
            (Some(page), _) => {
                let page = page.clone();
                let shown = match self.view {
                    View::Talk => self.render_talk(cx).into_any_element(),
                    View::Changes => self.render_changes(&page.pull, cx).into_any_element(),
                    View::Checks => self.checks.clone().into_any_element(),
                };
                let field = (self.view != View::Checks).then(|| self.render_box(&page.pull, cx));
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_head(&page, cx))
                    .child(div().flex_1().min_h_0().child(shown))
                    .children(field)
                    .into_any_element()
            }
        };
        v_flex()
            .size_full()
            .on_action(cx.listener(|this, _: &SendToAgent, _, cx| this.patch.tell_agent(this.pane, cx)))
            .child(self.render_bar(cx))
            .child(content)
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use casterm_git::github::{Page, Pull, Rules, When};
    use serde_json::{Value, json};

    use super::{Offer, standing};

    /// A pull request that differs from a usual one in some fields.
    pub fn pull(changes: Value) -> Pull {
        let checks = |conclusion: &str| {
            let check = json!({ "id": "c", "name": "test", "status": "COMPLETED", "conclusion": conclusion });
            json!({ "contexts": { "nodes": [check] } })
        };
        let nobody = json!({ "nodes": [] });
        let mut pull = json!({
            "id": "P", "number": 7, "title": "Carts keep their items", "body": "", "state": "OPEN", "draft": false,
            "url": "https://github.com/a/b/pull/7", "author": { "login": "ana" }, "created": "2026-12-27T10:00:00Z",
            "ended": null, "merged_by": null, "head": "carts", "commit": "c1", "base": "main", "base_commit": "c0",
            "fork": false, "added": 1, "removed": 0, "files": 1, "own": true, "labels": nobody, "merging": "CLEAN",
            "queued": false, "has_queue": false, "auto": null, "may_reword": true, "may_close": true,
            "may_reopen": true, "may_wait": true, "may_stop_waiting": true, "may_update": true, "may_override": false,
            "decision": null, "reviewers": nobody, "opinions": nobody, "begun": nobody, "comments": nobody,
            "reviews": nobody, "threads": nobody, "checks": checks("SUCCESS"),
        });
        for (name, value) in changes.as_object().unwrap() {
            let value = if name == "checks" { checks(value.as_str().unwrap()) } else { value.clone() };
            pull[name] = value;
        }
        serde_json::from_value(pull).unwrap()
    }

    fn rules(permission: &str) -> Rules {
        let rules = json!({ "permission": permission, "merge": true, "squash": true, "rebase": false,
                            "method": "SQUASH", "default_branch": { "name": "main" } });
        serde_json::from_value(rules).unwrap()
    }

    #[test]
    fn what_can_be_done_goes_by_how_it_stands_and_who_asks() {
        let stands = |changes: Value, permission: &str| {
            let (words, offers) = standing(&Page { pull: pull(changes), rules: rules(permission) });
            (words, offers)
        };
        let admin = |changes: Value| stands(changes, "ADMIN");
        let (now, ready, regardless) =
            (Offer::Merge(When::Now), Offer::Merge(When::Ready), Offer::Merge(When::Regardless));
        assert_eq!(admin(json!({})).1, [now]);
        assert_eq!(stands(json!({}), "READ").1, [], "who only reads merges nothing");
        assert_eq!(admin(json!({ "draft": true })).1, [Offer::LeaveDraft]);
        assert_eq!(admin(json!({ "queued": true })).1, []);
        let auto = json!({ "method": "SQUASH", "by": { "login": "bob" } });
        assert_eq!(admin(json!({ "auto": auto, "merging": "BLOCKED" })).1, [Offer::StopWaiting]);
        assert_eq!(admin(json!({ "merging": "BLOCKED", "may_override": true })).1, [ready, regardless]);
        assert_eq!(admin(json!({ "merging": "BEHIND" })).1, [Offer::Update, ready]);
        assert_eq!(admin(json!({ "merging": "DIRTY" })).1, []);
        assert_eq!(admin(json!({ "state": "CLOSED", "ended": "2026-12-27T10:00:00Z" })).1, [Offer::Reopen]);
        assert_eq!(admin(json!({ "state": "MERGED", "ended": "2026-12-27T10:00:00Z" })).1, []);

        let words = |changes: Value| admin(changes).0;
        let blocked = |decision: Value, checks: &str| {
            words(json!({ "merging": "BLOCKED", "decision": decision, "checks": checks }))
        };
        assert_eq!(blocked(json!("REVIEW_REQUIRED"), "FAILURE"), "It waits for someone to approve it");
        assert_eq!(blocked(json!("APPROVED"), "FAILURE"), "It waits for checks that did not pass");
        assert_eq!(blocked(Value::Null, "SUCCESS"), "It waits for something its repository asks for");
        let unstable = json!({ "merging": "UNSTABLE", "checks": "FAILURE" });
        assert_eq!(words(unstable), "It can be merged, though not all checks passed");
        assert_eq!(words(json!({ "merging": "SOMETHING_NEW" })), "GitHub works out whether it can be merged");
    }
}
