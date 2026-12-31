//! The tests of a project: every one there is in its files, with what became of it the last time it ran.

mod sign;
mod tree;

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use casterm_lang::testing::{self, Test};
use casterm_proto::testing::{Outcome, RUN, TestState, Tests};
use casterm_proto::{Event, PaneId, Request};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::*;

pub use self::sign::Sign;
use self::tree::Row;
use crate::ui::{Pill, bar, elapsed, icon_button, nothing, pill, rows};
use crate::window::commands::{DebugTest, RunTest, TESTS};
use crate::window::config::Config;
use crate::window::hub::{Hub, HubEvent, request, tell_agent_near, tests_of};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct TestsPane {
    pane: PaneId,
    root: PathBuf,
    /// The tests in the project's files, once they were looked for.
    files: Option<Rc<BTreeMap<PathBuf, Vec<Test>>>>,
    /// Whether the files changed since.
    is_stale: bool,
    state: Rc<TestState>,
    /// What the list shows of them.
    rows: Vec<Row>,
    /// Those that are open though nothing in them failed, or closed though something did.
    turned: HashSet<Tests>,
    chosen: Option<(Tests, Option<String>)>,
    find: Entity<InputState>,
    only_failed: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _look: Task<()>,
    _watch: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// Whoever works on the project changes several files at a time.
const SETTLES: Duration = Duration::from_millis(700);
const ROW: Pixels = px(27.0);

impl TestsPane {
    pub fn new(pane: PaneId, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find a test"));
        let subscriptions = [
            cx.subscribe(&Hub::of(cx), |this, _, event: &HubEvent, cx| match event {
                HubEvent::Daemon(Event::Tests(tests)) if tests.root == this.root => this.follow(cx),
                HubEvent::Connected => this.follow(cx),
                _ => {}
            }),
            cx.subscribe_in(&find, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.lay_out(cx),
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                _ => {}
            }),
            cx.on_focus(&find.focus_handle(cx), window, |_, _, cx| cx.notify()),
        ];
        let this = cx.weak_entity();
        let watch = crate::watch::project(&root, SETTLES, cx, move |cx| {
            // They are only looked for again while somebody sees them.
            let _ = this.update(cx, |this, cx| {
                this.is_stale = true;
                cx.notify();
            });
        });
        let mut tests = Self {
            pane,
            root,
            files: None,
            is_stale: true,
            state: Rc::default(),
            rows: Vec::new(),
            turned: HashSet::new(),
            chosen: None,
            find,
            only_failed: false,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _look: Task::ready(()),
            _watch: watch,
            _subscriptions: subscriptions,
        };
        tests.follow(cx);
        tests
    }

    /// Takes in what became of the tests, which may have changed.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = tests_of(&self.root, cx) {
            self.state = state;
            self.lay_out(cx);
        }
    }

    /// Looks for the tests in the project's files.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.is_stale = false;
        let root = self.root.clone();
        let found = cx.background_spawn(async move { testing::all(&root) });
        self._look = cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.files = Some(Rc::new(found));
                this.lay_out(cx);
            });
        });
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.find.read(cx).value().trim().to_lowercase();
        if let Some(files) = &self.files {
            let shown = tree::Shown { turned: &self.turned, query: &query, only_failed: self.only_failed };
            self.rows = tree::rows(files, &self.state, &self.root, &shown);
        }
        cx.notify();
    }

    fn at(&self) -> Option<usize> {
        let (tests, case) = self.chosen.as_ref()?;
        self.rows.iter().position(|row| row.tests == *tests && row.case == *case)
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        self.chosen = self.rows.get(index).map(|row| (row.tests.clone(), row.case.clone()));
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn turn(&mut self, tests: &Tests, cx: &mut Context<Self>) {
        if !self.turned.remove(tests) {
            self.turned.insert(tests.clone());
        }
        self.lay_out(cx);
    }

    /// Shows a test in the editor: where it went wrong, or else where it is.
    fn open(&self, row: &Row, cx: &mut Context<Self>) {
        let line = row.wrong().and_then(|wrong| wrong.line).or(row.line);
        windows::open(Request::open(&row.tests.path, line, Some(self.pane)), cx);
    }

    fn run(&self, tests: Vec<Tests>, debug: bool, cx: &mut Context<Self>) {
        request(Request::test(self.root.clone(), tests, debug), cx);
    }

    fn run_chosen(&mut self, debug: bool, cx: &mut Context<Self>) {
        if let Some(tests) = self.at().map(|at| self.rows[at].tests.clone()) {
            self.run(vec![tests], debug, cx);
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What is typed into the box is its own, but for the way out of it.
        if !self.focus.is_focused(window) {
            return;
        }
        let at = self.at();
        let row = at.map(|at| self.rows[at].clone());
        match event.keystroke.key.as_str() {
            "down" => self.choose(at.map_or(0, |at| (at + 1).min(self.rows.len().saturating_sub(1))), cx),
            "up" => self.choose(at.map_or(0, |at| at.saturating_sub(1)), cx),
            "right" | "left" => match row {
                Some(row) if row.holds && row.is_open == (event.keystroke.key == "left") => self.turn(&row.tests, cx),
                Some(row) if event.keystroke.key == "left" => {
                    let around = self.rows[..at.unwrap_or(0)].iter().rposition(|it| it.depth < row.depth);
                    around.into_iter().for_each(|around| self.choose(around, cx));
                }
                _ => return,
            },
            "enter" => row.iter().for_each(|row| self.open(row, cx)),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (runs, tones) = (!self.state.running.is_empty(), cx.tones());
        let failed = self.state.results.iter().filter(|test| test.outcome == Outcome::Failed).count();
        let passed = self.state.results.iter().filter(|test| test.outcome == Outcome::Passed).count();
        let last = self.state.results.iter().map(|test| test.at).max();
        let count = |count: usize, sign: Sign| {
            (count > 0).then(|| {
                let icon = gpui_kit::component::Icon::new(sign.icon()).size(px(13.0));
                h_flex().flex_none().gap(px(4.0)).text_color(sign.color(cx)).child(icon).child(count.to_string())
            })
        };
        let words = match (runs, last) {
            (true, _) => "running".to_owned(),
            (false, Some(last)) => match elapsed(last).as_str() {
                "now" => "just now".to_owned(),
                time => format!("{time} ago"),
            },
            (false, None) => String::new(),
        };
        let run = if runs {
            icon_button("stop", IconName::Square, "Stop the tests").on_click(cx.listener(|this, _, _, cx| {
                request(Request::StopRun { name: RUN.into(), cwd: Some(this.root.clone()) }, cx);
            }))
        } else {
            icon_button("run", IconName::Play, "Run all tests")
                .on_click(cx.listener(|this, _, _, cx| this.run(vec![Tests::in_path(&this.root)], false, cx)))
        };
        let again = icon_button("again", IconName::RotateCcw, "Run those that failed").disabled(failed == 0 || runs);
        let again = again.on_click(cx.listener(|this, _, _, cx| {
            let (at, tests, cwd) = (Vec::new(), Vec::new(), Some(this.root.clone()));
            request(Request::Test { at, failed: true, again: false, debug: false, cwd, tests, pane: None }, cx);
        }));
        let only = icon_button("only", IconName::ListFilter, "Only those that failed").selected(self.only_failed);
        bar()
            .child(run)
            .child(again)
            .children(count(failed, Sign::Became(Outcome::Failed)))
            .children(count(passed, Sign::Became(Outcome::Passed)))
            .child(div().flex_1().min_w_0().truncate().text_color(tones.ink.faint).child(words))
            .child(
                h_flex()
                    .w(px(180.0))
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .bg(tones.hollow)
                    .child(Input::new(&self.find).small().appearance(false).cleanable(true)),
            )
            .child(only.on_click(cx.listener(|this, _, _, cx| {
                this.only_failed = !this.only_failed;
                this.lay_out(cx);
            })))
    }

    /// What went wrong with the chosen test, and what can be done about it.
    fn render_wrong(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let row = &self.rows[self.at()?];
        let wrong = row.wrong()?.clone();
        let tones = cx.tones();
        let file = wrong.path.strip_prefix(&self.root).unwrap_or(&wrong.path).display().to_string();
        let place = wrong.line.map_or(file.clone(), |line| format!("{file}:{line}"));
        let name = wrong.names.join(" › ");
        let name = wrong.case.as_ref().map_or(name.clone(), |case| format!("{name} ({case})"));
        let message = wrong.message.clone().unwrap_or_else(|| "It failed without a word.".into());
        let what = if name.is_empty() { "None of the tests".into() } else { format!("The test \"{name}\"") };
        let told =
            format!("{what} in {place} {}:\n```\n{message}\n```\n", if name.is_empty() { "runs" } else { "fails" });
        let (pane, opened) = (self.pane, row.clone());
        Some(
            v_flex()
                .flex_none()
                .max_h(relative(0.5))
                .mx(px(10.0))
                .mb(px(10.0))
                .p(px(12.0))
                .gap(px(8.0))
                .rounded(px(10.0))
                .bg(tones.hollow)
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(6.0))
                        .child(div().flex_1().min_w_0().truncate().text_color(tones.ink.faint).child(place))
                        .child(
                            pill("open", "Go there", Pill::Soft)
                                .on_click(cx.listener(move |this, _, _, cx| this.open(&opened, cx))),
                        )
                        .child(
                            pill("send", "Send to the agent", Pill::Soft)
                                .on_click(move |_, _, cx| tell_agent_near(pane, told.clone(), cx)),
                        ),
                )
                .child(
                    div()
                        .id("message")
                        .min_h_0()
                        .overflow_y_scroll()
                        .font_family(cx.global::<Config>().window.font.clone())
                        .text_size(px(12.5))
                        .text_color(tones.ink.soft)
                        .child(message),
                ),
        )
    }

    fn render_list(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.rows.is_empty() {
            let is_looking = !self.find.read(cx).value().trim().is_empty();
            let words = match &self.files {
                None => "Looking for tests…",
                Some(files) if files.is_empty() => {
                    "No tests were found here. Casterm knows those of Vitest, Jest, Playwright, Node, Bun, pytest, .NET, \
                     Cargo and Go."
                }
                Some(_) if is_looking => "No test is called that",
                Some(_) => "No test failed",
            };
            return nothing(words, cx).into_any_element();
        }
        let list = rows("tests", self.rows.len(), cx, |this, index, cx| this.render_row(index, cx));
        list.size_full().track_scroll(&self.scroll).into_any_element()
    }
}

impl Focusable for TestsPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TestsPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_stale {
            self.look(cx);
        }
        v_flex()
            .size_full()
            .key_context(TESTS)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &RunTest, _, cx| this.run_chosen(false, cx)))
            .on_action(cx.listener(|this, _: &DebugTest, _, cx| this.run_chosen(true, cx)))
            .child(self.render_bar(cx))
            .child(div().flex_1().min_h_0().px(px(7.0)).pb(px(7.0)).child(self.render_list(cx)))
            .children(self.render_wrong(cx))
    }
}
