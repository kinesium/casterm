//! A project's databases, as windows and agents hear of them. None of it has a password.

use std::path::PathBuf;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::PaneId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Engine {
    Postgres,
    Sqlite,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Database {
    /// What it is asked for by.
    pub name: String,
    pub engine: Engine,
    /// Where it is, without its password.
    pub address: String,
    /// The files that name it, such as `.env (DATABASE_URL)`; none for one the user added.
    pub from: Vec<String>,
    /// Whether agents may change it without asking.
    pub is_open_to_agents: bool,
}

/// A table or a view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Table {
    pub schema: String,
    pub name: String,
    pub is_view: bool,
    pub columns: Vec<Column>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Column {
    pub name: String,
    /// Its type, as the database writes it.
    pub kind: String,
    pub is_nullable: bool,
    /// Whether it is, or is a part of, what tells rows apart.
    pub is_key: bool,
    /// Whether the database fills it in where nothing is given.
    pub is_given: bool,
    /// The column of another table that it refers to, such as `users.id`.
    pub refers_to: Option<String>,
}

/// What a statement answered.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Rows {
    pub columns: Vec<RowColumn>,
    pub rows: Vec<Vec<Cell>>,
    /// Whether there are more rows after these, which can be asked for.
    pub has_more: bool,
    /// How many rows it changed, or gave where only the first of them are here.
    pub count: Option<u64>,
    pub millis: u64,
    /// The table all of the rows are from, where they can be told apart, so that they can be changed.
    pub source: Option<Source>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RowColumn {
    pub name: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Cell {
    Text(String),
    /// The start of one that is too long to be shown, and how long that is in bytes.
    Cut {
        start: String,
        length: u64,
    },
    Null(()),
}

impl Cell {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) | Self::Cut { start: text, .. } => Some(text),
            Self::Null(()) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Source {
    pub schema: String,
    pub table: String,
    /// Which of the table's columns each one is, or none for what is computed.
    pub columns: Vec<Option<String>>,
}

/// What an agent asked a database, which the user sees in the database pane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Asked {
    pub id: u64,
    /// The project's folder.
    pub root: PathBuf,
    pub database: String,
    pub sql: String,
    pub agent: Option<PaneId>,
    /// When it was asked, in seconds since the epoch.
    pub since: u64,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "is", rename_all = "kebab-case")]
pub enum Outcome {
    /// It would change something, and waits for the user.
    Waits,
    Runs,
    Rows {
        count: u64,
        has_more: bool,
    },
    Changed {
        rows: u64,
    },
    Failed {
        error: String,
    },
    /// It did not run, as the user said so, or as no agent waited for it any more.
    Refused {
        by_user: bool,
    },
}
