//! What kalfa has of a project, as a board: notes of what is to be done, the tasks that agents work on, what is done, and
//! what was put off. A note can be handed to an agent, which makes a task of it, and a task that nobody works on goes on
//! with a new one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use casterm_proto::request::NewAgent;
use casterm_proto::{AgentState, PaneId, Request, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
use gpui_kit::component::{ActiveTheme, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{branch_for, look};
use crate::kalfa::work::{self, Becomes, End, Ended, Note, Task as Work, Work as Board};
use crate::ui::{DragLabel, Pill, elapsed, icon_button, pill, trouble};
use crate::window::agents;
use crate::window::hub::{self, Hub, ask, fail};
use crate::window::theme::ActiveTones;

pub struct WorkBoard {
    root: PathBuf,
    known: Known,
    /// The new note that is being written, and whether for later.
    adding: Option<(bool, Entity<InputState>, Subscription)>,
    editing: Option<Editing>,
    /// The cards of notes that an agent got and has made no task of yet, and of tasks that one is to go on with, with the
    /// agent's pane once it has one.
    handed: HashMap<String, Option<PaneId>>,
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

#[derive(Clone)]
struct DraggedNote(Note);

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
            handed: HashMap::new(),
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
        self.known = match answer {
            Ok(Some(board)) => Known::There(board),
            Ok(None) => Known::Absent,
            Err(error) => Known::Trouble(format!("{error:#}")),
        };
        if let Known::There(board) = &self.known {
            let state = hub::state(cx);
            let notes = board.notes.iter().chain(&board.later).map(note_card);
            let tasks = board.in_work.iter().filter(|task| task.pane(&state).is_none()).map(task_card);
            let waiting: HashSet<String> = notes.chain(tasks).collect();
            self.handed.retain(|card, _| waiting.contains(card));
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

    /// The agent that has a card, for as long as its pane is there; none in it before the daemon says which that is.
    fn agent_of(&self, card: &str, state: &State) -> Option<Option<PaneId>> {
        let is_there = |id: &PaneId| state.panes.get(id).is_some_and(|pane| pane.exited.is_none());
        self.handed.get(card).copied().filter(|pane| pane.as_ref().is_none_or(is_there))
    }

    /// Goes to the agent that has a card, if one has.
    fn go_to_agent(&self, card: &str, cx: &mut Context<Self>) -> bool {
        let agent = self.agent_of(card, &hub::state(cx));
        if let Some(Some(pane)) = agent {
            hub::focus(pane, cx);
        }
        agent.is_some()
    }

    /// Starts an agent on what a card is about.
    fn start_agent(&mut self, card: String, agent: NewAgent, cx: &mut Context<Self>) {
        let started = ask(Request::NewAgent(agent), cx);
        self.handed.insert(card.clone(), None);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let started = started.await;
            let _ = this.update(cx, |this, cx| {
                match started {
                    Ok(answer) => drop(this.handed.insert(card, answer["pane"].as_u64())),
                    Err(error) => {
                        this.handed.remove(&card);
                        fail(error, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Hands a note to an agent, which makes a task of it.
    fn hand_over(&mut self, note: &Note, worktree: bool, cx: &mut Context<Self>) {
        if self.go_to_agent(&note_card(note), cx) {
            return;
        }
        let (id, text) = (&note.id, [note.title(), &note.details()].join("\n\n"));
        let prompt = format!(
            "{}\n\nThis is note {id} of kalfa: start a task for it, and then say so in the note with \
             `kalfa planner note change {id} --task <task> --state done --result \"Became the task <task>\"`.",
            text.trim()
        );
        let worktree = worktree.then(|| branch_for(note.title()));
        let cwd = Some(self.root.clone());
        self.start_agent(note_card(note), NewAgent { prompt: Some(prompt), cwd, worktree, ..NewAgent::default() }, cx);
    }

    /// Has a new agent go on with a task, where its branch is checked out.
    fn go_on(&mut self, task: &Work, cx: &mut Context<Self>) {
        let card = task_card(task);
        if self.go_to_agent(&card, cx) {
            return;
        }
        self.handed.insert(card.clone(), None);
        cx.notify();
        let (root, branch, id) = (self.root.clone(), task.branch.clone(), &task.id);
        let prompt = format!(
            "Go on with task {id} of kalfa: `kalfa planner task switch {id}` makes it this session's, and says where it \
             stands."
        );
        let place = cx.background_spawn(async move {
            branch.and_then(|branch| casterm_git::checkout_of(&root, &branch)).unwrap_or(root)
        });
        cx.spawn(async move |this, cx| {
            let agent = NewAgent { prompt: Some(prompt), cwd: Some(place.await), ..NewAgent::default() };
            let _ = this.update(cx, |this, cx| this.start_agent(card, agent, cx));
        })
        .detach();
    }

    fn render_notes(&self, notes: &[Note], is_later: bool, cx: &mut Context<Self>) -> AnyElement {
        let (index, name, becomes) = if is_later { (3, "Later", Becomes::Later) } else { (0, "Notes", Becomes::ToDo) };
        let add = icon_button("add", IconName::Plus, "Write something down")
            .on_click(cx.listener(move |this, _, window, cx| this.add(is_later, window, cx)));
        let adding = self.adding.as_ref().filter(|(later, ..)| *later == is_later).map(|(_, input, _)| input.clone());
        let cards: Vec<AnyElement> = notes.iter().map(|note| self.render_note(note, is_later, cx)).collect();
        let ids: HashSet<String> = notes.iter().map(|note| note.id.clone()).collect();
        look::column(index, name, notes.len(), Some(add), cx)
            .child(
                look::cards(index, cx)
                    .drag_over::<DraggedNote>(|column, _, _, cx| column.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(move |this, DraggedNote(note): &DraggedNote, _, cx| {
                        if !ids.contains(&note.id) {
                            this.put(note.clone(), becomes, cx);
                        }
                    }))
                    .children(adding.map(|input| Input::new(&input).small()))
                    .children(cards),
            )
            .into_any_element()
    }

    fn render_note(&self, note: &Note, is_later: bool, cx: &mut Context<Self>) -> AnyElement {
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.note.id == note.id) {
            return Textarea::new(&editing.input).into_any_element();
        }
        let ink = cx.tones().ink;
        let card = note_card(note);
        let is_handed = self.agent_of(&card, &hub::state(cx)).is_some();
        let foot = match &note.condition {
            _ if is_handed => Some("An agent has it".to_owned()),
            Some(condition) if is_later => Some(format!("When {condition}")),
            _ => None,
        };
        let title: SharedString = note.title().to_owned().into();
        let (view, own, handing, dragged) = (cx.entity(), note.clone(), note.clone(), DraggedNote(note.clone()));
        look::card(card, title.clone(), &note.details(), cx)
            .children(foot.map(|foot| div().text_size(px(12.0)).text_color(ink.faint).child(foot)))
            .when(!is_handed, |card| {
                card.child(look::offer("Hand to an agent", cx).on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.hand_over(&handing, false, cx);
                })))
            })
            .on_click({
                let note = note.clone();
                cx.listener(move |this, _, window, cx| this.edit(note.clone(), window, cx))
            })
            .on_drag(dragged, move |_, _, _, cx| cx.new(|_| DragLabel::new(title.clone())))
            .context_menu(move |menu, _, _| {
                let doing = |act: fn(&mut Self, Note, &mut Context<Self>)| {
                    let (view, note) = (view.clone(), own.clone());
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        view.update(cx, |this, cx| act(this, note.clone(), cx));
                    }
                };
                let aside = if is_later {
                    PopupMenuItem::new("Back to the notes")
                        .on_click(doing(|it, note, cx| it.put(note, Becomes::ToDo, cx)))
                } else {
                    PopupMenuItem::new("Put off for later")
                        .on_click(doing(|it, note, cx| it.put(note, Becomes::Later, cx)))
                };
                menu.item(
                    PopupMenuItem::new("Hand to an agent")
                        .on_click(doing(|it, note, cx| it.hand_over(&note, false, cx))),
                )
                .item(
                    PopupMenuItem::new("Hand to an agent in a new worktree")
                        .on_click(doing(|it, note, cx| it.hand_over(&note, true, cx))),
                )
                .separator()
                .item(aside)
                .item(PopupMenuItem::new("Done").on_click(doing(|it, note, cx| it.put(note, Becomes::Done, cx))))
                .item(PopupMenuItem::new("Drop it").on_click(doing(|it, note, cx| it.put(note, Becomes::Dropped, cx))))
            })
            .into_any_element()
    }

    fn render_in_work(&self, tasks: &[Work], cx: &mut Context<Self>) -> AnyElement {
        let state = hub::state(cx);
        let (with_agent, alone): (Vec<_>, Vec<_>) = tasks.iter().partition(|task| task.pane(&state).is_some());
        let tasks_in_order = with_agent.into_iter().chain(alone);
        let cards: Vec<AnyElement> = tasks_in_order.map(|task| self.render_task(task, cx)).collect();
        look::column(1, "In work", tasks.len(), None, cx)
            .child(
                look::cards(1, cx)
                    .drag_over::<DraggedNote>(|column, _, _, cx| column.bg(cx.theme().drop_target))
                    .on_drop(
                        cx.listener(|this, DraggedNote(note): &DraggedNote, _, cx| this.hand_over(note, false, cx)),
                    )
                    .children(cards),
            )
            .into_any_element()
    }

    /// A task with the light of the agent that works on it, which a click goes to.
    fn render_task(&self, task: &Work, cx: &mut Context<Self>) -> AnyElement {
        let (state, ink) = (hub::state(cx), cx.tones().ink);
        let agent = task.pane(&state).and_then(|pane| Some((pane.id, pane.agent.as_ref()?)));
        let (name, next) = (task_card(task), task.next_step().map(|step| format!("Next: {step}")));
        let is_handed = self.agent_of(&name, &state).is_some();
        let words = match &agent {
            // Its own words while it works say what stands on the card already.
            Some((_, agent)) if agent.state == AgentState::Blocked => agents::words(agent),
            Some((_, agent)) => agents::state_in_words(agent.state),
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
        let card = look::card(name.clone(), task.goal.clone(), &next.unwrap_or_default(), cx);
        let card = card.child(foot.mt(px(2.0)));
        match agent {
            Some((pane, _)) => card.on_click(move |_, _, cx| hub::focus(pane, cx)),
            None if is_handed => card.on_click(cx.listener(move |this, _, _, cx| {
                this.go_to_agent(&name, cx);
            })),
            None => {
                let task = task.clone();
                card.child(
                    look::offer("Go on with it", cx).on_click(cx.listener(move |this, _, _, cx| this.go_on(&task, cx))),
                )
            }
        }
        .into_any_element()
    }

    fn render_done(&self, done: &[Ended], cx: &mut Context<Self>) -> AnyElement {
        let cards = done.iter().enumerate().map(|(index, ended)| {
            let since = ended.at().map(elapsed);
            let since = since.map(|time| if time == "now" { "Just now".into() } else { format!("{time} ago") });
            // An autonomous one may have ended where it needs the user.
            let waits = match ended {
                Ended::Task(task) => task.end.as_ref().map(|end| match end {
                    End::Design => "Its design waits for you".to_owned(),
                    End::Stopped { reason } => format!("It stopped: {}", reason.replace('-', " ")),
                    End::Other => "It needs you".to_owned(),
                }),
                Ended::Note(_) => None,
            };
            let color = if waits.is_some() { cx.tones().asks.light } else { cx.tones().ink.faint };
            let foot = waits.or(since).map(|foot| div().text_size(px(12.0)).text_color(color).child(foot));
            let muted = cx.theme().muted_foreground;
            look::card(format!("done-{index}"), ended.title().to_owned(), "", cx).text_color(muted).children(foot)
        });
        let cards: Vec<_> = cards.collect();
        look::column(2, "Done", done.len(), None, cx)
            .child(
                look::cards(2, cx)
                    .drag_over::<DraggedNote>(|column, _, _, cx| column.bg(cx.theme().drop_target))
                    .on_drop(cx.listener(|this, DraggedNote(note): &DraggedNote, _, cx| {
                        this.put(note.clone(), Becomes::Done, cx);
                    }))
                    .children(cards),
            )
            .into_any_element()
    }
}

fn note_card(note: &Note) -> String {
    format!("note-{}", note.id)
}

fn task_card(task: &Work) -> String {
    format!("task-{}", task.id)
}

impl Render for WorkBoard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        look::board(vec![
            self.render_notes(&board.notes, false, cx),
            self.render_in_work(&board.in_work, cx),
            self.render_done(&board.done, cx),
            self.render_notes(&board.later, true, cx),
        ])
        .track_focus(&self.focus)
        .on_key_down(cx.listener(Self::key))
        .into_any_element()
    }
}
