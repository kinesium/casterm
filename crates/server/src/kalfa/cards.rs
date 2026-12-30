//! The cards that a project's board had in a file before its user got kalfa. They go into kalfa's list as the board is
//! first asked for, so that there is one list.
//!
//! The user's own file is set aside then, and never deleted. One in the project's own `.casterm` is the repository's and
//! stays where it is: its cards are known again by their text, and come once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use casterm_paper::Folder;
use casterm_paper::board::{Board, Card};
use casterm_proto::paths;
use jiff::{SignedDuration, Timestamp};
use serde::Deserialize;
use serde_json::{Value, json};

use super::work::ask;

#[derive(Deserialize)]
struct Report {
    #[serde(default)]
    left: Vec<Left>,
}

#[derive(Deserialize)]
struct Left {
    why: String,
}

/// Takes the cards of the project at a root into kalfa. Whether there were any.
pub fn take_in(root: &Path) -> Result<bool> {
    let path = Folder::of(root).board();
    let board = Board::load(&path)?;
    if board.columns.iter().all(|column| column.cards.is_empty()) {
        return Ok(false);
    }
    let changed = std::fs::metadata(&path).and_then(|file| file.modified()).unwrap_or_else(|_| SystemTime::now());
    let document = document(root, &board, Timestamp::try_from(changed)?).to_string();
    let Some(report) = ask::<Report>(root, &["setup", "import"], Some(&document))? else { return Ok(false) };
    if let Some(left) = report.left.first() {
        bail!("{} of the cards in {} stay there: {}", report.left.len(), path.display(), left.why);
    }
    if path.starts_with(paths::home()) {
        let aside = aside(&path);
        std::fs::rename(&path, &aside).with_context(|| format!("cannot move {} aside", path.display()))?;
    }
    Ok(true)
}

/// Where a file is kept that is not used any more, beside any other that was kept so.
fn aside(path: &Path) -> PathBuf {
    let named = |number: usize| {
        let number = if number == 1 { String::new() } else { format!("-{number}") };
        path.with_file_name(format!("board.before-kalfa{number}.md"))
    };
    (1..).map(named).find(|path| !path.exists()).unwrap_or_else(|| named(1))
}

/// The cards as kalfa takes them: those of the first column have not begun, those of the last are done, and what is
/// between is work that goes on. Each is a second older than the one before it, since a list has the newest first.
fn document(root: &Path, board: &Board, newest: Timestamp) -> Value {
    let last = board.columns.len() - 1;
    let (mut notes, mut tasks) = (Vec::new(), Vec::new());
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for (index, column) in board.columns.iter().enumerate() {
        for card in column.cards.iter().filter(|card| !card.text.trim().is_empty()) {
            let same = seen.entry(&card.text).or_default();
            *same += 1;
            let mark = mark(&card.text, *same);
            let age = SignedDuration::from_secs((notes.len() + tasks.len()) as i64);
            let at = &(newest - age).to_string();
            if card.done || (index == last && last > 0) {
                notes.push(note(root, card, &mark, at, "done"));
            } else if column.name.trim().eq_ignore_ascii_case("later") {
                notes.push(note(root, card, &mark, at, "deferred"));
            } else if index == 0 {
                notes.push(note(root, card, &mark, at, "inbox"));
            } else {
                tasks.push(json!({
                    "folder": root, "id": format!("{}{mark}", words(title(card))), "goal": title(card), "status": "open",
                    "started": at, "updated": at, "notes": card.details().trim(),
                }));
            }
        }
    }
    json!({ "protocol": 1, "from": "casterm", "notes": notes, "tasks": tasks })
}

fn note(root: &Path, card: &Card, mark: &str, at: &str, state: &str) -> Value {
    let mut note = json!({
        "folder": root, "id": format!("card-{mark}"), "title": title(card), "words": card.text.trim(), "state": state, "made": at,
    });
    if state == "done" {
        note["result"] = json!("It was done on the board before");
    }
    note
}

fn title(card: &Card) -> &str {
    card.text.trim().lines().next().unwrap_or_default().trim()
}

/// The first words of a title as they begin a task's name, by which one knows it in a terminal.
fn words(title: &str) -> String {
    let title = title.to_lowercase();
    let words = title.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).take(4);
    words.map(|word| format!("{word}-")).collect()
}

/// Knows a card by its text (FNV-1a, as names of projects do), so that it comes once however often it is brought.
/// `same` counts those with one text.
fn mark(text: &str, same: usize) -> String {
    let hash = text.bytes().fold(0x811c_9dc5, |hash: u32, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    if same == 1 { format!("{hash:08x}") } else { format!("{hash:08x}-{same}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_become_notes_and_tasks_by_their_columns() {
        let text = "## To do\n\n- [ ] Fix the login\n\twith details\n- [ ] Twice\n- [ ] Twice\n\n## Later\n\n- [ ] Dark mode\n\n\
                    ## Review\n\n- [ ] The menu\n\tjumps\n- [x] It was ticked\n\n## Done\n\n- [x] Start\n";
        let document = document(Path::new("/shop"), &Board::parse(text), "2026-12-01T09:00:00Z".parse().unwrap());
        let notes = document["notes"].as_array().unwrap();
        let said: Vec<_> = notes.iter().map(|note| (&note["title"], &note["state"])).collect();
        let wanted = [
            ("Fix the login", "inbox"),
            ("Twice", "inbox"),
            ("Twice", "inbox"),
            ("Dark mode", "deferred"),
            ("It was ticked", "done"),
            ("Start", "done"),
        ];
        assert_eq!(
            said,
            wanted.map(|(title, state)| (json!(title), json!(state))).iter().map(|(a, b)| (a, b)).collect::<Vec<_>>()
        );
        assert_eq!(notes[0]["words"], "Fix the login\nwith details");
        assert_ne!(notes[1]["id"], notes[2]["id"]);
        let times: Vec<_> = notes.iter().map(|note| note["made"].as_str().unwrap()).collect();
        assert!(times.is_sorted_by(|one, next| one > next), "in the order they had: {times:?}");
        assert!(document["tasks"][0]["id"].as_str().unwrap().starts_with("the-menu-"));
        let [task] = &document["tasks"].as_array().unwrap()[..] else { panic!("one task") };
        assert_eq!(
            (&task["goal"], &task["notes"], &task["status"]),
            (&json!("The menu"), &json!("jumps"), &json!("open"))
        );
    }

    #[test]
    fn a_card_is_known_again_by_its_text() {
        assert_eq!(mark("Fix the login", 1), mark("Fix the login", 1));
        assert_ne!(mark("Fix the login", 1), mark("Fix the logins", 1));
        assert_ne!(mark("Fix the login", 1), mark("Fix the login", 2));
    }
}
