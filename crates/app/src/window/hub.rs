//! The window's side of the daemon: its state, kept current, and requests with their answers. Every view reaches it
//! through the functions here.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Display;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use anyhow::bail;
use casterm_git::github::{self, Check, CheckState, Listed, PullState};
use casterm_proto::client::{Connection, exchange, write_line};
use casterm_proto::database::Asked;
use casterm_proto::debugger::{DebuggerState, Program};
use casterm_proto::event::{Envelope, protocol};
use casterm_proto::http::{Exchange, Exchanges};
use casterm_proto::request::Exchanging;
use casterm_proto::testing::TestState;
use casterm_proto::{Event, PaneId, Reply, Request, Session, SessionId, State, paths};
use futures::channel::oneshot;
use gpui_kit::*;
use serde_json::Value;

use super::island::Note;
use super::windows;
use crate::search::Place;

pub struct Hub {
    pub state: Rc<State>,
    /// Whether the daemon has said yet what its state is.
    pub knows_state: bool,
    pub debugger: Rc<DebuggerState>,
    /// What agents asked the databases.
    pub queries: Rc<Vec<Asked>>,
    /// What became of the tests of each project, by where it starts, and which of them the daemon was asked about.
    tests: HashMap<PathBuf, Rc<TestState>>,
    tests_asked: HashSet<PathBuf>,
    /// The same of what was sent.
    exchanges: HashMap<PathBuf, Rc<Exchanges>>,
    exchanges_asked: HashSet<PathBuf>,
    /// The commits the end of whose checks the user was told, with whether that was a bad one.
    told_of: HashMap<String, bool>,
    /// What each language server that is not ready does.
    pub servers: BTreeMap<String, ServerState>,
    /// A line to show in a file whose editor may still be opening.
    pub reveal: Option<(PathBuf, u32)>,
    /// Since when there is no daemon to talk to.
    lost_since: Option<Instant>,
    /// Where the user went last, and the request that says so, until the daemon has answered it.
    going: Option<(u64, PaneId)>,
    requests: flume::Sender<Envelope>,
    asked: HashMap<u64, oneshot::Sender<Result<Value, String>>>,
    last_id: u64,
    /// Takes what the daemon says; the connection lasts as long as this.
    receiving: Task<()>,
}

#[derive(Clone, Debug)]
pub struct ServerState {
    pub languages: Vec<String>,
    pub status: String,
    /// The command that installs it, when it is missing.
    pub install: Option<String>,
}

pub type TakesText = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub enum HubEvent {
    /// The daemon is there, or there again, and knows nothing yet of what the window holds.
    Connected,
    /// The state changed.
    State,
    /// What else the daemon tells.
    Daemon(Event),
    /// A program starts under the debugger, or stops at another line.
    Debugging {
        program: Program,
        starts: bool,
    },
    /// The tests of a project have run.
    Tested(Rc<TestState>),
    /// A request the user had sent in the project at a root is over.
    Exchanged(PathBuf, Exchange),
    /// The checks that ran of what a pane shows are over.
    Checked {
        pane: PaneId,
        words: String,
        is_bad: bool,
    },
    /// The checks of the pull request of a session's branch are over.
    Judged {
        session: SessionId,
        pull: Listed,
    },
    /// The user is to choose one of some places.
    Choose {
        title: &'static str,
        places: Vec<Place>,
    },
    /// The user is to type a line, which `act` takes.
    AskText {
        title: String,
        text: String,
        act: TakesText,
    },
    /// Something happened that the user did or should know.
    Told(Note),
    Failed(String),
    /// The daemon became another version, which this window may not understand.
    Outdated,
}

impl EventEmitter<HubEvent> for Hub {}

struct TheHub(Entity<Hub>);

impl Global for TheHub {}

/// The daemon's state as the window knows it.
pub fn state(cx: &App) -> Rc<State> {
    Hub::of(cx).read(cx).state.clone()
}

/// Asks the daemon to do something; a failure is shown to the user.
pub fn request(request: Request, cx: &mut App) {
    Hub::of(cx).update(cx, |hub, _| hub.send(request));
}

/// Asks the daemon for an answer.
pub fn ask(request: Request, cx: &mut App) -> impl Future<Output = Result<Value, String>> + use<> {
    let (asked, answer) = oneshot::channel();
    Hub::of(cx).update(cx, |hub, _| {
        let id = hub.send(request);
        hub.asked.insert(id, asked);
    });
    async move { answer.await.unwrap_or_else(|_| Err("the daemon went away".into())) }
}

/// Goes to a pane, as [`windows::go_to`] does with the window that shows it. The state has it at once, and the daemon
/// says the same a moment later.
pub fn focus(pane: PaneId, cx: &mut App) {
    Hub::of(cx).update(cx, |hub, cx| {
        hub.going = Some((hub.send(Request::Focus { pane }), pane));
        if hub.go() {
            cx.emit(HubEvent::State);
            cx.notify();
        }
    });
}

/// What became of the tests of the project at a root. The daemon is asked for it once, and it changes as they run.
pub fn tests_of(root: &Path, cx: &mut App) -> Option<Rc<TestState>> {
    Hub::of(cx).update(cx, |hub, _| {
        if hub.tests_asked.insert(root.to_owned()) {
            hub.send(Request::Tested { cwd: root.to_owned() });
        }
        hub.tests.get(root).cloned()
    })
}

/// What was sent in the project at a root, which the daemon is asked for once.
pub fn exchanges_of(root: &Path, cx: &mut App) -> Option<Rc<Exchanges>> {
    Hub::of(cx).update(cx, |hub, _| {
        if hub.exchanges_asked.insert(root.to_owned()) {
            hub.send(Request::Exchange { root: root.to_owned(), action: Exchanging::Look });
        }
        hub.exchanges.get(root).cloned()
    })
}

/// Tells the user what became of the checks of a commit that a pane shows as something, if they ran as it last looked.
pub fn checked(pane: PaneId, (commit, of): (&str, &str), ran: bool, checks: &[Check], cx: &mut App) {
    let worst = github::worst(checks);
    if have_ended(commit, ran, worst, cx) {
        let (words, is_bad) = (format!("{of}: {}", github::words(checks)), worst.is_some_and(CheckState::is_bad));
        emit(HubEvent::Checked { pane, words, is_bad }, cx);
    }
}

/// Tells the user how the checks of the pull request of a session's branch went, if they ran since it was last looked at.
pub fn judged(session: &Session, pull: &Listed, ran: bool, cx: &mut App) {
    if pull.state == PullState::Open && have_ended(&pull.commit, ran, pull.checks, cx) {
        emit(HubEvent::Judged { session: session.id, pull: pull.clone() }, cx);
    }
}

/// Whether the user is to hear now that the checks of a commit are over. Several views may know it, and the first to find
/// out says so, of those that knew them to run.
fn have_ended(commit: &str, ran: bool, now: Option<CheckState>, cx: &mut App) -> bool {
    Hub::of(cx).update(cx, |hub, _| match now {
        Some(now) if now.is_over() => ran && hub.told_of.insert(commit.to_owned(), now.is_bad()) != Some(now.is_bad()),
        // Run again, they end again.
        Some(_) => {
            hub.told_of.remove(commit);
            false
        }
        None => false,
    })
}

/// Tells the user what happened.
pub fn tell(note: Note, cx: &mut App) {
    emit(HubEvent::Told(note), cx);
}

/// Tells the user what went wrong.
pub fn fail(error: impl Display, cx: &mut App) {
    emit(HubEvent::Failed(error.to_string()), cx);
}

/// Lets the user choose one of some places, and goes there.
pub fn choose(title: &'static str, places: Vec<Place>, cx: &mut App) {
    emit(HubEvent::Choose { title, places }, cx);
}

/// Asks the user for a line of text over the window, and does something with it.
pub fn ask_for_text(
    title: impl Into<String>,
    text: impl Into<String>,
    cx: &mut App,
    act: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    emit(HubEvent::AskText { title: title.into(), text: text.into(), act: Rc::new(act) }, cx);
}

/// Types something into the prompt of the agent nearest to a pane, and goes there.
pub fn tell_agent_near(pane: PaneId, text: String, cx: &mut App) {
    match state(cx).agent_near(pane) {
        Some(agent) => {
            request(Request::Send { pane: agent, text, enter: false }, cx);
            windows::go_to(agent, cx);
        }
        None => fail("No agent is open in this session", cx),
    }
}

/// The end of what a program wrote, as much as an agent needs to begin with. It can ask for the rest.
pub fn last_of<'a>(lines: impl DoubleEndedIterator<Item = &'a str>) -> String {
    const LINES: usize = 60;
    const LENGTH: usize = 6000;
    let (mut last, mut length) = (Vec::new(), 0);
    for line in lines.rev().take(LINES) {
        length += line.len() + 1;
        if length > LENGTH {
            break;
        }
        last.push(line);
    }
    last.reverse();
    last.join("\n").trim().to_owned()
}

fn emit(event: HubEvent, cx: &mut App) {
    Hub::of(cx).update(cx, |_, cx| cx.emit(event));
}

pub enum FromDaemon {
    Connected,
    Newer,
    Lost,
    Reply(Reply),
}

/// A daemon that is away for less than this is only replaced by a newer one.
const LOST_AFTER: Duration = Duration::from_millis(800);
const RETRY: Duration = Duration::from_millis(150);

impl Hub {
    /// Connects the windows to the daemon.
    pub fn start(cx: &mut App) {
        let (requests, to_send) = flume::unbounded();
        let (replies, received) = flume::unbounded();
        std::thread::Builder::new()
            .name("daemon".into())
            .spawn(move || connect(&to_send, &replies))
            .expect("a thread for the daemon's connection");
        Self::listen(requests, received, cx);
    }

    /// Asks a daemon through one channel, and hears from it through the other.
    pub fn listen(requests: flume::Sender<Envelope>, received: flume::Receiver<FromDaemon>, cx: &mut App) {
        let hub = cx.new(|cx| {
            let mut hub = Self::new(requests, received, cx);
            hub.lose(cx);
            hub
        });
        cx.set_global(TheHub(hub));
    }

    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheHub>().0.clone()
    }

    fn new(requests: flume::Sender<Envelope>, received: flume::Receiver<FromDaemon>, cx: &mut Context<Self>) -> Self {
        let receiving = cx.spawn(async move |hub, cx| {
            while let Ok(message) = received.recv_async().await {
                if hub.update(cx, |hub, cx| hub.receive(message, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            state: Rc::default(),
            knows_state: false,
            debugger: Rc::default(),
            queries: Rc::default(),
            tests: HashMap::new(),
            tests_asked: HashSet::new(),
            exchanges: HashMap::new(),
            exchanges_asked: HashSet::new(),
            told_of: HashMap::new(),
            servers: BTreeMap::new(),
            reveal: None,
            lost_since: None,
            going: None,
            requests,
            asked: HashMap::new(),
            last_id: 0,
            receiving,
        }
    }

    fn lose(&mut self, cx: &mut Context<Self>) {
        self.lost_since = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LOST_AFTER).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    /// Whether the daemon is away for longer than it takes to replace itself.
    pub fn is_lost(&self) -> bool {
        self.lost_since.is_some_and(|since| since.elapsed() >= LOST_AFTER)
    }

    /// Leaves the daemon alone from now on, whether it runs or not.
    pub fn disconnect(&mut self) {
        self.receiving = Task::ready(());
    }

    fn receive(&mut self, message: FromDaemon, cx: &mut Context<Self>) {
        match message {
            FromDaemon::Connected => {
                self.lost_since = None;
                self.tests_asked.clear();
                self.exchanges_asked.clear();
                cx.emit(HubEvent::Connected);
            }
            FromDaemon::Newer => cx.emit(HubEvent::Outdated),
            FromDaemon::Lost => {
                self.lose(cx);
                self.going = None;
                // Whoever waits for an answer from a daemon that is gone should not wait for ever.
                self.asked.clear();
            }
            FromDaemon::Reply(Reply::Event { event }) => self.told(*event, cx),
            // An answer changes nothing here, so nothing is drawn for it.
            FromDaemon::Reply(Reply::Result { id, result }) => {
                self.going.take_if(|(going, _)| *going == id);
                if let Some(asked) = self.asked.remove(&id) {
                    let _ = asked.send(Ok(result));
                }
                return;
            }
            FromDaemon::Reply(Reply::Error { id, error }) => {
                self.going.take_if(|(going, _)| *going == id);
                match self.asked.remove(&id) {
                    Some(asked) => drop(asked.send(Err(error))),
                    None => cx.emit(HubEvent::Failed(error)),
                }
                return;
            }
        }
        cx.notify();
    }

    fn told(&mut self, event: Event, cx: &mut Context<Self>) {
        match &event {
            Event::Debugger(state) => {
                let before = std::mem::replace(&mut self.debugger, Rc::new(state.clone()));
                for program in &state.programs {
                    let known = before.programs.iter().find(|known| known.root == program.root && known.runs);
                    let starts = program.runs && known.is_none();
                    let stops = program.place().is_some() && known.and_then(Program::place) != program.place();
                    if starts || stops {
                        cx.emit(HubEvent::Debugging { program: program.clone(), starts });
                    }
                }
            }
            Event::Asked(asked) => self.queries = Rc::new(asked.clone()),
            Event::Tests(tests) => {
                let tests = Rc::new(tests.clone());
                let before = self.tests.insert(tests.root.clone(), tests.clone());
                if before.is_some_and(|before| !before.running.is_empty()) && tests.running.is_empty() {
                    cx.emit(HubEvent::Tested(tests));
                }
            }
            Event::Exchanges(exchanges) => {
                let before = self.exchanges.insert(exchanges.root.clone(), Rc::new(exchanges.clone()));
                let went = before.iter().flat_map(|before| &before.sent).filter(|it| !it.outcome.is_over());
                for exchange in went.filter_map(|it| exchanges.sent.iter().find(|now| now.id == it.id)) {
                    if exchange.outcome.is_over() && !exchange.by_agent {
                        cx.emit(HubEvent::Exchanged(exchanges.root.clone(), exchange.clone()));
                    }
                }
            }
            Event::Reveal { path, line } => self.reveal = Some((path.clone(), *line)),
            Event::LanguageServer { name, languages, status: Some(status), install } => {
                let state =
                    ServerState { languages: languages.clone(), status: status.clone(), install: install.clone() };
                self.servers.insert(name.clone(), state);
            }
            Event::LanguageServer { name, status: None, .. } => drop(self.servers.remove(name)),
            _ => {}
        }
        cx.emit(match event {
            Event::State(state) => {
                (self.state, self.knows_state) = (Rc::new(state), true);
                self.go();
                HubEvent::State
            }
            event => HubEvent::Daemon(event),
        });
    }

    /// Puts the user where they went in a state that may be from before that, unless it does not know the pane yet.
    fn go(&mut self) -> bool {
        self.going.is_some_and(|(_, pane)| Rc::make_mut(&mut self.state).focus(pane).is_ok())
    }

    fn send(&mut self, request: Request) -> u64 {
        self.last_id += 1;
        let _ = self.requests.send(Envelope { id: self.last_id, request });
        self.last_id
    }
}

/// When the program at the app's place was written, which tells another version there from the one that runs.
fn program_written() -> Option<SystemTime> {
    std::env::current_exe().ok()?.metadata().ok()?.modified().ok()
}

/// Keeps a connection to the daemon, starting it when none runs and connecting again when it restarts.
fn connect(to_send: &flume::Receiver<Envelope>, replies: &flume::Sender<FromDaemon>) {
    let (mut first, started_from) = (true, program_written());
    while !replies.is_disconnected() {
        let connection = Connection::open_or_start(&paths::socket()).and_then(|mut connection| {
            let first = std::mem::replace(&mut first, false);
            let same_protocol = connection.ask(Request::Protocol).ok() == Some(protocol().into());
            // Of a window that has just opened and a daemon that runs already, the daemon is the older one.
            if first && !same_protocol {
                connection.ask(Request::Upgrade { program: std::env::current_exe().ok() })?;
                bail!("the daemon becomes this version");
            }
            // What is new may be the window's alone, and leave the protocol as it was.
            if !same_protocol || program_written() != started_from {
                let _ = replies.send(FromDaemon::Newer);
            }
            connection.send(Request::Subscribe { window: true, pane: None, protocol: Some(protocol()) })?;
            Ok(connection)
        });
        if let Ok(connection) = connection {
            let _ = replies.send(FromDaemon::Connected);
            let (read, write) = connection.split();
            exchange(
                write,
                to_send,
                |write, envelope| write_line(write, &envelope).is_ok(),
                || {
                    for line in read.lines().map_while(Result::ok) {
                        match serde_json::from_str(&line) {
                            Ok(reply) => drop(replies.send(FromDaemon::Reply(reply))),
                            Err(error) => eprintln!("the daemon said something else: {error}: {line}"),
                        }
                    }
                },
            );
            let _ = replies.send(FromDaemon::Lost);
        }
        std::thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests {
    use super::last_of;

    #[test]
    fn an_agent_is_told_the_end_of_what_was_written_and_no_more_than_it_needs() {
        let lines: Vec<String> = (0..100).map(|at| format!("line {at}")).collect();
        let told = last_of(lines.iter().map(String::as_str));
        assert!(told.starts_with("line 40\n") && told.ends_with("\nline 99"), "{told}");
        assert_eq!(last_of([&*"x".repeat(5000), &*"y".repeat(5000)].into_iter()), "y".repeat(5000));
    }
}
