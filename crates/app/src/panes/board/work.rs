//! What kalfa has of a project, as a board: what is to be done, what is in progress, what waits for the user, what is
//! done, and what was put off. A piece of work is one card on the whole way, whether the user wrote it down or an agent
//! began it from a prompt: a note becomes a task as an agent gets it, and the task moves as that agent goes on.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use casterm_proto::request::NewAgent;
use casterm_proto::{AgentState, Pane, PaneId, Request, State};
use casterm_server::kalfa::work::{self, Becomes, Column, End, Ended, Note, Outcome, Task as Work, Work as Board};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::held::{self, Hand, Holds, Stands, carried};
use super::{branch_for, look};
use crate::ui::{IconButton, Pill, elapsed, icon_button, pill, trouble};
use crate::window::agents;
use crate::window::hub::{self, Hub, ask, fail};
use crate::window::theme::ActiveTones;

pub struct WorkBoard {
    root: PathBuf,
    known: Known,
    /// The new note that is being written, and whether for later.
    adding: Option<(bool, Entity<InputState>, Subscription)>,
    editing: Option<Editing>,
    /// The notes whose tasks are being made, which are in progress as the user let go of them.
    starting: HashSet<String>,
    /// The tasks that an agent got and has not taken up yet, with its pane once it has one.
    handed: HashMap<String, Option<PaneId>>,
    hand: Hand<Item>,
    focus: FocusHandle,
    _ask: Task<()>,
    _watch: Task<()>,
    _subscriptions: [Subscription; 3],
}

/// What is known of the project's work.
pub enum Known {
    NotYet,
    /// There is no kalfa, or it keeps no tasks here.
    Absent,
    There(Board),
    Trouble(String),
}

/// A note that is being written.
struct Editing {
    note: Note,
    input: Entity<TextareaState>,
    _events: Subscription,
}

/// Has kalfa change something in the project at a root.
type Change = Box<dyn FnOnce(&Path) -> Result<()> + Send>;

/// A card, by what it is about.
#[derive(Clone, PartialEq)]
pub enum Item {
    Note(Note),
    Task(Work),
    Outcome(Outcome),
    Ended(Ended),
}

/// What it means to put a card into another column.
#[derive(Debug, PartialEq)]
enum Move {
    HandOver,
    Put(Becomes),
    /// Ends the task on the user's word.
    Finish,
    Reopen,
    /// Lets go of the task that ended, so the work has not begun.
    BeginAnew,
}

impl Move {
    fn words(&self) -> &'static str {
        match self {
            Self::HandOver => "Hand to an agent",
            Self::Put(Becomes::ToDo) => "Back to To do",
            Self::Put(Becomes::Later) => "Put off for later",
            Self::Put(Becomes::Done) | Self::Finish => "Done",
            Self::Put(Becomes::Dropped) => "Drop it",
            Self::Reopen => "Open it again",
            Self::BeginAnew => "Begin anew",
        }
    }
}

/// The columns as they stand beside each other.
const COLUMNS: [Column; 5] = [Column::ToDo, Column::InProgress, Column::ForYou, Column::Done, Column::Later];

fn name(column: Column) -> &'static str {
    match column {
        Column::ToDo => "To do",
        Column::InProgress => "In progress",
        Column::ForYou => "For you",
        Column::Done => "Done",
        Column::Later => "Later",
    }
}

/// Who gets a note.
#[derive(Clone, Copy, PartialEq)]
enum Taker {
    NewAgent,
    /// One on a branch of its own.
    InWorktree,
    /// One that is there, as its next prompt.
    Open(PaneId),
}

impl Item {
    /// What becomes of it in a column; nothing in its own, and where kalfa has no such step: work that an agent began is
    /// not undone by a drag, and what waits for the user is for the agent to say.
    fn put_in(&self, column: Column) -> Option<Move> {
        match (self, column) {
            (Self::Note(_), Column::InProgress) => Some(Move::HandOver),
            (Self::Note(note), Column::ToDo) => note.is_put_off().then_some(Move::Put(Becomes::ToDo)),
            (Self::Note(note), Column::Later) => (!note.is_put_off()).then_some(Move::Put(Becomes::Later)),
            (Self::Note(_) | Self::Outcome(_), Column::Done) => Some(Move::Put(Becomes::Done)),
            (Self::Outcome(_), Column::ToDo) => Some(Move::BeginAnew),
            (Self::Task(_), Column::Done) => Some(Move::Finish),
            (Self::Outcome(_) | Self::Ended(Ended::Task(_)), Column::InProgress) => Some(Move::Reopen),
            (Self::Ended(Ended::Note(_)), Column::ToDo) => Some(Move::Put(Becomes::ToDo)),
            (Self::Ended(Ended::Note(_)), Column::Later) => Some(Move::Put(Becomes::Later)),
            _ => None,
        }
    }

    /// The column it is in.
    fn column(&self, state: &State) -> Column {
        match self {
            Self::Note(note) if note.is_put_off() => Column::Later,
            Self::Note(_) => Column::ToDo,
            Self::Task(task) => task.column(state),
            Self::Outcome(_) => Column::ForYou,
            Self::Ended(_) => Column::Done,
        }
    }

    /// Where it can go, for someone who holds it over a column that does not take it.
    fn goes(&self) -> String {
        let takes: Vec<_> = COLUMNS.into_iter().filter(|column| self.put_in(*column).is_some()).map(name).collect();
        match takes.split_last() {
            Some((last, others)) if !others.is_empty() => format!("Goes only to {} or {last}", others.join(", ")),
            Some((only, _)) => format!("Goes only to {only}"),
            None => "Stays where it is".to_owned(),
        }
    }
}

/// kalfa changes several files with each step.
const SETTLES: Duration = Duration::from_millis(200);

impl WorkBoard {
    pub fn new(root: PathBuf, focus: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            // How the agents of the tasks do.
            cx.observe(&Hub::of(cx), |_, _, cx| cx.notify()),
            // The user may have got kalfa meanwhile, or turned its tasks on.
            cx.on_focus_in(&focus, window, |this, _, cx| {
                if !matches!(this.known, Known::There(_)) {
                    this.load(cx);
                }
            }),
            // At once, since nothing in the background is waited for.
            cx.on_app_quit(|this, cx| {
                for change in this.written(cx) {
                    let _ = change(&this.root);
                }
                async {}
            }),
        ];
        let mut board = Self {
            root,
            known: Known::NotYet,
            adding: None,
            editing: None,
            starting: HashSet::new(),
            handed: HashMap::new(),
            hand: Hand::new(),
            focus,
            _ask: Task::ready(()),
            _watch: Task::ready(()),
            _subscriptions: subscriptions,
        };
        board.load(cx);
        board
    }

    pub fn known(&self) -> &Known {
        &self.known
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let asked = cx.background_spawn(async move { work::of(&root) });
        self._ask = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| this.learn(answer, cx));
        });
    }

    fn learn(&mut self, answer: Result<Option<Board>>, cx: &mut Context<Self>) {
        let was_there = matches!(self.known, Known::There(_));
        self.hand.lands = None;
        self.known = match answer {
            Ok(Some(board)) => Known::There(board),
            Ok(None) => Known::Absent,
            Err(error) => Known::Trouble(format!("{error:#}")),
        };
        if let Known::There(board) = &self.known {
            let state = hub::state(cx);
            self.starting.retain(|id| board.notes.iter().chain(&board.later).any(|note| note.id == *id));
            let waiting: HashSet<&str> =
                board.open.iter().filter(|task| task.pane(&state).is_none()).map(|task| &*task.id).collect();
            self.handed.retain(|task, _| waiting.contains(&**task));
            if !was_there {
                self.follow(cx);
            }
        }
        cx.notify();
    }

    /// Has the board change with whatever agents and the user do elsewhere.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let places = cx.background_spawn(async { work::watched() });
        self._watch = cx.spawn(async move |this, cx| {
            let places = places.await;
            let changes = cx.update(|cx| {
                crate::watch::places(places, SETTLES, cx, move |cx| {
                    let _ = this.update(cx, |this, cx| this.load(cx));
                })
            });
            changes.await;
        });
    }

    /// Has kalfa change something, and shows what came of it.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&Path) -> Result<()> + Send + 'static) {
        let root = self.root.clone();
        let changed = cx.background_spawn(async move { change(&root) });
        cx.spawn(async move |this, cx| {
            let changed = changed.await;
            let _ = this.update(cx, |this, cx| {
                if let Err(error) = changed {
                    fail(format!("{error:#}"), cx);
                }
                this.load(cx);
            });
        })
        .detach();
    }

    fn add(&mut self, is_later: bool, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What needs doing?"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, move |this, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                let more = this.adding.as_ref().is_some_and(|(_, input, _)| !input.read(cx).value().trim().is_empty());
                this.finish(cx);
                if more {
                    this.add(is_later, window, cx);
                }
            }
            // The window loses the focus too, as while something is copied from another app.
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.adding = Some((is_later, input, events));
        cx.notify();
    }

    fn edit(&mut self, note: Note, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 12).default_value(note.text()));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { secondary: true, .. } => this.finish(cx),
            InputEvent::Blur if window.is_window_active() => this.finish(cx),
            _ => {}
        });
        self.editing = Some(Editing { note, input, _events: events });
        cx.notify();
    }

    /// Keeps what was written, on a note or for a new one.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        for change in self.written(cx) {
            self.change(cx, change);
        }
    }

    /// What was written ends, with how it is kept.
    fn written(&mut self, cx: &App) -> Vec<Change> {
        let mut changes: Vec<Change> = Vec::new();
        if let Some((is_later, input, _)) = self.adding.take() {
            let words = input.read(cx).value().trim().to_owned();
            if !words.is_empty() {
                changes.push(Box::new(move |root| work::add(root, &words, is_later)));
            }
        }
        if let Some(Editing { note, input, .. }) = self.editing.take() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() && text != note.text() {
                changes.push(Box::new(move |root| work::write(root, &note, &text)));
            }
        }
        changes
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && (self.adding.is_some() || self.editing.is_some()) {
            // A note that was only begun is given up; one that was there keeps what was written on it.
            self.adding = None;
            self.finish(cx);
            self.focus.focus(window, cx);
        }
    }

    fn put(&mut self, note: Note, becomes: Becomes, cx: &mut Context<Self>) {
        self.change(cx, move |root| work::put(root, &note, becomes));
    }

    fn move_to(&mut self, item: Item, column: Column, cx: &mut Context<Self>) {
        match (item.put_in(column), item) {
            (Some(Move::HandOver), Item::Note(note)) => self.hand_over(&note, Taker::NewAgent, cx),
            (Some(Move::Put(becomes)), Item::Note(note) | Item::Ended(Ended::Note(note))) => {
                self.put(note, becomes, cx)
            }
            (Some(Move::Put(becomes)), Item::Outcome(ended)) => self.put(ended.note, becomes, cx),
            (Some(Move::BeginAnew), Item::Outcome(ended)) => {
                self.change(cx, move |root| work::begin_anew(root, &ended.note));
            }
            (Some(Move::Finish), Item::Task(task)) => self.finish_task(task.id, cx),
            (Some(Move::Reopen), Item::Outcome(Outcome { task, .. }) | Item::Ended(Ended::Task(task))) => {
                self.change(cx, move |root| work::reopen(root, &task.id));
            }
            _ => {}
        }
    }

    fn finish_task(&mut self, task: String, cx: &mut Context<Self>) {
        self.change(cx, move |root| work::finish(root, &task));
    }

    /// The agent that has a task, for as long as its pane is there; none in it before the daemon says which that is.
    fn agent_of(&self, task: &str, state: &State) -> Option<Option<PaneId>> {
        let is_there = |id: &PaneId| state.panes.get(id).is_some_and(|pane| pane.exited.is_none());
        self.handed.get(task).copied().filter(|pane| pane.as_ref().is_none_or(is_there))
    }

    /// Goes to the agent that has a task, if one has.
    fn go_to_agent(&self, task: &str, cx: &mut Context<Self>) -> bool {
        let agent = self.agent_of(task, &hub::state(cx));
        if let Some(Some(pane)) = agent {
            hub::focus(pane, cx);
        }
        agent.is_some()
    }

    /// Asks the daemon to give an agent a task.
    fn give(&mut self, task: String, request: Request, cx: &mut Context<Self>) {
        let has_it = if let Request::Prompt { pane, .. } = &request { Some(*pane) } else { None };
        let given = ask(request, cx);
        self.handed.insert(task.clone(), has_it);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let given = given.await;
            let _ = this.update(cx, |this, cx| {
                match given {
                    Ok(answer) => drop(this.handed.insert(task, has_it.or(answer["pane"].as_u64()))),
                    Err(error) => {
                        this.handed.remove(&task);
                        fail(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Makes the task of a note and gives it to an agent.
    fn hand_over(&mut self, note: &Note, taker: Taker, cx: &mut Context<Self>) {
        if !self.starting.insert(note.id.clone()) {
            return;
        }
        cx.notify();
        let branch = (taker == Taker::InWorktree).then(|| branch_for(note.title()));
        let made = cx.background_spawn({
            let (root, note, branch) = (self.root.clone(), note.clone(), branch.clone());
            async move { work::start(&root, &note, branch.as_deref()) }
        });
        let (note, root) = (note.clone(), self.root.clone());
        cx.spawn(async move |this, cx| {
            let made = made.await;
            let _ = this.update(cx, |this, cx| {
                let task = match made {
                    Ok(task) => task,
                    Err(error) => {
                        this.starting.remove(&note.id);
                        cx.notify();
                        return fail(format!("{error:#}"), cx);
                    }
                };
                let text = [note.title(), &note.details()].join("\n\n");
                let prompt = format!("{}\n\n{}", text.trim(), takes_up(&task));
                let request = if let Taker::Open(pane) = taker {
                    Request::Prompt { pane, text: prompt, now: false }
                } else {
                    Request::NewAgent(NewAgent {
                        prompt: Some(prompt),
                        cwd: Some(root),
                        worktree: branch,
                        // The user may have more to hand out, and a click on the card goes there.
                        background: true,
                        ..NewAgent::default()
                    })
                };
                this.give(task, request, cx);
                this.load(cx);
            });
        })
        .detach();
    }

    /// Has a new agent go on with a task, where its branch is checked out.
    fn go_on(&mut self, task: &Work, cx: &mut Context<Self>) {
        if self.go_to_agent(&task.id, cx) {
            return;
        }
        self.handed.insert(task.id.clone(), None);
        cx.notify();
        let (root, branch, id) = (self.root.clone(), task.branch.clone(), task.id.clone());
        let prompt = format!("Go on with \"{}\".\n\n{}", task.goal, takes_up(&id));
        let place = cx.background_spawn(async move {
            branch.and_then(|branch| casterm_git::checkout_of(&root, &branch)).unwrap_or(root)
        });
        cx.spawn(async move |this, cx| {
            let agent =
                NewAgent { prompt: Some(prompt), cwd: Some(place.await), background: true, ..NewAgent::default() };
            let _ = this.update(cx, |this, cx| this.give(id, Request::NewAgent(agent), cx));
        })
        .detach();
    }

    /// The agents in the project's folder that have nothing to do, by what they said last.
    fn free_agents(&self, state: &State) -> Vec<(PaneId, String)> {
        // However a path is written, as by a link to it, it is the same folder.
        let whole = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let root = whole(&self.root);
        let named = |pane: &Pane| {
            let agent =
                pane.agent.as_ref().filter(|agent| matches!(agent.state, AgentState::Idle | AgentState::Done))?;
            if pane.exited.is_some() || !whole(&pane.cwd).starts_with(&root) {
                return None;
            }
            let about: String = agent.message.as_ref().unwrap_or(&pane.title).chars().take(ABOUT).collect();
            Some((pane.id, format!("{}: {about}", agents::name(agent)).trim_end_matches(": ").to_owned()))
        };
        state.panes.values().filter_map(named).collect()
    }

    fn render_column(
        &self,
        column: Column,
        count: usize,
        add: Option<IconButton>,
        cards: Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        look::column(name(column), count, add, cx)
            .child(look::cards(column as usize).children(cards))
            .into_any_element()
    }

    fn render_notes(&self, notes: &[Note], is_later: bool, cx: &mut Context<Self>) -> AnyElement {
        let column = if is_later { Column::Later } else { Column::ToDo };
        let add = icon_button("add", IconName::Plus, "Write something down")
            .on_click(cx.listener(move |this, _, window, cx| this.add(is_later, window, cx)));
        let adding = self.adding.as_ref().filter(|(later, ..)| *later == is_later).map(|(_, input, _)| input.clone());
        let waiting: Vec<&Note> = notes.iter().filter(|note| !self.starting.contains(&note.id)).collect();
        let count = waiting.len();
        let cards = adding
            .map(|input| Input::new(&input).text_color(cx.tones().ink.text).small().into_any_element())
            .into_iter();
        let cards = cards.chain(waiting.into_iter().map(|note| self.render_note(note, is_later, cx))).collect();
        self.render_column(column, count, Some(add), cards, cx)
    }

    fn render_note(&self, note: &Note, is_later: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.note.id == note.id) {
            return Textarea::new(&editing.input).text_color(cx.tones().ink.text).into_any_element();
        }
        let (view, own, handing, item) = (cx.entity(), note.clone(), note.clone(), Item::Note(note.clone()));
        let card = self
            .face(&item, cx)
            .child(look::offer("Hand to an agent", IconName::Bot, cx).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.hand_over(&handing, Taker::NewAgent, cx);
            })))
            .on_click({
                let note = note.clone();
                cx.listener(move |this, _, window, cx| this.edit(note.clone(), window, cx))
            });
        carried(card, item, self, cx)
            .context_menu(move |menu, _, cx| {
                let hand = |taker: Taker| {
                    let (view, note) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.hand_over(&note, taker, cx));
                    }
                };
                let put = |becomes: Becomes| {
                    let (view, note) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.put(note.clone(), becomes, cx));
                    }
                };
                let free = view.read(cx).free_agents(&hub::state(cx));
                let menu = menu
                    .item(PopupMenuItem::new("Hand to a new agent").on_click(hand(Taker::NewAgent)))
                    .item(PopupMenuItem::new("Hand to a new agent in a worktree").on_click(hand(Taker::InWorktree)));
                let menu = free.into_iter().fold(menu, |menu, (pane, name)| {
                    menu.item(PopupMenuItem::new(format!("Hand to {name}")).on_click(hand(Taker::Open(pane))))
                });
                let aside = if is_later {
                    PopupMenuItem::new("Back to To do").on_click(put(Becomes::ToDo))
                } else {
                    PopupMenuItem::new("Put off for later").on_click(put(Becomes::Later))
                };
                menu.separator()
                    .item(aside)
                    .item(PopupMenuItem::new("Done").on_click(put(Becomes::Done)))
                    .item(PopupMenuItem::new("Drop it").on_click(put(Becomes::Dropped)))
            })
            .into_any_element()
    }

    fn render_in_progress(&self, board: &Board, cx: &mut Context<Self>) -> AnyElement {
        let state = hub::state(cx);
        let ink = cx.tones().ink;
        let starting = board.notes.iter().chain(&board.later).filter(|note| self.starting.contains(&note.id));
        let mut cards: Vec<AnyElement> = starting
            .map(|note| {
                let card = look::card(format!("note-{}", note.id), note.title().to_owned(), "", cx);
                card.child(div().text_size(px(12.0)).text_color(ink.faint).child("An agent gets it")).into_any_element()
            })
            .collect();
        let tasks = board.open.iter().filter(|task| task.column(&state) == Column::InProgress);
        let (with_agent, alone): (Vec<_>, Vec<_>) =
            tasks.partition(|task| task.pane(&state).is_some() || self.agent_of(&task.id, &state).is_some());
        cards.extend(with_agent.into_iter().chain(alone).map(|task| self.render_task(task, cx)));
        self.render_column(Column::InProgress, cards.len(), None, cards, cx)
    }

    /// What asks the user something or has ended its turn, after what has ended and waits for their yes.
    fn render_for_you(&self, board: &Board, cx: &mut Context<Self>) -> AnyElement {
        let state = hub::state(cx);
        let mut cards: Vec<AnyElement> = board.results.iter().map(|ended| self.render_result(ended, cx)).collect();
        let tasks = board.open.iter().filter(|task| task.column(&state) == Column::ForYou);
        cards.extend(tasks.map(|task| self.render_task(task, cx)));
        self.render_column(Column::ForYou, cards.len(), None, cards, cx)
    }

    /// A task with the light of the agent that works on it.
    fn task_face(&self, task: &Work, cx: &App) -> Stateful<Div> {
        let (state, ink) = (hub::state(cx), cx.tones().ink);
        let agent = task.pane(&state).and_then(|pane| Some((pane.id, pane.agent.as_ref()?)));
        let next = task.next_step().map(|step| format!("Next: {step}"));
        let is_handed = self.agent_of(&task.id, &state).is_some();
        let words = match &agent {
            // Its own words while it works say what stands on the card already.
            Some((_, agent)) => match agent.state {
                AgentState::Blocked => agents::words(agent),
                AgentState::Idle | AgentState::Done => "Its turn has ended".into(),
                state => agents::state_in_words(state),
            },
            None if is_handed => "An agent has it".into(),
            None => "Nobody works on it".into(),
        };
        let foot = h_flex()
            .gap(px(7.0))
            .text_size(px(12.0))
            .text_color(ink.faint)
            .children(agent.as_ref().map(|(_, agent)| agents::light(agent.state, cx)))
            .child(div().flex_1().min_w_0().truncate().child(words))
            .children(task.steps().map(|(done, all)| div().flex_none().child(format!("{done}/{all}"))));
        let card = look::card(format!("task-{}", task.id), task.goal.clone(), &next.unwrap_or_default(), cx);
        card.child(foot.mt(px(2.0)))
    }

    /// A task, of which a click goes to its agent.
    fn render_task(&self, task: &Work, cx: &mut Context<Self>) -> AnyElement {
        let (state, item) = (hub::state(cx), Item::Task(task.clone()));
        let is_handed = self.agent_of(&task.id, &state).is_some();
        let agent = task.pane(&state).filter(|pane| pane.agent.is_some()).map(|pane| pane.id);
        let card = self.face(&item, cx);
        let card = match agent {
            Some(pane) => card.on_click(move |_, _, cx| hub::focus(pane, cx)),
            None if is_handed => {
                let id = task.id.clone();
                card.on_click(cx.listener(move |this, _, _, cx| {
                    this.go_to_agent(&id, cx);
                }))
            }
            None => {
                let task = task.clone();
                let offer = look::offer("Go on with it", IconName::Bot, cx);
                card.child(offer.on_click(cx.listener(move |this, _, _, cx| this.go_on(&task, cx))))
            }
        };
        let (view, id) = (cx.entity(), task.id.clone());
        carried(card, item, self, cx)
            .context_menu(move |menu, _, _| {
                let (view, id) = (view.clone(), id.clone());
                menu.item(PopupMenuItem::new("Done").on_click(move |_, _, cx| {
                    view.update(cx, |this, cx| this.finish_task(id.clone(), cx));
                }))
            })
            .into_any_element()
    }

    /// Work whose task has ended, which the user accepts or has go on.
    fn render_result(&self, ended: &Outcome, cx: &mut Context<Self>) -> AnyElement {
        let item = Item::Outcome(ended.clone());
        let accept = item.clone();
        let card = self.face(&item, cx).child(
            look::offer("Accept it", IconName::Check, cx)
                .on_click(cx.listener(move |this, _, _, cx| this.move_to(accept.clone(), Column::Done, cx))),
        );
        let (view, own) = (cx.entity(), item.clone());
        carried(card, item, self, cx)
            .context_menu(move |menu, _, _| {
                let to = |column: Column| {
                    let (view, item) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| this.move_to(item.clone(), column, cx));
                    }
                };
                menu.item(PopupMenuItem::new("Accept it").on_click(to(Column::Done)))
                    .item(PopupMenuItem::new("Open it again").on_click(to(Column::InProgress)))
                    .item(PopupMenuItem::new("Begin anew").on_click(to(Column::ToDo)))
            })
            .into_any_element()
    }

    fn render_done(&self, done: &[Ended], cx: &mut Context<Self>) -> AnyElement {
        let cards = done.iter().map(|ended| {
            let again = if matches!(ended, Ended::Task(_)) { Column::InProgress } else { Column::ToDo };
            let (view, item) = (cx.entity(), Item::Ended(ended.clone()));
            carried(self.face(&item, cx), item.clone(), self, cx)
                .context_menu(move |menu, _, _| {
                    let (view, item) = (view.clone(), item.clone());
                    menu.item(PopupMenuItem::new("Open it again").on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.move_to(item.clone(), again, cx));
                    }))
                })
                .into_any_element()
        });
        let cards: Vec<_> = cards.collect();
        self.render_column(Column::Done, done.len(), None, cards, cx)
    }
}

/// How much of what an agent said names it in a menu.
const ABOUT: usize = 32;

/// How an agent makes a task its own, in any harness.
fn takes_up(task: &str) -> String {
    format!(
        "This is the task {task} of kalfa: `kalfa planner task switch {task}` makes it this session's, and says where it \
         stands. If it has no finish line, give it one with `kalfa planner task update --done-when`."
    )
}

/// What an autonomous task needs of the user where it ended without being done.
fn needs(end: &End) -> String {
    match end {
        End::Design => "Its design waits for you".to_owned(),
        End::Stopped { reason } => format!("It stopped: {}", reason.replace('-', " ")),
        End::Other => "It needs you".to_owned(),
    }
}

impl Holds for WorkBoard {
    type Card = Item;

    fn hand(&self) -> &Hand<Item> {
        &self.hand
    }

    fn hand_mut(&mut self) -> &mut Hand<Item> {
        &mut self.hand
    }

    fn face(&self, item: &Item, cx: &App) -> Stateful<Div> {
        match item {
            Item::Note(note) => {
                let condition = note.condition.as_ref().filter(|_| note.is_put_off());
                let foot = condition.map(|condition| foot(cx.tones().ink.faint).child(format!("When {condition}")));
                look::card(format!("note-{}", note.id), note.title().to_owned(), &note.details(), cx).children(foot)
            }
            Item::Task(task) => self.task_face(task, cx),
            Item::Outcome(Outcome { note, task }) => {
                let words = task.end.as_ref().map_or_else(|| "It has ended, and waits for your yes".to_owned(), needs);
                let foot = foot(cx.tones().asks.light).child(words);
                look::card(format!("result-{}", note.id), note.title().to_owned(), "", cx).child(foot)
            }
            Item::Ended(ended) => {
                let since = ended.at().map(elapsed);
                let since = since.map(|time| if time == "now" { "Just now".into() } else { format!("{time} ago") });
                // An autonomous one may have ended where it needs the user.
                let (id, waits) = match ended {
                    Ended::Task(task) => (&task.id, task.end.as_ref().map(needs)),
                    Ended::Note(note) => (&note.id, None),
                };
                let color = if waits.is_some() { cx.tones().asks.light } else { cx.tones().ink.faint };
                let foot = waits.or(since).map(|words| foot(color).child(words));
                let card = look::card(format!("done-{id}"), ended.title().to_owned(), "", cx);
                card.text_color(cx.tones().ink.faint).children(foot)
            }
        }
    }

    fn stands(&self, item: &Item, column: usize, cx: &App) -> Stands {
        let column = COLUMNS[column];
        match item.put_in(column) {
            Some(to) => Stands::Takes(Some(to.words())),
            None if item.column(&hub::state(cx)) == column => Stands::Own,
            None => Stands::Refuses(item.goes().into()),
        }
    }

    fn put_down(&mut self, item: Item, column: usize, cx: &mut Context<Self>) {
        self.hand.lands = Some(item.clone());
        self.move_to(item, COLUMNS[column], cx);
    }
}

/// What stands below on a card.
fn foot(color: Hsla) -> Div {
    div().text_size(px(12.0)).text_color(color)
}

impl Render for WorkBoard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = match &self.known {
            Known::There(board) => board.clone(),
            Known::Trouble(why) => {
                let again =
                    pill("again", "Ask again", Pill::Soft).on_click(cx.listener(|this, _, _, cx| this.load(cx)));
                let trouble = trouble("kalfa does not say what there is to do", why.clone(), [again], cx);
                return div().size_full().track_focus(&self.focus).child(trouble).into_any_element();
            }
            Known::NotYet | Known::Absent => return div().into_any_element(),
        };
        let columns = COLUMNS.map(|column| match column {
            Column::ToDo => self.render_notes(&board.notes, false, cx),
            Column::InProgress => self.render_in_progress(&board, cx),
            Column::ForYou => self.render_for_you(&board, cx),
            Column::Done => self.render_done(&board.done, cx),
            Column::Later => self.render_notes(&board.later, true, cx),
        });
        let columns = held::board(self, columns.into(), window, cx);
        let trouble = board.trouble.map(|why| {
            div().px(px(18.0)).pt(px(10.0)).text_size(px(12.0)).text_color(cx.tones().asks.light).child(why)
        });
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .children(trouble)
            .child(div().flex_1().min_h_0().child(columns))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use casterm_server::kalfa::work::{Becomes, Column, Ended, Note, Outcome, Task};
    use serde_json::json;

    use super::{Item, Move};

    fn note(state: &str) -> Note {
        let note = json!({ "id": "n1", "version": "v", "layer": "project", "state": state, "title": "The tax", "made": { "at": "2026-12-02" } });
        serde_json::from_value(note).unwrap()
    }

    fn task(status: &str) -> Task {
        serde_json::from_value(json!({ "id": "tax", "goal": "The tax", "status": status, "updated": "2026-12-02" }))
            .unwrap()
    }

    #[test]
    fn a_card_says_where_it_goes() {
        let goes = |item: Item| item.goes();
        assert_eq!(goes(Item::Ended(Ended::Task(task("closed")))), "Goes only to In progress");
        assert_eq!(goes(Item::Ended(Ended::Note(note("done")))), "Goes only to To do or Later");
        assert_eq!(goes(Item::Note(note("inbox"))), "Goes only to In progress, Done or Later");
    }

    #[test]
    fn a_card_goes_where_kalfa_has_a_step_for_it() {
        let columns = [Column::ToDo, Column::InProgress, Column::ForYou, Column::Done, Column::Later];
        let moves = |item: Item| columns.map(|column| item.put_in(column));
        let done = || Some(Move::Put(Becomes::Done));
        assert_eq!(
            moves(Item::Note(note("inbox"))),
            [None, Some(Move::HandOver), None, done(), Some(Move::Put(Becomes::Later))]
        );
        assert_eq!(
            moves(Item::Note(note("deferred"))),
            [Some(Move::Put(Becomes::ToDo)), Some(Move::HandOver), None, done(), None]
        );
        assert_eq!(moves(Item::Task(task("open"))), [None, None, None, Some(Move::Finish), None]);
        let ended = Outcome { note: note("inbox"), task: task("closed") };
        assert_eq!(moves(Item::Outcome(ended)), [Some(Move::BeginAnew), Some(Move::Reopen), None, done(), None]);
        assert_eq!(moves(Item::Ended(Ended::Task(task("closed")))), [None, Some(Move::Reopen), None, None, None]);
        assert_eq!(
            moves(Item::Ended(Ended::Note(note("done")))),
            [Some(Move::Put(Becomes::ToDo)), None, None, None, Some(Move::Put(Becomes::Later))]
        );
    }
}
