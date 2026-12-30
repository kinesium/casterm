//! Requests about a board. A project's is what kalfa has of its work, where the user has that, and otherwise a file.
//!
//! Whoever asks here may be an agent, so nothing is changed with the user's rights: kalfa refuses what is only theirs.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use casterm_paper::board::Board;
use casterm_proto::State;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;

use crate::kalfa::work::{self, Becomes, Column, Ended, Note, Work};

/// Which board a request is about.
pub(crate) struct Meant {
    /// The project it is of; none for one in a file of its own.
    pub root: Option<PathBuf>,
    pub file: PathBuf,
    /// Whose agents say which work waits for the user.
    pub state: State,
}

impl Meant {
    /// Asks something of it beside the core, since kalfa takes its time.
    pub async fn ask(self, about: impl FnOnce(&Self) -> Result<Value> + Send + 'static) -> Result<Value> {
        spawn_blocking(move || about(&self)).await?
    }

    /// The project's folder and its work, where kalfa has that.
    fn work(&self) -> Result<Option<(&PathBuf, Work)>> {
        let Some(root) = &self.root else { return Ok(None) };
        Ok(work::of(root)?.map(|work| (root, work)))
    }

    fn change(&self, change: impl FnOnce(&mut Board) -> Result<()>) -> Result<Value> {
        let mut board = Board::load(&self.file)?;
        change(&mut board)?;
        board.save(&self.file)?;
        Ok(json!({ "path": self.file }))
    }
}

const TO_DO: &str = "To do";
const IN_PROGRESS: &str = "In progress";
const FOR_YOU: &str = "For you";
const DONE: &str = "Done";
const LATER: &str = "Later";

pub(crate) fn show(board: &Meant) -> Result<Value> {
    if let Some((_, work)) = board.work()? {
        let columns = columns(&work, &board.state);
        let trouble = work.trouble.map(|why| format!("\n\n{why}")).unwrap_or_default();
        let text = format!(
            "{}\n\nIt is what kalfa has: `kalfa planner note` and `kalfa planner task` change it.{trouble}",
            outline(&columns)
        );
        let columns = columns.map(|(name, cards)| {
            let cards = cards.into_iter().map(|(id, title)| json!({ "id": id, "text": title }));
            json!({ "name": name, "cards": cards.collect::<Vec<_>>() })
        });
        return Ok(json!({ "text": text, "columns": columns }));
    }
    let kept = Board::load(&board.file)?;
    let text = format!("{}\n\nIts file is {}", kept.outline(), board.file.display());
    Ok(json!({ "text": text, "path": board.file, "columns": kept.columns }))
}

type Cards = Vec<(String, String)>;

/// The names of the columns with the name and the title of each card.
fn columns(work: &Work, state: &State) -> [(&'static str, Cards); 5] {
    let notes = |notes: &[Note]| notes.iter().map(|note| (note.id.clone(), note.title().to_owned())).collect::<Cards>();
    let tasks = |column: Column| {
        let tasks = work.open.iter().filter(move |task| task.column(state) == column);
        tasks.map(|task| (task.id.clone(), task.goal.clone()))
    };
    let results = work.results.iter().map(|ended| (ended.task.id.clone(), ended.note.title().to_owned()));
    let done = work.done.iter().map(|ended| match ended {
        Ended::Task(task) => (task.id.clone(), task.goal.clone()),
        Ended::Note(note) => (note.id.clone(), note.title().to_owned()),
    });
    [
        (TO_DO, notes(&work.notes)),
        (IN_PROGRESS, tasks(Column::InProgress).collect()),
        (FOR_YOU, results.chain(tasks(Column::ForYou)).collect()),
        (DONE, done.collect()),
        (LATER, notes(&work.later)),
    ]
}

fn outline(columns: &[(&str, Cards)]) -> String {
    let columns = columns.iter().map(|(name, cards)| {
        let cards = cards.iter().map(|(id, title)| format!("\n- {title} ({id})"));
        format!("{name}:{}", cards.collect::<String>())
    });
    columns.collect::<Vec<_>>().join("\n")
}

pub(crate) fn add(board: &Meant, text: &str, column: Option<&str>) -> Result<Value> {
    let Some((root, _)) = board.work()? else { return board.change(|kept| kept.add(text, column)) };
    let is_later = match column.map(named).transpose()? {
        None | Some(Column::ToDo) => false,
        Some(Column::Later) => true,
        Some(_) => bail!(
            "what is written down goes to {TO_DO} or {LATER}; work that begins is a task: \
             `kalfa planner task start \"<goal>\" --done-when \"<what is true when it is done>\"`"
        ),
    };
    work::add_by_agent(root, text, is_later)?;
    Ok(Value::Null)
}

pub(crate) fn move_card(board: &Meant, card: &str, column: &str) -> Result<Value> {
    let Some((root, work)) = board.work()? else { return board.change(|kept| kept.move_named(card, column)) };
    let to = named(column)?;
    let wanted = card.trim().to_lowercase();
    let is_meant = |id: &str, title: &str| id == card.trim() || title.to_lowercase().starts_with(&wanted);
    if let Some(task) = work.open.iter().find(|task| is_meant(&task.id, &task.goal)) {
        bail!(
            "{} is a task that has begun, and moves as its work goes on; what ends it is `kalfa planner task close --task {}`",
            task.id,
            task.id
        );
    }
    let mut found = work.notes.iter().chain(&work.later).filter(|note| is_meant(&note.id, note.title()));
    let note = found.next().with_context(|| format!("nothing that waits starts with \"{card}\""))?;
    if found.next().is_some() {
        bail!("several start with \"{card}\"; name one by what stands in brackets behind it");
    }
    let becomes = match to {
        Column::ToDo => Becomes::ToDo,
        Column::Later => Becomes::Later,
        Column::Done => Becomes::Done,
        Column::InProgress | Column::ForYou => bail!(
            "it is in progress once it has a task: `kalfa planner task start --note {} --done-when \"<what is true when \
             it is done>\"`",
            note.id
        ),
    };
    work::put_by_agent(root, note, becomes)?;
    Ok(Value::Null)
}

/// The column with a name, also with one that boards in files have.
fn named(name: &str) -> Result<Column> {
    Ok(match name.trim().to_lowercase().as_str() {
        "to do" | "todo" | "notes" => Column::ToDo,
        "in progress" | "doing" | "in work" => Column::InProgress,
        "for you" | "review" => Column::ForYou,
        "done" => Column::Done,
        "later" => Column::Later,
        _ => bail!("no column \"{name}\"; there are {TO_DO}, {IN_PROGRESS}, {FOR_YOU}, {DONE}, {LATER}"),
    })
}
