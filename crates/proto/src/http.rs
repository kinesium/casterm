//! A project's HTTP requests, as windows and agents hear of them: what was sent, and what came back. None of it has the
//! value of a secret, whose name stands in its place.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PaneId;

/// What was sent in a project, and with which variables.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
// What an earlier version wrote down has what that knew of.
#[serde(default)]
pub struct Exchanges {
    /// Where the project starts.
    pub root: PathBuf,
    /// The environment that requests get their variables from, by its name.
    pub environment: Option<String>,
    /// Those in which agents may send anything without asking.
    pub open_to_agents: Vec<String>,
    /// The variables that scripts have taken out of answers, by their names.
    pub kept: Vec<String>,
    /// The last one at the end.
    pub sent: Vec<Exchange>,
}

/// A request that was sent, and what became of it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Exchange {
    pub id: u64,
    pub of: Of,
    pub method: String,
    pub url: String,
    pub environment: Option<String>,
    /// Whether an agent sent it, and from which pane.
    pub by_agent: bool,
    pub agent: Option<PaneId>,
    /// When it was sent, in seconds since the epoch.
    pub since: u64,
    pub outcome: Outcome,
}

/// Which request it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Of {
    /// One of a file, by what tells it apart there. That stays as lines come and go around it.
    File { path: PathBuf, key: String },
    /// One that an agent wrote itself.
    Text { text: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Outcome {
    /// It may change something elsewhere, and waits for the user.
    Waits,
    /// It is on its way, or its answer is, of which some is here already.
    Runs {
        status: Option<u16>,
        size: u64,
    },
    Answered {
        status: u16,
        /// How long it took, in milliseconds.
        took: u64,
        size: u64,
    },
    Failed {
        why: String,
    },
    /// The user stopped it.
    Stopped,
    /// It was not sent, as the user said so, or as no agent waited for it any more.
    Refused {
        by_user: bool,
    },
}

impl Outcome {
    pub fn is_over(&self) -> bool {
        !matches!(self, Self::Waits | Self::Runs { .. })
    }
}

/// All that there is to know of an exchange.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Details {
    /// The headers it was sent with, those too that nobody wrote, and its body as far as it is text.
    pub sent: Vec<(String, String)>,
    pub sent_body: Option<String>,
    /// Where it was sent on to, each with the status that said so.
    pub redirects: Vec<(u16, String)>,
    /// The version of HTTP, such as `1.1`.
    pub version: String,
    /// What the server calls the status.
    pub reason: String,
    pub headers: Vec<(String, String)>,
    /// The file with the body.
    pub body: Option<PathBuf>,
    /// The address of the server.
    pub address: String,
    pub times: Times,
    /// What else there is to say, such as that a script was not run.
    pub notes: Vec<String>,
}

impl Details {
    /// The value of a header, whatever its letters' case.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

/// When each part of an exchange was over, in milliseconds since it began. What did not happen, such as a secure
/// connection, is over at 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Times {
    pub found: f32,
    pub connected: f32,
    pub secured: f32,
    /// As the first byte of the answer came.
    pub answered: f32,
    pub done: f32,
}

/// Which requests to send.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Which {
    /// One of a file, by what tells it apart there.
    One {
        path: PathBuf,
        key: String,
    },
    /// All in a file, one after the other.
    All {
        path: PathBuf,
    },
    Text {
        text: String,
    },
}
