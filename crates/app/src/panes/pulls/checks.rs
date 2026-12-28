//! The checks of a commit as they run, with the steps of the one that is looked at, and what each of those wrote.

use std::time::Duration;

use casterm_git::github::{self, Check, CheckState, GitHub, LogLine, Mark, Step, by_step};
use casterm_proto::PaneId;
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{Editor, EditorState, Position, TextDecoration};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::look;
use crate::ui::{Looks, Pill, icon_button, nothing, pill, rows};
use crate::window::commands::SendToAgent;
use crate::window::config::Config;
use crate::window::hub::{fail, tell, tell_agent_near};
use crate::window::island::Note;
use crate::window::text_scale::TextScale;
use crate::window::theme::ActiveTones;

pub struct ChecksView {
    pane: PaneId,
    github: GitHub,
    /// What they are the checks of, as one tells an agent.
    of: String,
    checks: Vec<Check>,
    /// The one that is looked at, by its place, and one of its steps.
    chosen: usize,
    step: usize,
    /// Whether the user chose it, or it is only the most urgent.
    is_wanted: bool,
    /// What was read of it.
    job: Option<Job>,
    log: Option<Shown>,
    is_narrow: bool,
    _read: Task<()>,
    _act: Task<()>,
    _tick: Task<()>,
}

/// What a check that is a job did.
struct Job {
    /// The check, and how it was as this was read.
    id: String,
    state: CheckState,
    steps: Vec<Step>,
    /// The lines of each step, once the job is over, or why there are none.
    lines: Option<Result<Vec<Vec<LogLine>>, String>>,
}

impl Job {
    /// Whether there is nothing more to come. A log is there some moments after its job is over.
    fn is_whole(&self, check: &Check) -> bool {
        let is_past = || look::since(check.ended).is_none_or(|since| since > LOGGED_WITHIN);
        self.state.is_over() && (matches!(self.lines, Some(Ok(_))) || is_past())
    }
}

/// The lines of a step in an editor, where they can be searched and copied.
struct Shown {
    /// The check and the step they are of.
    of: (String, usize),
    editor: Entity<EditorState>,
}

/// In less than this there is no room for the list beside the log.
const NARROW: Pixels = px(620.0);
const ROW: Pixels = px(27.0);
/// Within how many seconds after a job there is a log of it, if there ever is.
const LOGGED_WITHIN: u64 = 300;
/// How much of a log an agent is sent, which can ask for the rest.
const TOLD_LINES: usize = 60;
const TOLD: usize = 6000;

impl ChecksView {
    pub fn new(pane: PaneId, github: GitHub, of: String, checks: Vec<Check>, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            pane,
            github,
            of,
            checks,
            chosen: 0,
            step: 0,
            is_wanted: false,
            job: None,
            log: None,
            is_narrow: false,
            _read: Task::ready(()),
            _act: Task::ready(()),
            _tick: Task::ready(()),
        };
        view.read(cx);
        view
    }

    /// Takes in how the checks are now.
    pub fn follow(&mut self, checks: Vec<Check>, cx: &mut Context<Self>) {
        let is_same = |a: &Check, b: &Check| a.name == b.name && a.of == b.of;
        let chosen = self.checks.get(self.chosen).and_then(|was| checks.iter().position(|it| is_same(was, it)));
        self.chosen = chosen.filter(|_| self.is_wanted).unwrap_or(0);
        self.checks = checks;
        self.read(cx);
        cx.notify();
    }

    /// Draws how long what runs takes so far, for as long as it is in view.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.checks.iter().any(|check| check.state == CheckState::Runs) {
            self._tick = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }
    }

    fn check(&self) -> Option<&Check> {
        self.checks.get(self.chosen)
    }

    /// Reads the steps of the check that is looked at, and its log once it is over.
    fn read(&mut self, cx: &mut Context<Self>) {
        let Some(check) = self.check().cloned() else { return };
        let known = self.job.as_ref().filter(|job| job.id == check.id && job.state == check.state);
        if known.is_some_and(|job| job.is_whole(&check)) {
            return;
        }
        let is_known = known.is_some();
        if !is_known {
            (self.job, self.log, self.step) = (None, None, 0);
        }
        let Some(number) = check.job else { return };
        let github = self.github.clone();
        self._read = cx.spawn(async move |this, cx| {
            let (asked, id, state) = (github.clone(), check.id.clone(), check.state);
            let steps = cx.background_spawn(async move { asked.steps(&id) }).await;
            let steps = steps.unwrap_or_default();
            let known = this.update(cx, |this, cx| {
                let job = Job { id: check.id.clone(), state, steps: steps.clone(), lines: None };
                this.job = Some(job);
                // Where it went wrong, or how far it is.
                let urgent = steps.iter().position(|step| step.state.is_bad() || step.state == CheckState::Runs);
                if let Some(urgent) = urgent.filter(|_| !is_known) {
                    this.step = urgent;
                }
                cx.notify();
            });
            if known.is_err() || !state.is_over() || state == CheckState::Skipped {
                return;
            }
            let log = cx.background_spawn(async move { github.log(number).map(|log| by_step(&log, &steps)) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(job) = this.job.as_mut().filter(|job| job.id == check.id) {
                    job.lines = Some(log.map_err(|trouble| trouble.to_string()));
                }
                cx.notify();
            });
        });
    }

    fn choose(&mut self, check: usize, cx: &mut Context<Self>) {
        self.is_wanted = true;
        if self.chosen != check {
            self.chosen = check;
            self.read(cx);
        }
        cx.notify();
    }

    /// Puts the lines of the step that is looked at into the editor.
    fn show_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = &self.job else { return };
        let of = (job.id.clone(), self.step);
        let lines = job.lines.as_ref().and_then(|lines| lines.as_ref().ok()).and_then(|lines| lines.get(self.step));
        let Some(lines) = lines.filter(|lines| !lines.is_empty()) else { return self.log = None };
        if self.log.as_ref().is_some_and(|log| log.of == of) {
            return;
        }
        let (theme, tones) = (cx.theme(), cx.tones());
        let color = |mark| match mark {
            Mark::Plain => None,
            Mark::Title => Some(tones.ink.text),
            Mark::Command => Some(theme.blue),
            Mark::Warning => Some(theme.warning),
            Mark::Error => Some(theme.danger),
        };
        let (mut text, mut colors) = (String::new(), Vec::new());
        for line in lines {
            let start = text.len();
            text.push_str(&line.text);
            if let Some(color) = color(line.mark).filter(|_| text.len() > start) {
                let style = HighlightStyle { color: Some(color), ..HighlightStyle::default() };
                colors.push(TextDecoration::new(start..text.len(), style));
            }
            text.push('\n');
        }
        // What went wrong is at the end, and otherwise one reads from the beginning.
        let last = lines.iter().rposition(|line| line.mark == Mark::Error).unwrap_or(0);
        let editor = cx.new(|cx| EditorState::new(window, cx).language("text").line_number(false).default_value(text));
        editor.update(cx, |editor, cx| {
            editor.set_soft_wrap(true, window, cx);
            editor.set_cursor_position(Position::new(last as u32, 0), window, cx);
            // They stay for as long as the editor does.
            editor.create_decorations_collection(colors, cx);
        });
        self.log = Some(Shown { of, editor });
    }

    /// Tells the agent beside what went wrong, with the end of the log.
    fn tell_agent(&self, cx: &mut Context<Self>) {
        let Some(check) = self.check() else { return };
        let mut words = format!("The check \"{}\" of {} fails", check.name, self.of);
        let steps = self.job.as_ref().filter(|job| job.id == check.id);
        let failed = steps.and_then(|job| {
            let at = job.steps.iter().position(|step| step.state.is_bad())?;
            Some((&job.steps[at], job.lines.as_ref()?.as_ref().ok()?.get(at)?))
        });
        if let Some((step, lines)) = failed {
            words += &format!(" in its step \"{}\":\n```\n{}\n```\n", step.name, end_of(lines));
        } else {
            words += check.title.as_ref().map(|title| format!(": {title}\n")).as_deref().unwrap_or(".\n");
        }
        if let Some(job) = check.job {
            words += &format!("`gh run view --job {job} --log` gives all of its log.\n");
        } else if let Some(url) = &check.url {
            words += &format!("There is more at {url}\n");
        }
        tell_agent_near(self.pane, words, cx);
    }

    fn run_again(&mut self, cx: &mut Context<Self>) {
        let Some((name, job)) = self.check().and_then(|check| Some((check.name.clone(), check.job?))) else { return };
        let github = self.github.clone();
        let asked = cx.background_spawn(async move { github.run_again(job) });
        self._act = cx.spawn(async move |_, cx| {
            let done = asked.await;
            cx.update(|cx| match done {
                Ok(()) => tell(Note::done(format!("{name} runs again")), cx),
                Err(trouble) => fail(trouble, cx),
            });
        });
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let steps = self.steps().len();
        let list = rows("checks", self.checks.len() + steps, cx, move |this, index, cx| {
            // Its steps are right below the check that is looked at.
            match index.checked_sub(this.chosen + 1) {
                Some(step) if step < steps => this.render_step(step, cx),
                Some(after) => this.render_check(this.chosen + 1 + after - steps, cx),
                None => this.render_check(index, cx),
            }
        });
        list.size_full().px(px(6.0))
    }

    fn steps(&self) -> &[Step] {
        let id = self.check().map(|check| &check.id);
        self.job.as_ref().filter(|job| Some(&job.id) == id).map(|job| job.steps.as_slice()).unwrap_or_default()
    }

    fn render_check(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(check) = self.checks.get(index) else { return div().into_any_element() };
        let ink = cx.tones().ink;
        let took = took(check.state, check.started, check.ended);
        h_flex()
            .id(("check", index))
            .w_full()
            .h(ROW)
            .px(px(7.0))
            .gap(px(8.0))
            .rounded(px(7.0))
            .choice(index == self.chosen, cx)
            .child(look::of_check(check.state, cx))
            .child(div().min_w_0().truncate().child(check.name.clone()))
            .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).children(check.of.clone()))
            .children(took.map(|took| div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(took)))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
            .into_any_element()
    }

    fn render_step(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(step) = self.steps().get(index) else { return div().into_any_element() };
        let ink = cx.tones().ink;
        let took = took(step.state, step.started, step.ended);
        h_flex()
            .id(("step", index))
            .w_full()
            .h(ROW)
            .pl(px(28.0))
            .pr(px(7.0))
            .gap(px(8.0))
            .rounded(px(7.0))
            .text_size(px(12.5))
            .text_color(if index == self.step { ink.text } else { ink.soft })
            .when(index == self.step, |row| row.bg(cx.tones().hover))
            .hover(|row| row.bg(cx.tones().hover))
            .child(look::of_check(step.state, cx).size(px(12.0)))
            .child(div().flex_1().min_w_0().truncate().child(step.name.clone()))
            .children(took.map(|took| div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(took)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.step = index;
                cx.notify();
            }))
            .into_any_element()
    }

    /// What the check that is looked at wrote or says, and what can be done about it.
    fn render_chosen(&self, check: &Check, cx: &mut Context<Self>) -> Div {
        let tones = *cx.tones();
        let again = (check.state.is_over() && check.job.is_some())
            .then(|| pill("again", "Run again", Pill::Soft).on_click(cx.listener(|this, _, _, cx| this.run_again(cx))));
        let send = check.state.is_bad().then(|| {
            pill("send", "Send to the agent", Pill::Soft).on_click(cx.listener(|this, _, _, cx| this.tell_agent(cx)))
        });
        let page = check.url.clone().map(|url| {
            icon_button("page", IconName::ExternalLink, "Open its page").on_click(move |_, _, cx| cx.open_url(&url))
        });
        let title = self.steps().get(self.step).map_or_else(|| check.name.clone(), |step| step.name.clone());
        let job = self.job.as_ref().filter(|job| job.id == check.id);
        let content = match (&self.log, job.and_then(|job| job.lines.as_ref())) {
            (Some(log), _) => {
                let config = &cx.global::<Config>().window;
                Editor::new(&log.editor)
                    .h_full()
                    .appearance(false)
                    .bordered(false)
                    .readonly(true)
                    .font_family(config.font.clone())
                    .text_size(cx.global::<TextScale>().code(config) * 0.94)
                    .into_any_element()
            }
            (None, Some(Err(why))) => nothing(why.clone(), cx).into_any_element(),
            (None, Some(Ok(_))) => {
                let is_skipped = self.steps().get(self.step).is_some_and(|step| step.state == CheckState::Skipped);
                let words = if is_skipped { "It was not needed" } else { "It wrote nothing" };
                nothing(words, cx).into_any_element()
            }
            (None, None) if check.job.is_none() => self.render_words(check, cx).into_any_element(),
            (None, None) => {
                let words = match check.state {
                    CheckState::Waits => "It waits for its turn",
                    CheckState::Runs => "GitHub gives the log once the job is over",
                    CheckState::Skipped => "It was not needed",
                    _ => "Reading the log…",
                };
                nothing(words, cx).into_any_element()
            }
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .m(px(8.0))
            .rounded(px(10.0))
            .bg(tones.well)
            .child(
                h_flex()
                    .flex_none()
                    .px(px(12.0))
                    .py(px(7.0))
                    .gap(px(7.0))
                    .child(div().flex_1().min_w_0().truncate().text_color(tones.ink.soft).child(title))
                    .children(again)
                    .children(send)
                    .children(page),
            )
            .child(div().flex_1().min_h_0().child(content))
    }

    /// What a check of another service says for itself.
    fn render_words(&self, check: &Check, cx: &App) -> impl IntoElement + use<> {
        let words = [&check.title, &check.summary].into_iter().flatten().cloned().collect::<Vec<_>>();
        let words = if words.is_empty() { "It says nothing more here.".to_owned() } else { words.join("\n\n") };
        let id = SharedString::from(format!("says-{}", check.id));
        div()
            .id("says")
            .size_full()
            .overflow_y_scroll()
            .px(px(12.0))
            .pb(px(12.0))
            .text_color(cx.tones().ink.soft)
            .child(TextView::markdown(id, words).selectable(true))
    }
}

/// How long something took that ran, or takes so far.
fn took(state: CheckState, started: Option<u64>, ended: Option<u64>) -> Option<String> {
    match state {
        CheckState::Waits | CheckState::Skipped => None,
        CheckState::Runs => look::took(started, None),
        _ => look::took(started, Some(ended?)),
    }
}

/// The last lines before what went wrong, as much as an agent needs to begin with.
fn end_of(lines: &[LogLine]) -> String {
    let end = lines.iter().rposition(|line| line.mark == Mark::Error).map_or(lines.len(), |last| last + 1);
    let (mut told, mut length) = (Vec::new(), 0);
    for line in lines[..end].iter().rev().take(TOLD_LINES) {
        length += line.text.len() + 1;
        if length > TOLD {
            break;
        }
        told.push(line.text.as_str());
    }
    told.reverse();
    told.join("\n").trim().to_owned()
}

impl Render for ChecksView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.show_log(window, cx);
        self.tick(cx);
        let this = cx.weak_entity();
        let measured = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
            let is_narrow = bounds.size.width < NARROW;
            let _ = this.update(cx, |this, _| {
                if this.is_narrow != is_narrow {
                    this.is_narrow = is_narrow;
                    window.request_animation_frame();
                }
            });
        };
        let Some(check) = self.check().cloned() else {
            let words = "Nothing checks this commit, or GitHub has not begun with it yet";
            return nothing(words, cx).into_any_element();
        };
        let summary = h_flex()
            .flex_none()
            .h(px(30.0))
            .px(px(13.0))
            .gap(px(8.0))
            .children(github::worst(&self.checks).map(|state| look::of_check(state, cx)))
            .child(div().truncate().text_color(cx.tones().ink.soft).child(github::words(&self.checks)));
        let list = v_flex().min_h_0().child(summary).child(div().flex_1().min_h_0().child(self.render_rows(cx)));
        let chosen = self.render_chosen(&check, cx);
        let place = if self.is_narrow {
            v_flex().size_full().child(list.flex_none().w_full().h(relative(0.42))).child(chosen)
        } else {
            h_flex()
                .size_full()
                .items_start()
                .child(list.flex_none().w(relative(0.36)).max_w(px(330.0)).h_full())
                .child(chosen.h_full())
        };
        place
            .on_action(cx.listener(|this, _: &SendToAgent, _, cx| this.tell_agent(cx)))
            .on_prepaint(measured)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use casterm_git::github::{LogLine, Mark};

    use super::end_of;

    #[test]
    fn an_agent_is_sent_what_comes_before_the_error_and_no_more_than_it_needs() {
        let line = |text: &str, mark| LogLine { text: text.into(), mark };
        let mut lines: Vec<LogLine> = (0..100).map(|at| line(&format!("line {at}"), Mark::Plain)).collect();
        lines.push(line("exit code 1", Mark::Error));
        lines.push(line("cleaning up", Mark::Plain));
        let told = end_of(&lines);
        assert_eq!(told.lines().count(), 60);
        assert!(told.starts_with("line 41\n") && told.ends_with("\nexit code 1"), "{told}");
        let long = [line(&"x".repeat(5000), Mark::Plain), line(&"y".repeat(5000), Mark::Plain)];
        assert_eq!(end_of(&long).len(), 5000);
    }
}
