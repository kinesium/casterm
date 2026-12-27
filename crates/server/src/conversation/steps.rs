//! What an agent does, in the words Castro has for it: what a step does while it goes on and what it did, to what, and
//! what came of it. A tool there are no words for is called by its own name.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use casterm_proto::paths;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;

/// The most letters of a command, a pattern or whatever else a step is done to, which a phone cuts anyway.
const LETTERS: usize = 160;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Step {
    /// What it does and what it did, as Reading and Read.
    pub does: Cow<'static, str>,
    pub did: Cow<'static, str>,
    /// What it does it to: a file by its name, or a command.
    pub what: String,
    /// The folder of the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub within: Option<String>,
    pub kind: Kind,
    /// What came of it, in a word or two.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub figure: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// When it was over, in milliseconds since the epoch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    /// It only looks at something.
    Look,
    /// A command, which is shown as one.
    Run,
    /// It changes a file.
    Change,
}

impl Step {
    pub fn of(tool: &str, arguments: &Value, cwd: &Path) -> Self {
        let text = |name: &str| arguments[name].as_str().filter(|text| !text.is_empty());
        let step = |does: &'static str, did: &'static str, what: String, kind| Self {
            does: does.into(),
            did: did.into(),
            what: shortened(&what),
            within: None,
            kind,
            figure: None,
            added: None,
            removed: None,
            failed: false,
            over: None,
        };
        let on_file = |does, did, kind| {
            let (name, within) = file(text("path").or(text("file_path")).unwrap_or("."), cwd);
            Self { within, ..step(does, did, name, kind) }
        };
        let quoted = |text: Option<&str>| text.map(|text| format!("“{text}”")).unwrap_or_default();
        match tool {
            "bash" => step("Running", "Ran", command(text("command").unwrap_or_default()), Kind::Run),
            "read" => on_file("Reading", "Read", Kind::Look),
            "ls" => on_file("Listing", "Listed", Kind::Look),
            "edit" => on_file("Editing", "Edited", Kind::Change),
            "write" => {
                let added = text("content").map(|content| content.lines().count());
                Self { added, ..on_file("Writing", "Wrote", Kind::Change) }
            }
            "grep" => step("Searching for", "Searched for", quoted(text("pattern")), Kind::Look),
            "find" => step("Looking for", "Looked for", quoted(text("pattern")), Kind::Look),
            "web_search" => {
                let first = text("query").or_else(|| arguments["queries"][0].as_str());
                step("Searching the web for", "Searched the web for", quoted(first), Kind::Look)
            }
            "fetch_content" => {
                let first = text("url").or_else(|| arguments["urls"][0].as_str()).unwrap_or_default();
                let address = first.trim_start_matches("https://").trim_start_matches("www.");
                step("Fetching", "Fetched", address.into(), Kind::Look)
            }
            "definition" => {
                step("Finding", "Found", format!("where {} is", text("symbol").unwrap_or_default()), Kind::Look)
            }
            "usages" => {
                step("Finding", "Found", format!("what uses {}", text("symbol").unwrap_or_default()), Kind::Look)
            }
            "diagnostics" => {
                let files = arguments["paths"].as_array().map_or(0, Vec::len);
                step("Checking", "Checked", counted(files, "file", "files"), Kind::Look)
            }
            "task" => match text("action") {
                Some("create") => step("Creating", "Created", "a task".into(), Kind::Look),
                Some("finish") => step("Finishing", "Finished", "the task".into(), Kind::Look),
                Some("list") => step("Listing", "Listed", "the tasks".into(), Kind::Look),
                _ => step("Updating", "Updated", "the task".into(), Kind::Look),
            },
            "history" => step("Searching", "Searched", "earlier sessions".into(), Kind::Look),
            "background" => {
                let id = text("id").unwrap_or("the background commands").to_owned();
                match text("action") {
                    Some("wait") => step("Waiting for", "Waited for", id, Kind::Look),
                    Some("stop") => step("Stopping", "Stopped", id, Kind::Look),
                    _ => step("Looking at", "Looked at", id, Kind::Look),
                }
            }
            _ => {
                let said = ["action", "command", "query", "path", "url", "name", "id"].into_iter().find_map(text);
                let what = [Some(tool.replace('_', " ")), said.map(Into::into)].into_iter().flatten();
                step("Using", "Used", what.collect::<Vec<_>>().join(": "), Kind::Look)
            }
        }
    }

    /// What it does now, for a line that says so.
    pub fn now(&self) -> String {
        format!("{} {}", self.does, self.what)
    }
}

/// All a step was given: its command or the whole path of its file, and what it writes there as lines that are new.
pub(super) fn whole(tool: &str, arguments: &Value, cwd: &Path) -> (String, Option<String>) {
    let text = |name: &str| arguments[name].as_str();
    if let Some(command) = text("command") {
        return (command.trim().to_owned(), None);
    }
    if let Some(path) = text("path").or(text("file_path")) {
        let written = text("content").filter(|_| tool == "write");
        let new = written.map(|content| content.lines().map(|line| format!("+ {line}")).collect::<Vec<_>>().join("\n"));
        let path = absolute(path, cwd);
        return (path.strip_prefix(cwd).map_or_else(|_| paths::short(&path), |own| own.display().to_string()), new);
    }
    let given = arguments.as_object().into_iter().flatten().filter(|(_, value)| !value.is_null());
    let said = given.map(|(name, value)| match value.as_str() {
        Some(text) => format!("{name}: {text}"),
        None => format!("{name}: {value}"),
    });
    (said.collect::<Vec<_>>().join("\n"), None)
}

/// What came of a step in a word or two: what a test run says of itself, how a command failed, or how much there was.
pub(super) fn figure(tool: &str, output: &str, failed: bool) -> Option<String> {
    let output = plain(output);
    let output = output.trim_end();
    if tool == "bash" {
        static ENDS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"\n*Command (?:exited with code (-?\d+)|timed out after ([\d.]+) seconds?|aborted)$").unwrap()
        });
        if let Some(end) = ENDS.captures(output).filter(|_| failed) {
            return Some(match (end.get(1), end.get(2)) {
                (Some(code), _) => format!("exit {}", code.as_str()),
                (_, Some(time)) => format!("stopped after {} s", time.as_str()),
                _ => "stopped".into(),
            });
        }
        return if failed { Some("failed".into()) } else { outcome(output) };
    }
    match tool {
        _ if failed => Some("failed".into()),
        "read" if output.starts_with("Read image file") => Some("a picture".into()),
        "read" => Some(counted(output.lines().count(), "line", "lines")),
        "grep" => Some(counted(output.lines().filter(|line| is_match(line)).count(), "match", "matches")),
        "find" if output.starts_with("No files found") => Some("nothing".into()),
        "find" => Some(counted(output.lines().count(), "file", "files")),
        _ => None,
    }
}

/// A line of a search's result, as `src/a.ts:12: text`, rather than one of those around it.
fn is_match(line: &str) -> bool {
    static MATCH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^.+?:\d+:").unwrap());
    MATCH.is_match(line)
}

/// What a command that went well says of itself at its end, or how many lines it wrote.
fn outcome(output: &str) -> Option<String> {
    static SUMMARIES: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        let summaries = [
            r"^test result: ok\. (\d+ passed)",
            r"(?i)^\s*Tests?[: ]+(.*\b(?:passed|failed)\b.*?)(?:\s*\(\d+\))?$",
            r"(?i)^\s*(\d+ (?:passing|passed|failing|failed)\b[^,;(]*)",
            r"^=+ ?(.*\b(?:passed|failed)\b.*?) ?=+$",
            r"\b(Found \d+ errors?)\b",
            r"(?i)^\s*(\d+ (?:errors?|warnings?|problems?)\b.*)$",
            r"(?i)^(Build succeeded|BUILD SUCCESSFUL|Compiled successfully)\b",
        ];
        summaries.into_iter().map(|summary| Regex::new(summary).unwrap()).collect()
    });
    let said: Vec<&str> = output.lines().filter(|line| !line.trim().is_empty()).collect();
    if said.is_empty() || output.trim() == "(no output)" {
        return None;
    }
    let ends = said.iter().rev().take(14);
    let summed =
        ends.flat_map(|line| SUMMARIES.iter().filter_map(|summary| Some(summary.captures(line)?[1].trim().to_owned())));
    let summed = summed.map(|found| found.replace(" | ", ", ")).find(|found| found.chars().count() <= 28);
    Some(summed.unwrap_or_else(|| counted(said.len(), "line", "lines")))
}

/// How many lines a change adds and removes.
pub(super) fn lines_changed(diff: &str) -> (usize, usize) {
    let of = |mark| diff.lines().filter(|line| line.starts_with(mark)).count();
    (of('+'), of('-'))
}

/// Output without what only a terminal understands.
pub(super) fn plain(output: &str) -> String {
    static CODES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\)|[@-Z\\-_])|\r").unwrap()
    });
    CODES.replace_all(output, "").into_owned()
}

/// The first line of a command that does something, without the step into a folder before it.
fn command(command: &str) -> String {
    static INTO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"^\s*cd\s+(?:"[^"]+"|'[^']+'|[^\s;&|]+)\s*(?:&&|;|\n)\s*"#).unwrap());
    let rest = INTO.replace(command, "");
    let says_something =
        |line: &&str| !line.trim().is_empty() && !line.trim_start().starts_with('#') && *line != "set -e";
    let first = rest.lines().find(says_something).or_else(|| command.lines().next()).unwrap_or_default();
    first.trim().to_owned()
}

fn absolute(path: &str, cwd: &Path) -> PathBuf {
    cwd.join(paths::expand(path.strip_prefix('@').unwrap_or(path)))
}

/// A file's name, and its folder as it is told in the project.
fn file(path: &str, cwd: &Path) -> (String, Option<String>) {
    let path = absolute(path, cwd);
    let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let within = path.parent().map(|folder| match folder.strip_prefix(cwd) {
        Ok(own) => own.display().to_string(),
        Err(_) => paths::short(folder),
    });
    (name, within.filter(|within| !within.is_empty()))
}

fn shortened(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    match line.char_indices().nth(LETTERS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    }
}

fn counted(count: usize, one: &str, more: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { more })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(tool: &str, arguments: Value) -> (String, Option<String>) {
        let step = Step::of(tool, &arguments, Path::new("/work/shop"));
        (format!("{} {}", step.did, step.what), step.within)
    }

    #[test]
    fn a_step_names_what_it_is_about() {
        assert_eq!(
            said("read", json!({ "path": "/work/shop/src/cart/total.ts" })),
            ("Read total.ts".into(), Some("src/cart".into()))
        );
        assert_eq!(said("edit", json!({ "path": "README.md", "edits": [] })), ("Edited README.md".into(), None));
        assert_eq!(
            said("bash", json!({ "command": "cd /work/shop && npm test 2>&1 | tail -3\necho done" })).0,
            "Ran npm test 2>&1 | tail -3"
        );
        assert_eq!(
            said("bash", json!({ "command": "cd \"/a b\"\n# Looks first\nset -e\ngit status" })).0,
            "Ran git status"
        );
        assert_eq!(said("bash", json!({ "command": "cd /work" })).0, "Ran cd /work");
        assert_eq!(
            said("web_search", json!({ "queries": ["touch scrolling", "x"] })).0,
            "Searched the web for “touch scrolling”"
        );
        assert_eq!(said("fetch_content", json!({ "url": "https://www.example.com/a" })).0, "Fetched example.com/a");
        assert_eq!(said("get_search_content", json!({ "responseId": "x" })).0, "Used get search content");
        assert_eq!(said("mcp", json!({ "action": "list" })).0, "Used mcp: list");
        // Whatever a model leaves out or gets wrong.
        assert_eq!(said("bash", json!({ "command": 7 })).0, "Ran ");
        assert_eq!(said("read", Value::Null).0, "Read shop");
    }

    #[test]
    fn a_figure_is_what_a_command_says_of_itself() {
        let of = |output: &str| figure("bash", output, false);
        assert_eq!(
            of("running 3 tests\n\ntest result: ok. 23 passed; 0 failed; 0 ignored").as_deref(),
            Some("23 passed")
        );
        assert_eq!(
            of(" Test Files  3 passed (3)\n      Tests  23 passed (23)\n   Duration  4.12s").as_deref(),
            Some("23 passed")
        );
        assert_eq!(of("\x1b[32mone\x1b[0m\ntwo\n").as_deref(), Some("2 lines"));
        assert_eq!(of("(no output)"), None);
        assert_eq!(
            figure("bash", "oh\n\nCommand timed out after 60 seconds", true).as_deref(),
            Some("stopped after 60 s")
        );
        assert_eq!(figure("read", "Read image file a.png [image/png]", false).as_deref(), Some("a picture"));
        assert_eq!(figure("grep", "src/a.ts:12: x\nsrc/a.ts-13- y", false).as_deref(), Some("1 match"));
    }

    #[test]
    fn all_a_step_was_given_is_told() {
        let whole = |tool, arguments| whole(tool, &arguments, Path::new("/work/shop"));
        assert_eq!(whole("bash", json!({ "command": "a\nb\n" })).0, "a\nb");
        assert_eq!(
            whole("write", json!({ "path": "/work/shop/a.txt", "content": "x\ny" })),
            ("a.txt".into(), Some("+ x\n+ y".into()))
        );
        assert_eq!(
            whole("task", json!({ "action": "update", "line": null, "count": 2 })).0,
            "action: update\ncount: 2"
        );
    }
}
