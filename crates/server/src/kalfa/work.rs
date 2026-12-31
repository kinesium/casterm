//! The notes and tasks of a project, for its board. kalfa is asked for them and told what the user changes, as its
//! contract says; its files are never read here, since their form is its own.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::str::FromStr;

use anyhow::{Context, Result, anyhow, bail};
use casterm_proto::environment::program;
use casterm_proto::{AgentState, Pane, PaneId, State, paths};
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{HOST, cards};

/// How many of those that are done are worth a look.
const LAST_DONE: usize = 12;
/// The number of the form in which kalfa takes changes.
const SCHEMA: u32 = 2;

/// Work that has not begun.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Note {
    pub id: String,
    version: String,
    layer: String,
    key: Option<String>,
    state: NoteState,
    title: Option<String>,
    /// The newest first.
    #[serde(default)]
    words: Vec<Words>,
    body: Option<String>,
    /// What brings it back, for one that was put off.
    pub condition: Option<String>,
    task: Option<Tied>,
    made: Time,
    closed: Option<Time>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum NoteState {
    Inbox,
    Deferred,
    Ready,
    Done,
    Dropped,
    /// One that a newer kalfa has.
    #[serde(other)]
    Other,
}

/// What the user wrote themselves.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Words {
    text: String,
    /// When, which kalfa sets for new ones.
    #[serde(skip_serializing_if = "Option::is_none")]
    written: Option<String>,
}

/// The task that a note became.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Tied {
    id: String,
    key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Time {
    at: String,
}

/// Work that began, and how far it is.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub goal: String,
    status: TaskStatus,
    pub branch: Option<String>,
    updated: String,
    closed_at: Option<String>,
    /// How an autonomous one ended that is not done.
    pub end: Option<End>,
    #[serde(default)]
    live: Live,
    /// Which sessions wrote to it last.
    #[serde(default)]
    sessions: Vec<Session>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum TaskStatus {
    Open,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum End {
    Design,
    Stopped {
        #[serde(rename = "for")]
        reason: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Live {
    #[serde(default)]
    steps: Vec<Step>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Step {
    text: String,
    done: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Session {
    host: String,
    id: String,
}

/// What there is to do in a project, as its board has it. A note and the task that it became are one piece of work, and
/// here once.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Work {
    pub notes: Vec<Note>,
    /// Whether one of them is in progress or waits for the user, its agent says.
    pub open: Vec<Task>,
    /// What ended and waits for the user's yes to it.
    pub results: Vec<Outcome>,
    pub done: Vec<Ended>,
    pub later: Vec<Note>,
    /// Why cards that the board had in a file are not here.
    pub trouble: Option<String>,
}

/// A task that has ended, of a note that has not: its result waits for the user, or it did not reach its end.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub note: Note,
    pub task: Task,
}

/// Where a piece of work stands on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    ToDo,
    InProgress,
    ForYou,
    Done,
    Later,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    Task(Task),
    /// One that needed no task.
    Note(Note),
}

/// What a note becomes on the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Becomes {
    ToDo,
    Later,
    Done,
    Dropped,
}

#[derive(Deserialize)]
struct Notes {
    notes: Vec<Note>,
    places: Vec<Place>,
}

/// Where notes are of one kind, with the folders that were asked for whose notes these are.
#[derive(Deserialize)]
struct Place {
    layer: String,
    key: Option<String>,
    #[serde(default)]
    folders: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct Tasks {
    tasks: Vec<Task>,
}

impl Note {
    /// Its first line.
    pub fn title(&self) -> &str {
        let first = self.own_words().and_then(|own| own.lines().next());
        self.own_title().or(first).unwrap_or(&self.id)
    }

    /// What else it says.
    pub fn details(&self) -> String {
        let own = self.own_words().unwrap_or_default();
        let own = if self.own_title().is_some() { own } else { own.split_once('\n').map_or("", |(_, rest)| rest) };
        let parts = [own, self.body.as_deref().unwrap_or_default()];
        parts.map(str::trim).into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// What the user edits of it: their own words where there are any, or else the text that an agent gave it, under the
    /// title.
    pub fn text(&self) -> String {
        let text = self.own_words().or(self.body.as_deref()).unwrap_or_default();
        self.own_title().map_or(text.to_owned(), |title| format!("{title}\n{text}").trim_end().to_owned())
    }

    /// What kalfa has to set for a note to say what the user made of its text.
    fn rewritten(&self, text: &str) -> Value {
        let words = |text: &str| {
            let new = Some(Words { text: text.trim().to_owned(), written: None }).filter(|new| !new.text.is_empty());
            let all: Vec<Words> = new.into_iter().chain(self.words.iter().skip(1).cloned()).collect();
            Some(all).filter(|all| !all.is_empty())
        };
        if self.own_title().is_none() {
            return json!({ "title": null, "words": words(text) });
        }
        let (title, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
        if self.words.is_empty() {
            return json!({ "title": title.trim(), "body": Some(rest.trim()).filter(|body| !body.is_empty()) });
        }
        json!({ "title": title.trim(), "words": words(rest) })
    }

    /// Its title, unless that only repeats how the user's words begin, as the one that Castro gives a note does.
    fn own_title(&self) -> Option<&str> {
        let first = self.own_words().and_then(|own| own.lines().next()).map(str::trim);
        let repeats = |title: &str| {
            first.is_some_and(|first| {
                first == title || title.strip_suffix('…').is_some_and(|cut| first.starts_with(cut))
            })
        };
        self.title.as_deref().filter(|title| !repeats(title))
    }

    fn own_words(&self) -> Option<&str> {
        self.words.first().map(|words| words.text.as_str())
    }

    fn is_closed(&self) -> bool {
        matches!(self.state, NoteState::Done | NoteState::Dropped)
    }

    /// Whether it is for later.
    pub fn is_put_off(&self) -> bool {
        self.state == NoteState::Deferred
    }
}

impl Task {
    /// How many of its steps are done, and how many there are.
    pub fn steps(&self) -> Option<(usize, usize)> {
        let steps = &self.live.steps;
        (!steps.is_empty()).then(|| (steps.iter().filter(|step| step.done).count(), steps.len()))
    }

    pub fn next_step(&self) -> Option<&str> {
        self.live.steps.iter().find(|step| !step.done).map(|step| step.text.as_str())
    }

    /// An open one waits for the user while its agent asks them something or has ended its turn. One that no agent has
    /// is in progress still, and only rests.
    pub fn column(&self, state: &State) -> Column {
        let agent = self.pane(state).and_then(|pane| pane.agent.as_ref());
        match agent {
            Some(agent) if agent.state != AgentState::Working => Column::ForYou,
            _ => Column::InProgress,
        }
    }

    /// The pane of the agent that works on it, where one is open.
    pub fn pane<'a>(&self, state: &'a State) -> Option<&'a Pane> {
        let ours = self.sessions.iter().filter(|session| session.host == HOST);
        let panes = ours.filter_map(|session| state.panes.get(&session.id.parse::<PaneId>().ok()?));
        panes.into_iter().find(|pane| pane.agent.is_some())
    }
}

impl Ended {
    pub fn title(&self) -> &str {
        match self {
            Self::Task(task) => &task.goal,
            Self::Note(note) => note.title(),
        }
    }

    /// When it ended, in seconds.
    pub fn at(&self) -> Option<u64> {
        seconds(match self {
            Self::Task(task) => task.closed_at.as_ref().unwrap_or(&task.updated),
            Self::Note(note) => &note.closed.as_ref()?.at,
        })
    }
}

/// A time of kalfa's, which for something old is only its day.
fn seconds(time: &str) -> Option<u64> {
    let day = || TimeZone::system().to_timestamp(Date::from_str(time).ok()?.at(0, 0, 0, 0)).ok();
    let time = time.parse::<Timestamp>().ok().or_else(day)?;
    u64::try_from(time.as_second()).ok()
}

/// The work in the project at a root. None where the user has no kalfa, or has it keep no tasks. Cards that its board had
/// in a file go into it first.
pub fn of(root: &Path) -> Result<Option<Work>> {
    let Some(work) = asked(root)? else { return Ok(None) };
    match cards::take_in(root) {
        Ok(true) => asked(root),
        Ok(false) => Ok(Some(work)),
        Err(error) => Ok(Some(Work { trouble: Some(format!("{error:#}")), ..work })),
    }
}

fn asked(root: &Path) -> Result<Option<Work>> {
    let folder = root.to_string_lossy();
    let (notes, tasks) = std::thread::scope(|scope| {
        let tasks = scope.spawn(|| ask::<Tasks>(root, &["planner", "task", "list"], None));
        let notes = ask::<Notes>(root, &["planner", "note", "list", "--all", "--folder", &folder], None);
        (notes, tasks.join())
    });
    let Some(notes) = notes? else { return Ok(None) };
    // A folder outside git has no tasks before its first one, and kalfa refuses the question.
    let tasks = tasks.ok().and_then(Result::ok).flatten().map(|answer| answer.tasks).unwrap_or_default();
    Ok(Some(lay_out(notes, tasks)))
}

/// The files and folders that change with the work of any project.
pub fn watched() -> Vec<PathBuf> {
    #[derive(Deserialize)]
    struct Doctor {
        #[serde(default)]
        watch: Vec<PathBuf>,
    }
    let doctor = ask::<Doctor>(Path::new("/"), &["setup", "doctor"], None).ok().flatten();
    doctor.map(|doctor| doctor.watch).unwrap_or_default()
}

fn lay_out(Notes { notes, places }: Notes, tasks: Vec<Task>) -> Work {
    let (mut open, mut closed): (Vec<_>, Vec<_>) = tasks.into_iter().partition(|task| task.status == TaskStatus::Open);
    open.sort_by(|one, other| other.updated.cmp(&one.updated));

    let here = places.into_iter().find(|place| !place.folders.is_empty());
    let is_here = |note: &Note| here.as_ref().is_some_and(|here| here.layer == note.layer && here.key == note.key);
    let is_known = |note: &Note| note.state != NoteState::Other;
    let names = |note: &Note, id: &str| note.task.as_ref().is_some_and(|task| task.key.is_none() && task.id == id);
    let mut notes: Vec<Note> = notes.into_iter().filter(|note| is_here(note) && is_known(note)).collect();
    notes.sort_by(|one, other| other.made.at.cmp(&one.made.at));

    // One that became a task is on the board as that, and waits for the user where only the task has ended.
    notes.retain(|note| !open.iter().any(|task| names(note, &task.id)));
    let (began, notes): (Vec<_>, Vec<_>) =
        notes.into_iter().partition(|note| closed.iter().any(|task| names(note, &task.id)));
    let mut results = Vec::new();
    for note in began.into_iter().filter(|note| !note.is_closed()) {
        if let Some(at) = closed.iter().position(|task| names(&note, &task.id)) {
            results.push(Outcome { note, task: closed.remove(at) });
        }
    }

    let (ended, waiting): (Vec<_>, Vec<_>) = notes.into_iter().partition(Note::is_closed);
    let (later, notes) = waiting.into_iter().partition(|note| note.state == NoteState::Deferred);
    let ended = ended.into_iter().filter(|note| note.state == NoteState::Done).map(Ended::Note);
    let mut done: Vec<Ended> = closed.into_iter().map(Ended::Task).chain(ended).collect();
    done.sort_by_key(|ended| std::cmp::Reverse(ended.at()));
    done.truncate(LAST_DONE);
    Work { notes, open, results, done, later, trouble: None }
}

/// Writes down what the user wants done.
pub fn add(root: &Path, words: &str, is_later: bool) -> Result<()> {
    let state = if is_later { "deferred" } else { "inbox" };
    // As one argument, or words that begin with a dash would count as another option.
    let words = format!("--words={words}");
    tell(root, &["planner", "note", "add", "--operator", "--state", state, &words], None)
}

/// Writes down what an agent found, which it can do without the user's rights.
pub fn add_by_agent(root: &Path, text: &str, is_later: bool) -> Result<()> {
    let state = if is_later { "deferred" } else { "inbox" };
    let (title, body) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
    tell(root, &["planner", "note", "add", "--state", state, &format!("--title={}", title.trim())], Some(body))
}

/// Puts a note elsewhere for an agent. kalfa refuses what is only the user's to do.
pub fn put_by_agent(root: &Path, note: &Note, becomes: Becomes) -> Result<()> {
    let (state, result) = match becomes {
        Becomes::ToDo => ("inbox", None),
        Becomes::Later => ("deferred", None),
        Becomes::Done => ("done", Some("--result=Marked done on the board")),
        Becomes::Dropped => ("dropped", Some("--result=Dropped on the board")),
    };
    let change = ["planner", "note", "change", &note.id, "--state", state];
    tell(root, &change.into_iter().chain(result).collect::<Vec<_>>(), None)
}

/// Makes the task of a note, on a branch of its own or on none, and answers with its name. The two are one piece of work
/// from then on.
pub fn start(root: &Path, note: &Note, branch: Option<&str>) -> Result<String> {
    #[derive(Deserialize)]
    struct Started {
        task: Named,
    }
    #[derive(Deserialize)]
    struct Named {
        id: String,
    }
    let branch = branch.map_or_else(|| "--no-branch".to_owned(), |branch| format!("--branch={branch}"));
    let started = ask::<Started>(root, &["planner", "task", "start", "--note", &note.id, &branch], None);
    let started = started.map_err(|error| {
        let is_old = error.to_string().contains("--note");
        if is_old { anyhow!("this needs a newer kalfa, which `castro update` brings") } else { error }
    })?;
    Ok(started.ok_or_else(gone)?.task.id)
}

/// Ends a task on the user's word.
pub fn finish(root: &Path, task: &str) -> Result<()> {
    let close = "**Done:** The user marked it done on the board.\n\n**Done when:** holds - the user says so.\n";
    run(root, &["planner", "task", "close", "--task", task], Some(close))?.map(drop).ok_or_else(gone)
}

/// Opens a task again that has ended.
pub fn reopen(root: &Path, task: &str) -> Result<()> {
    run(root, &["planner", "task", "reopen", "--task", task], None)?.map(drop).ok_or_else(gone)
}

/// Has a note begin anew, without the task that ended.
pub fn begin_anew(root: &Path, note: &Note) -> Result<()> {
    change(root, note, json!({ "state": "inbox", "task": null }))
}

/// Keeps what the user made of a note's text.
pub fn write(root: &Path, note: &Note, text: &str) -> Result<()> {
    change(root, note, note.rewritten(text))
}

pub fn put(root: &Path, note: &Note, becomes: Becomes) -> Result<()> {
    let set = match becomes {
        Becomes::ToDo => json!({ "state": "inbox" }),
        Becomes::Later => json!({ "state": "deferred" }),
        Becomes::Done => json!({ "state": "done", "result": "Marked done on the board" }),
        Becomes::Dropped => json!({ "state": "dropped", "result": "Dropped on the board" }),
    };
    change(root, note, set)
}

/// Changes a note as the user saw it: what somebody changed meanwhile is not written over.
fn change(root: &Path, note: &Note, set: Value) -> Result<()> {
    let change = json!({ "change": note.id, "base": note.version, "set": set });
    let document = json!({ "schema": SCHEMA, "changes": [change] }).to_string();
    tell(root, &["planner", "note", "apply", "--operator"], Some(&document))
}

fn tell(root: &Path, arguments: &[&str], document: Option<&str>) -> Result<()> {
    ask::<Value>(root, arguments, document)?.map(drop).ok_or_else(gone)
}

fn gone() -> anyhow::Error {
    anyhow!("kalfa keeps no work here any more")
}

/// What kalfa answers with. None where there is no kalfa, or not the Module that is asked.
pub(super) fn ask<T: DeserializeOwned>(root: &Path, arguments: &[&str], document: Option<&str>) -> Result<Option<T>> {
    let answer = run(root, &[arguments, &["--json"]].concat(), document)?;
    answer.map(|answer| serde_json::from_slice(&answer).context("what kalfa answered")).transpose()
}

/// What kalfa prints.
fn run(root: &Path, arguments: &[&str], document: Option<&str>) -> Result<Option<Vec<u8>>> {
    let start = |name: &str| {
        let mut kalfa = program(name);
        kalfa.args(arguments).current_dir(root).stdout(Stdio::piped()).stderr(Stdio::piped());
        kalfa.stdin(if document.is_some() { Stdio::piped() } else { Stdio::null() }).spawn()
    };
    // Its installer puts it in a folder that not every shell looks in.
    let installed = paths::user_home().join(".local/bin/kalfa");
    let started = match start("kalfa") {
        Err(error) if error.kind() == ErrorKind::NotFound => start(&installed.to_string_lossy()),
        started => started,
    };
    let mut kalfa = match started {
        Ok(kalfa) => kalfa,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("kalfa does not start"),
    };
    if let (Some(document), Some(mut input)) = (document, kalfa.stdin.take()) {
        input.write_all(document.as_bytes())?;
    }
    let answer = kalfa.wait_with_output()?;
    if answer.status.success() {
        return Ok(Some(answer.stdout));
    }
    let said = String::from_utf8_lossy(&answer.stderr);
    if said.contains("is off here") {
        return Ok(None);
    }
    if String::from_utf8_lossy(&answer.stdout).contains("\"conflicts\"") {
        bail!("it changed meanwhile, so nothing was written over");
    }
    let line = said.lines().next().unwrap_or("kalfa failed and did not say why");
    bail!("{}", line.split_once(": ").filter(|(command, _)| command.starts_with("kalfa")).map_or(line, |(_, why)| why))
}

#[cfg(test)]
mod tests {
    use casterm_proto::{Agent, AgentState, PaneContent};

    use super::*;

    fn documents() -> (Notes, Vec<Task>) {
        let note = |id: &str, state: &str, more: Value| {
            let mut note = json!({ "id": id, "version": "v", "layer": "project", "key": "github.com/ana/shop", "shared": false,
                "state": state, "words": [], "yours": [], "made": { "at": format!("2026-12-0{}T09:00:00.000Z", &id[1..]) } });
            note.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            note
        };
        let notes = json!({ "schema": 2, "machine": "laptop", "topics": [], "problems": [],
            "notes": [
                note("n1", "inbox", json!({ "title": "The tax", "body": "From January." })),
                note("n2", "inbox", json!({ "words": [{ "text": "The menu jumps\nOn a phone", "written": "2026-12-02" }] })),
                note("n3", "deferred", json!({ "title": "Dark mode", "condition": "the redesign is done" })),
                note("n4", "done", json!({ "title": "The hours", "closed": { "at": "2026-12-05", "result": "So" } })),
                note("n5", "dropped", json!({ "title": "Not this", "closed": { "at": "2026-12-05" } })),
                note("n6", "inbox", json!({ "title": "It began", "task": { "id": "tide" } })),
                note("n7", "inbox", json!({ "title": "It began elsewhere", "task": { "id": "tide", "key": "github.com/ana/other" } })),
                note("n8", "inbox", json!({ "title": "For every project", "layer": "personal", "key": null })),
                note("n9", "of a newer kalfa", json!({ "title": "Not known" })),
                note("n0", "inbox", json!({ "title": "The keys", "task": { "id": "keys" } })),
                note("n1a", "done", json!({ "title": "The page", "task": { "id": "page" }, "closed": { "at": "2026-12-07" } })),
            ],
            "places": [
                { "layer": "personal", "shared": false, "dir": "/m/personal/notes", "form": 2 },
                { "layer": "project", "key": "github.com/ana/shop", "shared": false, "dir": "/m/notes", "form": 2, "folders": ["/shop"] },
            ] });
        let task = |id: &str, status: &str, updated: &str, more: Value| {
            let mut task = json!({ "id": id, "goal": format!("The goal of {id}"), "status": status, "branches": [],
                "updated": updated, "record": "/m/x.md", "sectionTitles": [], "sectionTimes": [] });
            task.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            task
        };
        let tasks = json!([
            task("photos", "open", "2026-12-03T09:00:00.000Z", json!({})),
            task(
                "tide",
                "open",
                "2026-12-06T09:00:00.000Z",
                json!({
                    "live": { "steps": [{ "text": "Read it", "done": true }, { "text": "Draw it", "done": false }] },
                    "sessions": [{ "host": "booster", "id": "7", "at": "x" }, { "host": "casterm", "id": "8", "at": "x" }, { "host": "casterm", "id": "7", "at": "x" }],
                })
            ),
            task(
                "keys",
                "closed",
                "2026-12-09T09:00:00.000Z",
                json!({ "closedAt": "2026-12-04T09:00:00.000Z", "end": { "is": "stopped", "for": "unclear-goal" } })
            ),
            task(
                "page",
                "closed",
                "2026-12-07T09:00:00.000Z",
                json!({ "closedAt": "2026-12-07T09:00:00.000Z", "end": { "is": "design", "page": "docs/x.md" } })
            ),
        ]);
        (serde_json::from_value(notes).unwrap(), serde_json::from_value(tasks).unwrap())
    }

    #[test]
    fn the_work_of_a_project_lies_in_its_columns_the_latest_first() {
        let (notes, tasks) = documents();
        let Work { notes, open, results, done, later, .. } = lay_out(notes, tasks);
        let titles = |notes: &[Note]| notes.iter().map(|note| note.title().to_owned()).collect::<Vec<_>>();
        assert_eq!(titles(&notes), ["It began elsewhere", "The menu jumps", "The tax"]);
        assert_eq!(titles(&later), ["Dark mode"]);
        assert_eq!(open.iter().map(|task| &*task.id).collect::<Vec<_>>(), ["tide", "photos"]);
        assert_eq!(open[0].steps(), Some((1, 2)));
        assert_eq!((open[0].next_step(), open[1].next_step()), (Some("Draw it"), None));
        // Its task has ended and it has not, so the user has not said yes to it.
        let waiting: Vec<_> = results.iter().map(|ended| (ended.note.title(), &*ended.task.id)).collect();
        assert_eq!(waiting, [("The keys", "keys")]);
        let stopped = End::Stopped { reason: "unclear-goal".into() };
        assert_eq!(results[0].task.end, Some(stopped));
        let ended: Vec<&str> = done.iter().map(Ended::title).collect();
        assert_eq!(ended, ["The goal of page", "The hours"]);
    }

    #[test]
    fn a_note_is_the_users_words_or_what_an_agent_made_of_them() {
        let (Notes { notes, .. }, _) = documents();
        let [tax, menu, ..] = &notes[..] else { panic!("no notes") };
        assert_eq!(
            (tax.title(), &*tax.details(), &*tax.text()),
            ("The tax", "From January.", "The tax\nFrom January.")
        );
        assert_eq!(
            (menu.title(), &*menu.details(), &*menu.text()),
            ("The menu jumps", "On a phone", "The menu jumps\nOn a phone")
        );
    }

    #[test]
    fn a_title_that_only_repeats_the_users_words_is_not_said_twice() {
        let note = |title: &str, words: Value| -> Note {
            let note = json!({ "id": "n1", "version": "v", "layer": "project", "state": "inbox", "title": title,
                "words": words, "body": "By an agent", "made": { "at": "2026-12-02" } });
            serde_json::from_value(note).unwrap()
        };
        let older = json!({ "text": "Before", "written": "2026-12-01" });
        let repeated = note("The menu jumps", json!([{ "text": "The menu jumps\nOn a phone" }, older.clone()]));
        assert_eq!(
            (repeated.title(), &*repeated.details(), &*repeated.text()),
            ("The menu jumps", "On a phone\n\nBy an agent", "The menu jumps\nOn a phone")
        );
        assert_eq!(repeated.rewritten("It jumps"), json!({ "title": null, "words": [{ "text": "It jumps" }, older] }));

        let cut = note("The menu ju…", json!([{ "text": "The menu jumps" }]));
        assert_eq!((cut.title(), &*cut.text()), ("The menu jumps", "The menu jumps"));

        let own = note("Menu", json!([{ "text": "It jumps\nOn a phone" }]));
        assert_eq!((own.title(), &*own.text()), ("Menu", "Menu\nIt jumps\nOn a phone"));
        assert_eq!(own.rewritten("Menus\nThey jump"), json!({ "title": "Menus", "words": [{ "text": "They jump" }] }));
        assert_eq!(own.rewritten("Menus"), json!({ "title": "Menus", "words": null }));
    }

    #[test]
    fn a_task_is_in_the_pane_where_an_agent_has_it() {
        let (_, tasks) = documents();
        let agent = |state| Agent {
            name: "castro".into(),
            state,
            message: None,
            ask: None,
            progress: None,
            since: 0,
            resume: None,
            limit: None,
        };
        let pane = |id, agent| Pane {
            id,
            content: PaneContent::Debug,
            title: String::new(),
            cwd: "/shop".into(),
            agent,
            exited: None,
        };
        // The agent of the one that wrote last has ended.
        let panes = [pane(8, None), pane(7, Some(agent(AgentState::Idle)))];
        let state = State { panes: panes.into_iter().map(|pane| (pane.id, pane)).collect(), ..State::default() };
        assert_eq!(tasks[1].pane(&state).map(|pane| pane.id), Some(7));
        assert_eq!(tasks[0].pane(&state), None);

        // Its turn has ended, so it is the user's.
        assert_eq!(tasks[1].column(&state), Column::ForYou);
        assert_eq!(tasks[0].column(&state), Column::InProgress);
        let mut state = state;
        state.panes.get_mut(&7).unwrap().agent = Some(agent(AgentState::Working));
        assert_eq!(tasks[1].column(&state), Column::InProgress);
    }
}
