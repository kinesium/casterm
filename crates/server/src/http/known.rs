//! What is known of a project's exchanges, and what of it stays when the daemon ends.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use casterm_http::{File, Request, environment};
use casterm_paper::name_of;
use casterm_proto::http::{Details, Exchange, Exchanges, Of, Outcome};
use casterm_proto::paths;
use serde::{Deserialize, Serialize};

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub state: Exchanges,
    pub details: HashMap<u64, Details>,
    /// What scripts took out of answers, for other requests.
    pub kept: BTreeMap<String, String>,
    /// Those that their author does not want to be kept, which go with the daemon.
    #[serde(skip)]
    pub fleeting: HashSet<u64>,
}

/// How many exchanges are kept of a project, of one request, and in all of their files.
const MOST: usize = 80;
const MOST_OF_ONE: usize = 12;
const LARGEST: u64 = 256 << 20;
const KEPT: &str = "exchanges.json";
/// The environments someone works in, as people call them.
const AT_WORK: [&str; 4] = ["dev", "development", "local", "localhost"];

/// Where what came back is kept, which only the user may read.
pub fn folder_of(root: &Path) -> PathBuf {
    paths::home().join("requests").join(name_of(root))
}

pub fn make(folder: &Path) -> std::io::Result<()> {
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder)
}

impl Known {
    /// Reads what is kept of a project.
    pub fn read(root: &Path) -> Self {
        let folder = folder_of(root);
        let mut known: Self = std::fs::read(folder.join(KEPT))
            .ok()
            .and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_else(|| {
                let names = environments(root);
                let at_work = names.iter().find(|name| AT_WORK.contains(&name.as_str()));
                let only = names.first().filter(|_| names.len() == 1);
                let environment = at_work.or(only).cloned();
                Self { state: Exchanges { environment, ..Exchanges::default() }, ..Self::default() }
            });
        known.state.root = root.to_owned();
        for exchange in known.state.sent.iter_mut().filter(|it| !it.outcome.is_over()) {
            exchange.outcome = Outcome::Failed { why: "Casterm started again before it was answered".into() };
        }
        known
    }

    /// What of it is written down.
    pub fn to_keep(&self) -> Self {
        let mut kept = self.clone();
        kept.state.sent.retain(|it| !self.fleeting.contains(&it.id));
        kept.details.retain(|id, _| !self.fleeting.contains(id));
        kept
    }

    pub fn write(&self) -> std::io::Result<()> {
        let folder = folder_of(&self.state.root);
        make(&folder)?;
        paths::write(&folder.join(KEPT), serde_json::to_vec(self)?)
    }

    pub fn exchange(&mut self, id: u64) -> Option<&mut Exchange> {
        self.state.sent.iter_mut().find(|exchange| exchange.id == id)
    }

    /// The last answers of a file's requests that have names.
    pub fn earlier(&self, of: &Of, file: &File) -> HashMap<String, Details> {
        let Of::File { path: own, .. } = of else { return HashMap::new() };
        let last = |request: &Request| {
            let is_its = |it: &&Exchange| {
                let is_it = matches!(&it.of, Of::File { path, key } if path == own && *key == request.key);
                is_it && matches!(it.outcome, Outcome::Answered { .. })
            };
            let last = self.state.sent.iter().rev().find(is_its)?;
            Some((request.name.clone()?, self.details.get(&last.id)?.clone()))
        };
        file.requests.iter().filter_map(last).collect()
    }

    /// Lets go of all that is over, and of what scripts took out of it.
    pub fn forget(&mut self) {
        self.state.sent.retain(|exchange| !exchange.outcome.is_over());
        self.details.retain(|id, _| self.state.sent.iter().any(|exchange| exchange.id == *id));
        self.fleeting.retain(|id| self.details.contains_key(id));
        self.kept.clear();
        self.state.kept.clear();
    }

    /// Lets go of what is too much, the oldest first, and gives the files that go with it.
    pub fn let_go(&mut self) -> Vec<PathBuf> {
        let mut gone = Vec::new();
        loop {
            let sent = &self.state.sent;
            let size: u64 =
                sent.iter().map(|it| if let Outcome::Answered { size, .. } = it.outcome { size } else { 0 }).sum();
            let newest = sent.last().map(|last| last.of.clone());
            let of_newest = sent.iter().filter(|it| Some(&it.of) == newest.as_ref()).count();
            let is_too_much = sent.len() > MOST || size > LARGEST;
            let goes = sent.iter().take(sent.len().saturating_sub(1)).position(|it| {
                it.outcome.is_over() && (is_too_much || of_newest > MOST_OF_ONE && Some(&it.of) == newest.as_ref())
            });
            let Some(at) = goes else { return gone };
            let id = self.state.sent.remove(at).id;
            self.fleeting.remove(&id);
            gone.extend(self.details.remove(&id).and_then(|details| details.body));
        }
    }
}

/// Removes the files of exchanges before a number that nothing speaks of any more, as those of a daemon that crashed.
pub fn tidy(folder: &Path, known: &HashSet<u64>, first: u64) {
    for path in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path()) {
        let id: Option<u64> = path.file_stem().and_then(|name| name.to_str()?.parse().ok());
        if id.is_some_and(|id| id < first && !known.contains(&id)) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The environments that any of a project's requests can have.
pub fn environments(root: &Path) -> Vec<String> {
    let mut folders: Vec<PathBuf> =
        casterm_http::all(root).into_keys().filter_map(|path| Some(path.parent()?.to_owned())).collect();
    folders.dedup();
    let mut names: Vec<String> =
        folders.iter().flat_map(|folder| environment::names(folder, root).unwrap_or_default()).collect();
    names.sort_unstable();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(sent: &[(&str, Outcome)]) -> Known {
        let exchange = |(at, (key, outcome)): (usize, &(&str, Outcome))| Exchange {
            id: at as u64,
            of: Of::File { path: "/p/a.http".into(), key: (*key).into() },
            method: "GET".into(),
            url: String::new(),
            environment: None,
            by_agent: false,
            agent: None,
            since: 0,
            outcome: outcome.clone(),
        };
        let mut known = Known::default();
        known.state.sent = sent.iter().enumerate().map(exchange).collect();
        let details = |id: u64| (id, Details { body: Some(id.to_string().into()), ..Details::default() });
        known.details = (0..sent.len() as u64).map(details).collect();
        known
    }

    #[test]
    fn the_oldest_answers_go_and_none_that_is_on_its_way() {
        let answered = |size| Outcome::Answered { status: 200, took: 1, size };
        let ids = |known: &Known| known.state.sent.iter().map(|it| it.id).collect::<Vec<_>>();
        let mut of_one = known(&vec![("same", answered(1)); MOST_OF_ONE + 2]);
        assert_eq!(of_one.let_go(), [PathBuf::from("0"), PathBuf::from("1")]);
        assert_eq!((ids(&of_one)[0], of_one.details.len()), (2, MOST_OF_ONE));

        let names: Vec<String> = (0..MOST + 2).map(|at| at.to_string()).collect();
        let mut sent: Vec<_> = names.iter().map(|name| (name.as_str(), answered(1))).collect();
        sent[0].1 = Outcome::Runs { status: None, size: 0 };
        let mut many = known(&sent);
        assert_eq!(many.let_go().len(), 2);
        assert_eq!(ids(&many)[..2], [0, 3]);

        let mut large = known(&[("a", answered(LARGEST)), ("b", answered(1)), ("c", answered(LARGEST + 1))]);
        large.let_go();
        assert_eq!(ids(&large), [2], "the last one stays however large it is");
        many.forget();
        assert_eq!((ids(&many), many.details.len()), (vec![0], 1));
    }
}
