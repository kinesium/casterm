//! What the user and an agent said to each other, and what the agent did in between, for a phone, on which a terminal is
//! hard to read. It is read from the file the agent keeps its conversation in. An agent whose file Casterm cannot read
//! shows its terminal there.

mod prose;
mod session;
mod steps;

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use casterm_proto::Agent;
use serde::{Deserialize, Serialize};

use self::session::Entry;
pub(crate) use self::session::{At, Detail, Picture};
pub(crate) use self::steps::Step;
use crate::growing::Growing;

/// Something in a conversation.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Part {
    pub id: String,
    /// When it came, in milliseconds since the epoch.
    pub at: u64,
    /// Whether the agent's turn ends with it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ends: bool,
    #[serde(flatten)]
    pub what: What,
}

/// What it is, which the page tells by the name of its field.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum What {
    You {
        you: String,
        #[serde(skip_serializing_if = "is_none")]
        pictures: usize,
    },
    /// The agent's words, as HTML that is safe to show, and as it wrote them.
    Said {
        said: String,
        #[serde(skip)]
        words: String,
    },
    Step {
        step: Step,
    },
    /// What the agent asks in a form, and once the user answered, what.
    Asked {
        #[serde(skip_serializing_if = "Vec::is_empty")]
        asks: Vec<Question>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        asked: Vec<Answered>,
    },
    /// Something neither of them said, such as that a command in the background ended.
    Note {
        note: String,
    },
    /// Why the agent did not get to the end of its turn.
    Wrong {
        wrong: String,
    },
}

/// A question of a form as the agent asked it, which says more of its answers than the screen does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Question {
    pub question: String,
    /// Whether more than one answer may be picked.
    pub several: bool,
    pub options: Vec<Choice>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Choice {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub recommended: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Answered {
    pub question: String,
    pub answer: String,
}

fn is_none(count: &usize) -> bool {
    *count == 0
}

/// Where a line is in the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    pub at: u64,
    pub length: usize,
}

/// A conversation as far as its file was read.
#[derive(Default)]
struct Conversation {
    cwd: PathBuf,
    entries: Vec<Entry>,
    /// Entries by their id.
    known: HashMap<String, usize>,
    /// The entry the next one follows, unless the user went back to an earlier one.
    last: Option<String>,
    parts: Vec<Part>,
    /// Where each part is among the others, by its id.
    order: HashMap<String, usize>,
    /// The lines that hold more of a part than it shows: a step's call and its result.
    places: HashMap<String, Vec<Place>>,
}

/// What reading on changed.
#[derive(Debug, PartialEq)]
pub(crate) enum Changed {
    /// These parts are new, or other than they were.
    Parts(BTreeSet<usize>),
    /// The user went on from an earlier point, so it is another conversation from there.
    All,
    /// The file is not the one that was read before, and has to be read from its start.
    Lost,
}

/// An agent's conversation, read on as the agent goes on.
pub(crate) struct Followed {
    file: Growing,
    cwd: PathBuf,
    conversation: Conversation,
}

impl Followed {
    /// Follows the conversation in a file, of an agent that works in a folder. Nothing is read yet.
    pub fn new(file: &Path, cwd: PathBuf) -> Self {
        Self { file: Growing::new(file), conversation: Conversation::new(cwd.clone()), cwd }
    }

    /// Waits until the agent may have written something.
    pub async fn changed(&mut self) {
        self.file.changed().await;
    }

    /// Reads what the agent wrote since, and says what that changed.
    pub fn read(&mut self) -> io::Result<Changed> {
        let lines = self.file.read()?;
        if lines.text.is_empty() {
            return Ok(Changed::Parts(BTreeSet::new()));
        }
        let is_anew = lines.at == 0;
        if is_anew {
            self.conversation = Conversation::new(self.cwd.clone());
        }
        match self.conversation.take(lines.at, &lines.text) {
            Changed::Lost if !is_anew => {
                self.file.start_over();
                self.read()
            }
            _ if is_anew => Ok(Changed::All),
            changed => Ok(changed),
        }
    }

    pub fn parts(&self) -> &[Part] {
        &self.conversation.parts
    }

    pub fn glance(&self) -> Glance {
        self.conversation.glance()
    }

    /// All there is to a part: a step's whole call with what came of it, or a note's text.
    pub fn detail(&self, part: &str) -> io::Result<Detail> {
        let mut detail = Detail { id: part.to_owned(), ..Detail::default() };
        for place in self.conversation.places.get(part).into_iter().flatten() {
            detail.add(&place.read(self.file.path())?, *place, &self.cwd);
        }
        Ok(detail)
    }
}

impl Place {
    fn read(self, file: &Path) -> io::Result<Vec<u8>> {
        let mut file = File::open(file)?;
        file.seek(SeekFrom::Start(self.at))?;
        let mut line = Vec::new();
        file.take(self.length as u64).read_to_end(&mut line)?;
        Ok(line)
    }
}

/// A picture of a conversation, by where it is in the file.
pub(crate) fn picture(file: &Path, At { at, length, number }: At) -> Option<Picture> {
    Picture::read(&Place { at, length }.read(file).ok()?, number)
}

/// What an agent said last, in plain words, and what it does or asks now.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Glance {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<Question>,
}

/// The file an agent keeps its conversation in, if Casterm can read it: pi's agents, as Castro is one, tell it with the
/// command that brings the conversation back.
pub(crate) fn file_of(agent: &Agent) -> Option<PathBuf> {
    let resume = agent.resume.as_ref()?;
    let at = resume.iter().position(|word| word == "--session")?;
    let path = PathBuf::from(resume.get(at + 1)?);
    (path.is_absolute() && path.extension().is_some_and(|ending| ending == "jsonl")).then_some(path)
}

impl Conversation {
    /// One in a folder, by which its paths are told.
    fn new(cwd: PathBuf) -> Self {
        Self { cwd, ..Self::default() }
    }

    /// Takes lines that were added to the file, the first of which begins at `at`.
    fn take(&mut self, mut at: u64, lines: &[u8]) -> Changed {
        let mut changed = BTreeSet::new();
        let mut went_back = false;
        for line in lines.split_inclusive(|byte| *byte == b'\n') {
            let place = Place { at, length: line.len() };
            at += line.len() as u64;
            let Some(entry) = Entry::read(line, place, &self.cwd) else { continue };
            if entry.parent.as_ref().is_some_and(|parent| !self.known.contains_key(parent)) {
                return Changed::Lost;
            }
            went_back |= entry.parent != self.last;
            self.last = Some(entry.id.clone());
            self.known.insert(entry.id.clone(), self.entries.len());
            self.entries.push(entry);
            if !went_back {
                self.add(self.entries.len() - 1, &mut changed);
            }
        }
        if !went_back {
            return Changed::Parts(changed);
        }
        (self.parts, self.order, self.places) = Default::default();
        for entry in self.branch() {
            self.add(entry, &mut changed);
        }
        Changed::All
    }

    /// The entries from the first to the last one, without those the user went back from.
    fn branch(&self) -> Vec<usize> {
        let before = |entry: &usize| self.known.get(self.entries[*entry].parent.as_ref()?).copied();
        let last = self.last.as_ref().and_then(|last| self.known.get(last).copied());
        let mut branch: Vec<usize> = std::iter::successors(last, before).take(self.entries.len()).collect();
        branch.reverse();
        branch
    }

    fn add(&mut self, entry: usize, changed: &mut BTreeSet<usize>) {
        let entry = &self.entries[entry];
        for part in &entry.parts {
            changed.insert(self.parts.len());
            self.order.insert(part.id.clone(), self.parts.len());
            self.places.insert(part.id.clone(), vec![entry.place]);
            self.parts.push(part.clone());
        }
        // A result belongs to its step, which stands where it began.
        if let Some(result) = &entry.result
            && let Some(at) = self.order.get(&result.call).copied()
        {
            result.settle(&mut self.parts[at]);
            self.places.entry(result.call.clone()).or_default().push(entry.place);
            changed.insert(at);
        }
    }

    fn glance(&self) -> Glance {
        let said = self.parts.iter().rev().find_map(|part| match &part.what {
            What::Said { words, .. } => Some(prose::plain(words)),
            _ => None,
        });
        let turn = || self.parts.iter().rev().take_while(|part| !part.ends);
        let does = turn().find_map(|part| match &part.what {
            What::Step { step } if step.over.is_none() => Some(step.now()),
            _ => None,
        });
        let asks = turn().find_map(|part| match &part.what {
            What::Asked { asks, asked } if asked.is_empty() => Some(asks.clone()),
            _ => None,
        });
        Glance { said: said.filter(|said| !said.is_empty()), does, asks: asks.unwrap_or_default() }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A session file of lines that follow each other, unless they say otherwise.
    fn lines(all: &[Value]) -> Vec<u8> {
        let mut last = Value::Null;
        let mut text = Vec::new();
        for (number, line) in all.iter().enumerate() {
            let mut line = line.clone();
            let id = line["id"].as_str().map_or_else(|| format!("e{number}"), Into::into);
            line["id"] = json!(id);
            if line["type"] != "session" {
                if line["parentId"].is_null() {
                    line["parentId"] = last;
                }
                last = json!(id);
            }
            text.extend(line.to_string().bytes());
            text.push(b'\n');
        }
        text
    }

    fn user(text: &str) -> Value {
        json!({ "type": "message", "message": { "role": "user", "content": [{ "type": "text", "text": text }], "timestamp": 1000 } })
    }

    fn agent(content: Value, stop: &str) -> Value {
        json!({ "type": "message", "message": { "role": "assistant", "content": content, "stopReason": stop, "timestamp": 2000 } })
    }

    fn call(id: &str, name: &str, arguments: Value) -> Value {
        json!({ "type": "toolCall", "id": id, "name": name, "arguments": arguments })
    }

    fn result(call: &str, name: &str, text: &str, failed: bool, details: Value) -> Value {
        json!({ "type": "message", "message": { "role": "toolResult", "toolCallId": call, "toolName": name,
            "content": [{ "type": "text", "text": text }], "isError": failed, "details": details, "timestamp": 5000 } })
    }

    fn read(all: &[Value]) -> Conversation {
        let mut conversation = Conversation::new("/work/shop".into());
        conversation.take(0, &lines(all));
        conversation
    }

    fn shown(conversation: &Conversation) -> Vec<String> {
        let shown = conversation.parts.iter().map(|part| {
            let mut words = match &part.what {
                What::You { you, .. } => format!("you: {you}"),
                What::Said { said, .. } => format!("said: {said}"),
                What::Step { step } => format!("step: {} {}", step.did, step.what),
                What::Asked { asks, asked } => format!("asked: {} {}", asks.len(), asked.len()),
                What::Note { note } => format!("note: {note}"),
                What::Wrong { wrong } => format!("wrong: {wrong}"),
            };
            words.push_str(if part.ends { " |" } else { "" });
            words
        });
        shown.collect()
    }

    #[test]
    fn a_conversation_is_what_was_said_and_done_in_its_order() {
        let conversation = read(&[
            json!({ "type": "session", "version": 3, "cwd": "/work/shop" }),
            json!({ "type": "model_change", "modelId": "x" }),
            json!({ "type": "message", "message": { "role": "system", "content": "", "sections": {} } }),
            user("Fix the total\nEditor: src/total.ts:4:1"),
            agent(
                json!([{ "type": "thinking", "thinking": "hm" }, { "type": "text", "text": "I look **first**." }, call("c1", "bash", json!({ "command": "cd /work/shop && npm test" }))]),
                "toolUse",
            ),
            result("c1", "bash", "Tests  23 passed (23)", false, Value::Null),
            agent(json!([{ "type": "text", "text": "Done." }]), "stop"),
        ]);
        let expected = [
            "you: Fix the total",
            "said: <p>I look <strong>first</strong>.</p>",
            "step: Ran npm test",
            "said: <p>Done.</p> |",
        ];
        assert_eq!(shown(&conversation), expected);
        assert_eq!(conversation.glance(), Glance { said: Some("Done.".into()), ..Glance::default() });
    }

    #[test]
    fn a_step_is_changed_by_its_result_where_it_stands() {
        let all = [
            user("Go"),
            agent(
                json!([
                    call("c1", "read", json!({ "path": "/work/shop/src/a.ts" })),
                    call("c2", "bash", json!({ "command": "make" }))
                ]),
                "toolUse",
            ),
            result("c1", "read", "one\ntwo", false, Value::Null),
            result("c2", "bash", "no rule\n\nCommand exited with code 2", true, Value::Null),
        ];
        let mut conversation = Conversation::new("/work/shop".into());
        let text = lines(&all);
        let before = lines(&all[..2]).len();
        assert_eq!(conversation.take(0, &text[..before]), Changed::Parts([0, 1, 2].into()));
        assert_eq!(conversation.glance().does.as_deref(), Some("Running make"));
        // The rest comes later, as the agent writes it.
        assert_eq!(conversation.take(before as u64, &text[before..]), Changed::Parts([1, 2].into()));
        let steps = conversation.parts.iter().filter_map(|part| match &part.what {
            What::Step { step } => Some((step.figure.as_deref(), step.failed, step.over)),
            _ => None,
        });
        assert_eq!(
            steps.collect::<Vec<_>>(),
            [(Some("2 lines"), false, Some(5000)), (Some("exit 2"), true, Some(5000))]
        );
        assert_eq!(conversation.glance().does, None);
    }

    #[test]
    fn going_back_leaves_out_what_came_after() {
        let mut first = user("First");
        first["id"] = json!("a");
        let mut again = user("Another way");
        again["parentId"] = json!("a");
        let all = [first, agent(json!([{ "type": "text", "text": "One way" }]), "stop"), again];
        let mut conversation = Conversation::new("/".into());
        assert_eq!(conversation.take(0, &lines(&all)), Changed::All);
        assert_eq!(shown(&conversation), ["you: First", "you: Another way"]);
    }

    #[test]
    fn a_turn_that_is_cut_off_says_so() {
        let mut failed = agent(json!([]), "error");
        failed["message"]["errorMessage"] = json!("Overloaded");
        let conversation =
            read(&[user("Go"), agent(json!([{ "type": "text", "text": "Half" }]), "aborted"), user("On"), failed]);
        assert_eq!(
            shown(&conversation),
            ["you: Go", "said: <p>Half</p>", "wrong: Stopped |", "you: On", "wrong: Overloaded |"]
        );
    }

    #[test]
    fn a_form_says_what_its_answers_mean_and_then_what_was_answered() {
        let options =
            json!([{ "label": "Inbox", "about": "Who waits is first", "recommended": true }, { "label": "Deck" }]);
        let ask = call(
            "c1",
            "ask",
            json!({ "questions": [{ "name": "Phone", "question": "Which one?", "options": options }] }),
        );
        let answers = json!({ "answers": [
            { "name": "Phone", "asks": "Which one?", "picked": ["Inbox"], "notes": [{ "on": "Inbox", "says": "larger text" }] },
            { "name": "Look", "asks": "Which look?", "picked": [], "own": "the light one", "notes": [] },
        ] });
        let all = [agent(json!([ask]), "toolUse"), result("c1", "ask", "Which one?\n  Inbox", false, answers)];
        let conversation = read(&all[..1]);
        let asks = conversation.glance().asks;
        assert_eq!(
            (asks[0].question.as_str(), asks[0].options[0].about.as_deref()),
            ("Which one?", Some("Who waits is first"))
        );
        assert!(asks[0].options[0].recommended && !asks[0].options[1].recommended);

        let conversation = read(&all);
        let What::Asked { asked, .. } = &conversation.parts[0].what else { panic!("asked") };
        let said: Vec<_> = asked.iter().map(|it| (it.question.as_str(), it.answer.as_str())).collect();
        assert_eq!(said, [("Which one?", "Inbox (larger text)"), ("Which look?", "the light one")]);
        assert!(conversation.glance().asks.is_empty());
    }

    #[test]
    fn what_it_cannot_read_costs_nothing_else() {
        let mut text = lines(&[user("One")]);
        text.extend(b"{\"type\":\"message\",\"id\":\"x\",\"parentId\":\"e0\",\"message\":{\"role\":7}}\nnot json\n");
        text.extend(br#"{"type":"label","id":"y","parentId":"e0","label":3}"#);
        text.push(b'\n');
        let mut conversation = Conversation::new("/".into());
        conversation.take(0, &text);
        assert_eq!(shown(&conversation), ["you: One"]);
    }

    #[test]
    fn all_there_is_to_a_step_is_read_from_its_lines() {
        let looked = json!({ "type": "message", "message": { "role": "toolResult", "toolCallId": "c2", "toolName": "read", "isError": false, "timestamp": 1,
            "content": [{ "type": "text", "text": "Read image file" }, { "type": "image", "data": "aGk=", "mimeType": "image/png" }] } });
        let all = [
            agent(
                json!([
                    call("c1", "edit", json!({ "path": "src/a.ts", "edits": [] })),
                    call("c2", "read", json!({ "path": "b.png" }))
                ]),
                "toolUse",
            ),
            result(
                "c1",
                "edit",
                "Successfully replaced",
                false,
                json!({ "diff": "  1 a\n- 2 b\n+ 2 c", "firstChangedLine": 2 }),
            ),
            looked,
        ];
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("s.jsonl");
        std::fs::write(&file, lines(&all)).unwrap();
        let mut followed = Followed::new(&file, "/work/shop".into());
        assert_eq!(followed.read().unwrap(), Changed::All);
        let detail = |id: &str| followed.detail(id).unwrap();
        let edit = detail("c1");
        assert_eq!((edit.call.as_str(), edit.diff.as_deref()), ("src/a.ts", Some("  1 a\n- 2 b\n+ 2 c")));
        let shown = picture(&file, detail("c2").pictures[0]).unwrap();
        assert_eq!((shown.kind, shown.bytes.as_slice()), ("image/png", b"hi".as_slice()));
        assert!(picture(&file, At { number: 1, ..detail("c2").pictures[0] }).is_none());
        let What::Step { step } = &followed.parts()[0].what else { panic!("a step") };
        assert_eq!((step.added, step.removed), (Some(1), Some(1)));
    }

    #[test]
    fn a_file_that_was_written_anew_is_read_from_its_start() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("s.jsonl");
        std::fs::write(&file, lines(&[user("One")])).unwrap();
        let mut followed = Followed::new(&file, "/".into());
        followed.read().unwrap();
        // Longer than before, and with other entries in it.
        let mut other = user("Another conversation, whose first message is longer");
        other["id"] = json!("other");
        std::fs::write(&file, lines(&[other, user("Two")])).unwrap();
        assert_eq!(followed.read().unwrap(), Changed::All);
        assert_eq!(shown(&followed.conversation).len(), 2);
    }

    #[test]
    fn an_agent_tells_its_file_with_how_to_resume() {
        let agent = |words: &[&str]| Agent {
            name: "castro".into(),
            state: Default::default(),
            message: None,
            ask: None,
            progress: None,
            since: 0,
            resume: Some(words.iter().map(|word| (*word).to_owned()).collect()),
            limit: None,
        };
        assert_eq!(file_of(&agent(&["castro", "--session", "/a/b.jsonl"])), Some("/a/b.jsonl".into()));
        assert_eq!(file_of(&agent(&["castro", "--session", "01a2"])), None);
        assert_eq!(file_of(&agent(&["claude", "--continue"])), None);
    }
}
