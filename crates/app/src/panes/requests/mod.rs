//! The HTTP requests of a project: those in its `.http` files, what was answered, and what agents sent.
//!
//! The daemon sends them, and what is here goes by what it says of that.

mod answer;
mod asked;
mod environment;
mod list;
mod look;
mod send;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use casterm_http::File;
use casterm_http::environment::PRIVATE;
use casterm_proto::http::{Details, Exchange, Exchanges, Of, Outcome, Which};
use casterm_proto::request::Exchanging;
use casterm_proto::{Event, PaneId, Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;

use self::answer::{Answer, View};
pub use self::environment::choose as choose_environment;
use self::list::{Entry, Row};
pub use self::look::{Sign, colors};
pub use self::send::{copy_as_curl, send};
use super::editor;
use crate::ui::{Pill, bar, elapsed, icon_button, nothing, pill};
use crate::window::commands::{REQUESTS, SendRequest};
use crate::window::hub::{Hub, HubEvent, exchanges_of, fail, request};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct RequestsPane {
    pane: PaneId,
    root: PathBuf,
    /// The files with requests, once they were looked for, and the environments they can have.
    files: Option<Rc<BTreeMap<PathBuf, File>>>,
    environments: Vec<String>,
    /// The files with secrets that git would take into a commit.
    in_view: Vec<PathBuf>,
    /// Whether the files changed since.
    is_stale: bool,
    exchanges: Rc<Exchanges>,
    find: Entity<InputState>,
    rows: Vec<Row>,
    /// The request that is looked at, and which of its exchanges, where that is not the last one.
    chosen: Option<Of>,
    earlier: Option<u64>,
    view: View,
    answer: Option<Answer>,
    /// The exchange that was asked for last, as it was then.
    loaded: Option<(u64, Outcome)>,
    /// What agents want to send, and since when each can have been read.
    questions: HashMap<u64, (Details, Instant)>,
    is_narrow: bool,
    shows_list: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _look: Task<()>,
    _load: Task<()>,
    _tick: Option<Task<()>>,
    _watch: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// What a new file begins with.
const FIRST: &str = "### Say hello\nGET http://localhost:3000/\nAccept: application/json\n";
const FIRST_NAME: &str = "requests.http";
/// Whoever works on the project changes several files at a time.
const SETTLES: Duration = Duration::from_millis(500);
/// How often the time an exchange takes is drawn.
const TICKS: Duration = Duration::from_millis(100);
/// In less than this there is no room for the list beside an answer. Half a window is less, where the editor is beside.
const NARROW: Pixels = px(780.0);

/// What is found out about a project in its files.
struct Found {
    files: BTreeMap<PathBuf, File>,
    environments: Vec<String>,
    in_view: Vec<PathBuf>,
}

fn find(root: &Path) -> Found {
    let files = casterm_http::all(root);
    let mut folders: Vec<&Path> = files.keys().filter_map(|path| path.parent()).chain([root]).collect();
    folders.sort_unstable();
    folders.dedup();
    let names = folders.iter().flat_map(|folder| casterm_http::environment::names(folder, root).unwrap_or_default());
    let mut environments: Vec<String> = names.collect();
    environments.sort_unstable();
    environments.dedup();
    let secrets = folders.iter().map(|folder| folder.join(PRIVATE)).filter(|path| path.is_file());
    let in_view = secrets.filter(|path| environment::is_in_view(path)).collect();
    Found { environments, in_view, files }
}

impl RequestsPane {
    pub fn new(pane: PaneId, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find a request"));
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.subscribe_in(&Hub::of(cx), window, |this, _, event: &HubEvent, window, cx| match event {
                HubEvent::Daemon(Event::Exchanges(exchanges)) if exchanges.root == this.root => {
                    this.follow(window, cx);
                }
                HubEvent::Connected => this.follow(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&find, window, |this, _, event, window, cx| match event {
                InputEvent::Change => this.lay_out(cx),
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                _ => {}
            }),
            // The files with secrets are none that a project's watch tells of.
            cx.on_focus_in(&focus, window, |this, _, cx| {
                this.is_stale = true;
                cx.notify();
            }),
        ];
        let this = cx.weak_entity();
        let watch = crate::watch::project(&root, SETTLES, cx, move |cx| {
            // They are only looked for again while somebody sees them.
            let _ = this.update(cx, |this, cx| {
                this.is_stale = true;
                cx.notify();
            });
        });
        let mut requests = Self {
            pane,
            root: root.clone(),
            files: None,
            environments: Vec::new(),
            in_view: Vec::new(),
            is_stale: true,
            exchanges: Rc::new(Exchanges { root, ..Exchanges::default() }),
            find,
            rows: Vec::new(),
            chosen: None,
            earlier: None,
            view: View::Body,
            answer: None,
            loaded: None,
            questions: HashMap::new(),
            is_narrow: false,
            shows_list: true,
            scroll: UniformListScrollHandle::new(),
            focus,
            _look: Task::ready(()),
            _load: Task::ready(()),
            _tick: None,
            _watch: watch,
            _subscriptions: subscriptions,
        };
        requests.follow(window, cx);
        requests
    }

    /// Takes in what was sent. What the user sends shows at once, and what an agent does unless the user has chosen
    /// something else to look at.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exchanges) = exchanges_of(&self.root, cx) else { return };
        let before = self.exchanges.sent.last().map(|last| (last.id, last.of.clone()));
        if let Some(last) = exchanges.sent.last()
            && before.as_ref().is_none_or(|(id, _)| *id != last.id)
        {
            let is_first = before.is_none();
            let looks_on = self.chosen.is_none() || self.chosen == before.map(|(_, of)| of);
            if !last.by_agent || looks_on {
                // The pane opens for an answer, or for the user to look for something.
                let is_news = !last.outcome.is_over() || elapsed(last.since) == "now";
                self.shows_list &= !(is_news && (is_first || !last.by_agent));
                let is_other = self.chosen.as_ref() != Some(&last.of);
                if is_other {
                    self.answer = None;
                }
                // Whoever compares the headers of two answers goes on with those.
                if is_other || self.view == View::Sent {
                    self.view = View::Body;
                }
                if last.outcome == Outcome::Waits {
                    self.view = View::Sent;
                }
                (self.chosen, self.earlier) = (Some(last.of.clone()), None);
            }
        }
        self.exchanges = exchanges;
        self.follow_questions(cx);
        self.lay_out(cx);
        self.load(window, cx);
        self.tick(cx);
    }

    /// Looks for the requests in the project's files.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.is_stale = false;
        let root = self.root.clone();
        let found = cx.background_spawn(async move { find(&root) });
        self._look = cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.files = Some(Rc::new(found.files));
                (this.environments, this.in_view) = (found.environments, found.in_view);
                this.lay_out(cx);
            });
        });
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let query = self.find.read(cx).value().to_string();
        if let Some(files) = &self.files {
            self.rows = list::lay_out(files, &self.exchanges, &self.root, &query);
        }
        cx.notify();
    }

    /// Draws the time that passes while an exchange is on its way.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let runs = |this: &Self| this.shown().is_some_and(|shown| matches!(shown.outcome, Outcome::Runs { .. }));
        if self._tick.is_some() || !runs(self) {
            return;
        }
        self._tick = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICKS).await;
                let goes_on = this.update(cx, |this, cx| {
                    cx.notify();
                    let goes_on = runs(this);
                    if !goes_on {
                        this._tick = None;
                    }
                    goes_on
                });
                if !goes_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// The exchanges of the chosen request, the last one at the end.
    fn of_chosen(&self) -> Vec<&Exchange> {
        self.exchanges.sent.iter().filter(|it| Some(&it.of) == self.chosen.as_ref()).collect()
    }

    /// The exchange that is looked at.
    fn shown(&self) -> Option<&Exchange> {
        let all = self.of_chosen();
        let earlier = self.earlier.and_then(|id| all.iter().find(|it| it.id == id));
        earlier.or(all.last()).copied()
    }

    /// The chosen request as the list has it, unless what is looked for hides it.
    fn entry(&self) -> Option<&Entry> {
        self.rows.iter().find_map(|row| match row {
            Row::Request(entry) if Some(&entry.of) == self.chosen.as_ref() => Some(entry),
            _ => None,
        })
    }

    fn choose(&mut self, of: Of, cx: &mut Context<Self>) {
        if self.chosen.as_ref() != Some(&of) {
            (self.chosen, self.earlier, self.answer, self.loaded) = (Some(of), None, None, None);
        }
        let at =
            self.rows.iter().position(|row| matches!(row, Row::Request(it) if Some(&it.of) == self.chosen.as_ref()));
        at.into_iter().for_each(|at| self.scroll.scroll_to_item(at, ScrollStrategy::Nearest));
        cx.notify();
    }

    /// Chooses the next request in a direction.
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let entries =
            self.rows.iter().filter_map(|row| if let Row::Request(entry) = row { Some(&entry.of) } else { None });
        let entries: Vec<Of> = entries.cloned().collect();
        let at = entries.iter().position(|of| Some(of) == self.chosen.as_ref());
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(entries.len().saturating_sub(1)));
        if let Some(of) = entries.get(next) {
            self.choose(of.clone(), cx);
        }
    }

    /// A request as it is written.
    fn written(&self, of: &Of) -> Option<casterm_http::Request> {
        match of {
            Of::File { path, key } => self.files.as_ref()?.get(path)?.by_key(key).cloned(),
            Of::Text { text } => casterm_http::parse(text).requests.into_iter().next(),
        }
    }

    fn copy_as_curl(&self, entry: &Entry, cx: &mut Context<Self>) {
        if let Some(written) = self.written(&entry.of) {
            copy_as_curl(&self.root, entry.which(), &written, cx);
        }
    }

    fn send(&mut self, entry: &Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(written) = self.written(&entry.of) else {
            return fail("This request is not in its file any more", cx);
        };
        // What the user has written so far in an editor counts.
        editor::save_all(window, cx);
        send(&self.root, entry.which(), &[&written], self.pane, window, cx);
    }

    fn send_all(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.as_ref().and_then(|files| files.get(path)).cloned() else { return };
        editor::save_all(window, cx);
        let written: Vec<_> = file.requests.iter().collect();
        send(&self.root, Which::All { path: path.to_owned() }, &written, self.pane, window, cx);
    }

    fn send_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self.entry().cloned() {
            self.send(&entry, window, cx);
        }
    }

    fn stop(&self, id: u64, cx: &mut Context<Self>) {
        request(Request::Exchange { root: self.root.clone(), action: Exchanging::Stop { id } }, cx);
    }

    fn open(&self, entry: &Entry, cx: &mut Context<Self>) {
        if let Of::File { path, .. } = &entry.of {
            self.open_file(path, entry.line, cx);
        }
    }

    fn open_file(&self, path: &Path, line: u32, cx: &mut Context<Self>) {
        windows::open(Request::open(path, Some(line), Some(self.pane)), cx);
    }

    /// Makes the first file with a request, for the user to go on with.
    fn write_first(&self, cx: &mut Context<Self>) {
        let path = self.root.join(FIRST_NAME);
        if !path.exists()
            && let Err(error) = paths::write(&path, FIRST)
        {
            return fail(format!("{FIRST_NAME} is not made: {error}"), cx);
        }
        self.open_file(&path, 2, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What is typed into the box, or read in an answer, has keys of its own.
        if !self.focus.is_focused(window) {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "enter" => self.entry().cloned().iter().for_each(|entry| self.open(entry, cx)),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let back = (self.is_narrow && !self.shows_list).then(|| {
            icon_button("back", IconName::ArrowLeft, "The requests").on_click(cx.listener(|this, _, _, cx| {
                this.shows_list = true;
                cx.notify();
            }))
        });
        let folder = match &self.chosen {
            Some(Of::File { path, .. }) => path.parent().unwrap_or(&self.root).to_owned(),
            _ => self.root.clone(),
        };
        let new = icon_button("new", IconName::FilePlus, "Write requests in a file")
            .on_click(cx.listener(|this, _, _, cx| this.write_first(cx)));
        bar()
            .children(back)
            .child(environment::choose("environment", folder, &self.environments, &self.exchanges, self.pane))
            .child(div().flex_1())
            .child(new)
    }

    /// That a file with secrets would go into a commit, with the way out.
    fn render_warnings(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement + use<>> {
        let ink = cx.tones().asks.ink;
        let warning = |(index, path): (usize, &PathBuf)| {
            let name = path.strip_prefix(&self.root).unwrap_or(path).display().to_string();
            let path = path.clone();
            let ignore = pill(("ignore", index), "Have git ignore it", Pill::Soft);
            h_flex()
                .flex_none()
                .mx(px(10.0))
                .mb(px(8.0))
                .gap(px(8.0))
                .child(Icon::new(IconName::TriangleAlert).size(px(14.0)).text_color(ink))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{name} has secrets, and git takes it into commits")),
                )
                .child(ignore.on_click(cx.listener(move |this, _, _, cx| {
                    environment::ignore(&path, cx);
                    this.is_stale = true;
                    cx.notify();
                })))
        };
        self.in_view.iter().enumerate().map(warning).collect()
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.files {
            None => nothing("Looking for requests…", cx).into_any_element(),
            Some(files) if files.is_empty() && self.exchanges.sent.is_empty() => {
                let words = "No `.http` file is in this project yet. JetBrains' IDEs, VS Code's REST Client and Visual \
                             Studio read the same files.";
                let write = pill("write", "Write the first request", Pill::Soft);
                v_flex()
                    .size_full()
                    .items_center()
                    .justify_center()
                    .gap(px(14.0))
                    .p(px(20.0))
                    .child(div().max_w(px(440.0)).text_center().text_color(cx.tones().ink.soft).child(words))
                    .child(write.on_click(cx.listener(|this, _, _, cx| this.write_first(cx))))
                    .into_any_element()
            }
            Some(_) => {
                let shows_list = !self.is_narrow || self.shows_list;
                let shows_answer = !self.is_narrow || !self.shows_list;
                let list = shows_list.then(|| self.render_list(cx));
                let answer = shows_answer.then(|| div().flex_1().min_w_0().h_full().child(self.render_answer(cx)));
                h_flex().size_full().items_start().children(list).children(answer).into_any_element()
            }
        }
    }
}

impl Focusable for RequestsPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for RequestsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_stale {
            self.look(cx);
        }
        self.load(window, cx);
        let this = cx.weak_entity();
        v_flex()
            .size_full()
            .key_context(REQUESTS)
            .track_focus(&self.focus)
            .text_sm()
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &SendRequest, window, cx| this.send_chosen(window, cx)))
            .on_prepaint(move |bounds, window, cx| {
                let is_narrow = bounds.size.width < NARROW;
                let _ = this.update(cx, |this, _| {
                    if this.is_narrow != is_narrow {
                        this.is_narrow = is_narrow;
                        window.request_animation_frame();
                    }
                });
            })
            .child(self.render_bar(cx))
            .children(self.render_warnings(cx))
            .children(self.render_questions(cx))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}
