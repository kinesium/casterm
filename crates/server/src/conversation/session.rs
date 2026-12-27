//! pi's session files, which Castro's are too: a line of JSON for each entry, which names the one it follows, so whoever
//! goes back to an earlier one and on from there begins a branch. pi's docs/session-format.md describes them.

use std::borrow::Cow;
use std::fmt;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::de::{SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::{Answered, Part, Place, Question, Step, What, prose, steps};

/// What a line holds of a conversation.
pub(super) struct Entry {
    pub id: String,
    pub parent: Option<String>,
    pub place: Place,
    pub parts: Vec<Part>,
    pub result: Option<Outcome>,
}

/// What came of a step.
pub(super) struct Outcome {
    pub call: String,
    at: u64,
    figure: Option<String>,
    failed: bool,
    changed: Option<(usize, usize)>,
    answers: Vec<Answered>,
}

/// All there is to a part.
#[derive(Default, Serialize)]
pub(crate) struct Detail {
    pub id: String,
    /// The command, or the file with its whole path, or what else the step was given.
    pub call: String,
    /// What a file has instead of what: a line each, marked by how it begins.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    /// Where the pictures among what came of it are, which may be megabytes and are asked for one by one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<At>,
    /// The words of a note, as HTML.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
}

/// Where a picture is: in which line of the file, and which one it is there. An address says so too, which cannot have
/// numbers in what is within something else.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct At {
    pub at: u64,
    pub length: usize,
    pub number: usize,
}

/// A picture as a browser shows it.
pub(crate) struct Picture {
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Line<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    id: Option<String>,
    parent_id: Option<String>,
    message: Option<Message>,
    custom_type: Option<String>,
    content: Content,
    display: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Message {
    role: String,
    content: Content,
    timestamp: u64,
    stop_reason: Option<String>,
    error_message: Option<String>,
    tool_call_id: String,
    tool_name: String,
    is_error: bool,
    details: Value,
}

/// Words, or a list of words, pictures and calls.
#[derive(Default)]
struct Content(Vec<Block>);

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    text: String,
    id: String,
    name: String,
    arguments: Value,
}

impl<'de> Deserialize<'de> for Content {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Either;
        impl<'de> Visitor<'de> for Either {
            type Value = Content;

            fn expecting(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
                to.write_str("words or a list")
            }

            fn visit_str<E>(self, text: &str) -> Result<Content, E> {
                Ok(Content(vec![Block { kind: "text".into(), text: text.into(), ..Block::default() }]))
            }

            fn visit_unit<E>(self) -> Result<Content, E> {
                Ok(Content::default())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut all: A) -> Result<Content, A::Error> {
                let mut blocks = Vec::new();
                while let Some(block) = all.next_element()? {
                    blocks.push(block);
                }
                Ok(Content(blocks))
            }
        }
        from.deserialize_any(Either)
    }
}

impl Content {
    fn text(&self) -> String {
        let texts = self.0.iter().filter(|block| block.kind == "text").map(|block| block.text.as_str());
        texts.collect::<Vec<_>>().join("\n")
    }
}

/// The lines Castro adds to a message for the agent alone: where the user is in the editor, and what they reverted.
const FOR_THE_AGENT: [&str; 2] = ["Editor: ", "Reverted in review: "];

impl Entry {
    /// An entry with what of it belongs in a conversation, which is nothing for most kinds.
    pub fn read(line: &[u8], place: Place, cwd: &Path) -> Option<Self> {
        /// Of an entry in a form that is not known, as the next version of pi may have, only its place counts.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Bare {
            id: String,
            parent_id: Option<String>,
        }
        let line = serde_json::from_slice(line).or_else(|_| {
            let Bare { id, parent_id } = serde_json::from_slice(line)?;
            serde_json::Result::Ok(Line { id: Some(id), parent_id, ..Line::default() })
        });
        let Line { kind, id, parent_id, message, custom_type, content, display } = line.ok()?;
        // The file's first line is about the session, and nothing follows it.
        let id = id.filter(|_| kind != "session")?;
        let mut entry = Self { id, parent: parent_id, place, parts: Vec::new(), result: None };
        match (kind.as_ref(), message) {
            ("message", Some(message)) => entry.take(message, cwd),
            ("custom_message", _) if display => entry.note(note(custom_type.as_deref(), &content.text())),
            ("compaction", _) => entry.note("What came before was summed up for the agent".into()),
            _ => {}
        }
        Some(entry)
    }

    fn part(&mut self, at: u64, id: Option<String>, what: What) {
        let id = id.unwrap_or_else(|| format!("{}.{}", self.id, self.parts.len()));
        self.parts.push(Part { id, at, ends: false, what });
    }

    fn note(&mut self, note: String) {
        self.part(0, None, What::Note { note });
    }

    fn take(&mut self, message: Message, cwd: &Path) {
        let at = message.timestamp;
        match message.role.as_str() {
            "user" => {
                let text = message.content.text();
                let own = text.lines().filter(|line| !FOR_THE_AGENT.iter().any(|start| line.starts_with(start)));
                let you = own.collect::<Vec<_>>().join("\n").trim().to_owned();
                let pictures = message.content.0.iter().filter(|block| block.kind == "image").count();
                if !you.is_empty() || pictures > 0 {
                    self.part(at, None, What::You { you, pictures });
                }
            }
            "assistant" => {
                for block in message.content.0 {
                    match block.kind.as_str() {
                        "text" if !block.text.trim().is_empty() => {
                            self.part(at, None, What::Said { said: prose::html(&block.text), words: block.text });
                        }
                        "toolCall" => {
                            let what = if block.name == "ask" {
                                let asks = block.arguments["questions"].as_array().into_iter().flatten();
                                let asks = asks.filter_map(|ask| Question::deserialize(ask).ok()).collect();
                                What::Asked { asks, asked: Vec::new() }
                            } else {
                                What::Step { step: Step::of(&block.name, &block.arguments, cwd) }
                            };
                            self.part(at, Some(block.id), what);
                        }
                        _ => {}
                    }
                }
                match message.stop_reason.as_deref() {
                    Some("aborted") => self.part(at, None, What::Wrong { wrong: "Stopped".into() }),
                    Some("error") => {
                        let wrong = message.error_message.unwrap_or_else(|| "The model gave no answer".into());
                        self.part(at, None, What::Wrong { wrong });
                    }
                    _ => {}
                }
                if message.stop_reason.is_some_and(|reason| reason != "toolUse")
                    && let Some(last) = self.parts.last_mut()
                {
                    last.ends = true;
                }
            }
            "toolResult" => {
                let Message { tool_name, tool_call_id: call, content, is_error: failed, details, .. } = message;
                let changed = details["diff"].as_str().map(steps::lines_changed);
                let figure = steps::figure(&tool_name, &content.text(), failed);
                self.result = Some(Outcome { call, at, figure, failed, changed, answers: answers(&details) });
            }
            _ => {}
        }
    }
}

/// What a note of Castro's own says in a line. The rest of it is a tap away.
fn note(kind: Option<&str>, text: &str) -> String {
    match kind {
        Some("castro-handoff") => "Carries on from an earlier session".into(),
        Some("castro-handoff-request") => "Asked to hand off to a new session".into(),
        _ => text.lines().find(|line| !line.trim().is_empty()).unwrap_or_default().trim().to_owned(),
    }
}

/// What the user answered in Castro's form: the answers they picked, or their own words, with what they added.
fn answers(details: &Value) -> Vec<Answered> {
    let read = |answer: &Value| {
        let picked = answer["picked"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let own = answer["own"].as_str().filter(|own| !own.is_empty());
        let said = picked.chain(own).collect::<Vec<_>>().join(", ");
        let notes = answer["notes"].as_array().into_iter().flatten().filter_map(|note| note["says"].as_str());
        let answer_with_notes = notes.fold(said, |said, note| format!("{said} ({note})"));
        Some(Answered { question: answer["asks"].as_str()?.to_owned(), answer: answer_with_notes })
    };
    details["answers"].as_array().into_iter().flatten().filter_map(read).collect()
}

impl Outcome {
    /// Puts what came of a step where it stands.
    pub fn settle(&self, part: &mut Part) {
        match &mut part.what {
            What::Step { step } => {
                (step.over, step.failed) = (Some(self.at), self.failed);
                step.figure = self.figure.clone().or(step.figure.take());
                if let Some((added, removed)) = self.changed {
                    (step.added, step.removed) = (Some(added), Some(removed));
                }
            }
            What::Asked { asked, .. } => asked.clone_from(&self.answers),
            _ => {}
        }
    }
}

impl Detail {
    /// Adds what a line of the file says of the part.
    pub fn add(&mut self, line: &[u8], place: Place, cwd: &Path) {
        let Ok(Line { message, content, .. }) = serde_json::from_slice(line) else { return };
        let Some(message) = message else {
            self.said = Some(prose::html(&content.text()));
            return;
        };
        if message.role == "assistant" {
            if let Some(call) = message.content.0.iter().find(|block| block.id == self.id) {
                (self.call, self.diff) = steps::whole(&call.name, &call.arguments, cwd);
            }
            return;
        }
        let pictures = message.content.0.iter().filter(|block| block.kind == "image").count();
        self.pictures = (0..pictures).map(|number| At { at: place.at, length: place.length, number }).collect();
        if message.role == "toolResult" {
            self.diff = message.details["diff"].as_str().map(Into::into).or(self.diff.take());
            let out = steps::plain(&message.content.text());
            self.out = Some(out).filter(|out| !out.trim().is_empty() && self.diff.is_none());
        }
    }
}

impl Picture {
    /// One of the pictures in a line of the file.
    pub fn read(line: &[u8], number: usize) -> Option<Self> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Held {
            message: Shown,
        }
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Shown {
            content: Vec<Kept>,
        }
        #[derive(Default, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        struct Kept {
            #[serde(rename = "type")]
            kind: String,
            data: String,
            mime_type: String,
        }
        // Nothing else is given out as a picture, whatever the file says it is.
        const KINDS: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
        let held: Held = serde_json::from_slice(line).ok()?;
        let kept = held.message.content.into_iter().filter(|block| block.kind == "image").nth(number)?;
        let kind = KINDS.into_iter().find(|kind| *kind == kept.mime_type)?;
        Some(Self { kind, bytes: BASE64_STANDARD.decode(kept.data).ok()? })
    }
}
