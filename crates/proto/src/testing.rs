//! The tests of projects, as the daemon tells of them: which run, and what became of each the last time.

use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PaneId;

/// The name of the run a project's tests are in.
pub const RUN: &str = "tests";

/// Some tests: one by its names, or all in a group, a file or a folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct Tests {
    pub path: PathBuf,
    /// The names of the groups it is in, the outermost first, and its own; none for all there are in the file or folder.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
}

impl Tests {
    pub fn in_path(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), names: Vec::new() }
    }

    /// Whether a test, or a group, is among them.
    pub fn has(&self, path: &Path, names: &[String]) -> bool {
        if self.names.is_empty() {
            path.starts_with(&self.path)
        } else {
            path == self.path && names.starts_with(&self.names)
        }
    }

    /// Whether what is said of a test, or of a whole file that did not even begin to run, tells of any of them.
    pub fn hear_of(&self, path: &Path, names: &[String]) -> bool {
        self.has(path, names) || names.is_empty() && path == self.path
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Skipped,
    Passed,
    // The last, as of several that one line makes the worst counts.
    Failed,
}

/// What became of a test the last time it ran.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Tested {
    pub path: PathBuf,
    /// The names of its groups and its own, as [`Tests`] has them; none for a file that did not even begin to run.
    pub names: Vec<String>,
    /// Which one it is of several that one line makes, by its title or its arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub case: Option<String>,
    pub outcome: Outcome,
    /// How long it took, in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub took: Option<u64>,
    /// What went wrong, in its own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The line of its file where that was, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// When, in seconds since the epoch.
    pub at: u64,
}

/// How the last run of a project's tests went.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Went {
    /// How many there were of each. None at all where the tests did not run, as when they do not compile.
    pub passed: usize,
    pub failed: usize,
    pub skipped: usize,
    /// Whether something else went wrong, such as a part of them that does not compile.
    pub is_partial: bool,
    /// The pane with all they wrote.
    pub pane: PaneId,
    /// Whether an agent had them run, which then hears of it itself.
    pub by_agent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TestState {
    /// Where the project starts.
    pub root: PathBuf,
    /// Those that run now.
    pub running: Vec<Tests>,
    pub results: Vec<Tested>,
    /// How they went last; none while they run, and before the daemon has seen any run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub went: Option<Went>,
}

impl Went {
    /// How they went, in words.
    pub fn words(&self) -> String {
        let counts = [(self.failed, "failed"), (self.passed, "passed"), (self.skipped, "skipped")];
        let words: Vec<String> =
            counts.iter().filter(|(count, _)| *count > 0).map(|(count, how)| format!("{count} {how}")).collect();
        match (words.is_empty(), self.is_partial) {
            (true, _) => "The tests did not run".into(),
            (false, true) => format!("{}, and something else went wrong", words.join(", ")),
            (false, false) => words.join(", "),
        }
    }
}
