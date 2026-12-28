//! A project's HTTP requests: what its `.http` files say, what their variables stand for, and what comes back.
//!
//! The daemon sends them, so that the user and agents share their cookies and answers, and nothing here knows of it. An
//! editor reads the same files for their colors and for what may come next.

pub mod answers;
mod complete;
pub mod cookies;
mod curl;
pub mod environment;
mod json;
mod made;
mod parse;
mod ready;
mod scripts;
mod values;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use casterm_proto::paths;
use ignore::WalkBuilder;

pub use complete::{Suggestion, about, complete, unknown};
pub use curl::{Answer, Files, send};
pub use json::laid_out;
pub use parse::{File, Is, Request, has_requests, parse};
pub use ready::{Ready, as_curl, ready};
pub use scripts::kept;
pub use values::{Sources, Values, named};

/// A folder with more such files than this has them as its data.
const MOST_FILES: usize = 400;

/// The files with requests in a project, with what they say.
pub fn all(root: &Path) -> BTreeMap<PathBuf, File> {
    // Of a folder that is no project only what lies right in it is looked at.
    let walk = WalkBuilder::new(root).max_depth((!paths::is_project(root)).then_some(1)).build();
    let files = walk.flatten().map(ignore::DirEntry::into_path).filter(|path| has_requests(path) && path.is_file());
    let read = |path: PathBuf| {
        let text = std::fs::read_to_string(&path).ok()?;
        Some((path, parse(&text)))
    };
    files.take(MOST_FILES).filter_map(read).collect()
}
