//! A repository's pull requests and checks on GitHub, through the user's gh, which is signed in already.
//!
//! What shows is read with GitHub's GraphQL, which gives in one answer what gh's own commands take several for. What
//! changes something goes through gh's commands where there is one for it.

mod checks;
mod log;
mod opening;
mod pull;
mod read;

use std::fmt;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use casterm_proto::environment::program;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub use checks::{Check, CheckState, Step, Tip, words, worst};
pub use log::{LogLine, Mark, by_step};
pub use opening::Opening;
pub use pull::{
    AutoMerge, Comment, Decision, Label, List, Listed, MergeState, Method, Opinion, OpinionState, Page, Pull,
    PullState, Reviewed, Rules, Side, Thread,
};

use self::read::part;
use crate::{Destination, Repo};

/// A repository on GitHub, or on a GitHub of a company's own, with the checkout gh runs in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHub {
    pub repo: Repo,
    host: String,
    pub owner: String,
    pub name: String,
}

/// Why there is nothing from GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// There is no gh on this computer.
    Missing,
    /// Nobody is signed in to it.
    SignedOut,
    /// The repository has no remote that gh knows as GitHub.
    Elsewhere,
    /// What gh or GitHub said.
    Said(String),
}

type Result<T> = std::result::Result<T, Trouble>;

impl fmt::Display for Trouble {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.write_str(match self {
            Self::Missing => "gh, GitHub's command line tool, is not installed",
            Self::SignedOut => "gh is not signed in to GitHub",
            Self::Elsewhere => "the repository has no remote on GitHub",
            Self::Said(words) => words,
        })
    }
}

impl std::error::Error for Trouble {}

/// What is said of the changes as a whole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Comment,
    Approve,
    AskForChanges,
}

/// The lines a comment is about, by the number of the last and, where there are several, of the first one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lines {
    pub path: String,
    pub last: (Side, usize),
    pub first: Option<(Side, usize)>,
}

/// When a pull request is merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Now,
    /// As soon as what it needs for that is there.
    Ready,
    /// Now, though what it needs is not there, as an administrator may.
    Regardless,
}

/// What a pull request says of itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Words {
    pub title: String,
    pub body: String,
    pub base: String,
}

impl GitHub {
    /// The repository a checkout is of, as gh takes it from its remotes.
    pub fn of(repo: &Repo) -> Result<Self> {
        let url = run(repo, &["repo", "view", "--json", "url", "--jq", ".url"], None)?;
        let parts: Vec<&str> = url.trim().split('/').collect();
        let &[_, _, host, owner, name] = parts.as_slice() else { return Err(Trouble::Said(url)) };
        Ok(Self { repo: repo.clone(), host: host.into(), owner: owner.into(), name: name.into() })
    }

    /// Whether another checkout is of the same repository.
    pub fn is_same(&self, other: &Self) -> bool {
        (&self.host, &self.owner, &self.name) == (&other.host, &other.owner, &other.name)
    }

    fn gh(&self, arguments: &[&str], input: Option<&str>) -> Result<String> {
        run(&self.repo, arguments, input)
    }

    /// Asks with a query, which may use `$owner` and `$name` besides its `variables`.
    fn ask<T: DeserializeOwned>(&self, query: &str, mut variables: Value) -> Result<T> {
        variables["owner"] = json!(self.owner);
        variables["name"] = json!(self.name);
        self.post(query, &variables)
    }

    fn post<T: DeserializeOwned>(&self, query: &str, variables: &Value) -> Result<T> {
        let asked = json!({ "query": query, "variables": variables }).to_string();
        let answer = self.gh(&["api", "graphql", "--hostname", &self.host, "--input", "-"], Some(&asked))?;
        part(&serde_json::from_str::<Value>(&answer).unwrap_or_default()["data"])
    }

    /// Has GitHub change something, given as a mutation's name, the type of what it takes, and that.
    fn change(&self, name: &str, takes: &str, input: &Value, gives: &str) -> Result<Value> {
        let query = format!("mutation($input: {takes}!) {{ {name}(input: $input) {{ {gives} }} }}");
        self.post::<Value>(&query, &json!({ "input": input })).map(|mut answer| answer[name].take())
    }

    /// Says something about a pull request as a whole.
    pub fn comment(&self, pull: &str, body: &str) -> Result<()> {
        let input = json!({ "subjectId": pull, "body": body });
        self.change("addComment", "AddCommentInput", &input, "clientMutationId").map(drop)
    }

    /// Says something about lines of the changes: at once, or in the review that the user has begun or begins with it,
    /// which GitHub keeps until it is sent.
    pub fn comment_on(&self, pull: &Pull, lines: &Lines, body: &str, in_review: bool) -> Result<()> {
        let mut thread = json!({ "path": lines.path, "line": lines.last.1, "side": lines.last.0, "body": body });
        if let Some((side, line)) = lines.first {
            thread["startSide"] = json!(side);
            thread["startLine"] = json!(line);
        }
        if in_review || pull.begun().is_some() {
            thread["pullRequestId"] = json!(pull.id);
            let takes = "AddPullRequestReviewThreadInput";
            let added = self.change("addPullRequestReviewThread", takes, &thread, "thread { id }")?;
            // It says so by leaving the thread out.
            return match added["thread"].is_null() {
                true => Err(Trouble::Said(format!("GitHub takes no comment on these lines of {}", lines.path))),
                false => Ok(()),
            };
        }
        let input =
            json!({ "pullRequestId": pull.id, "commitOID": pull.commit, "event": "COMMENT", "threads": [thread] });
        self.change("addPullRequestReview", "AddPullRequestReviewInput", &input, "clientMutationId").map(drop)
    }

    /// Sends a review, with what the user has said about lines since they began it.
    pub fn review(&self, pull: &Pull, verdict: Verdict, body: &str) -> Result<()> {
        let event = match verdict {
            Verdict::Comment => "COMMENT",
            Verdict::Approve => "APPROVE",
            Verdict::AskForChanges => "REQUEST_CHANGES",
        };
        let (name, takes, input) = match pull.begun() {
            Some(review) => {
                let input = json!({ "pullRequestReviewId": review, "event": event, "body": body });
                ("submitPullRequestReview", "SubmitPullRequestReviewInput", input)
            }
            None => {
                // Of what the user has read, and not of what came since.
                let input = json!({ "pullRequestId": pull.id, "commitOID": pull.commit, "event": event, "body": body });
                ("addPullRequestReview", "AddPullRequestReviewInput", input)
            }
        };
        self.change(name, takes, &input, "clientMutationId").map(drop)
    }

    /// Answers in a conversation about lines: at once, or in the review the user has begun.
    pub fn reply(&self, pull: &Pull, thread: &str, body: &str) -> Result<()> {
        let mut input = json!({ "pullRequestReviewThreadId": thread, "body": body });
        if let Some(review) = pull.begun() {
            input["pullRequestReviewId"] = json!(review);
        }
        let takes = "AddPullRequestReviewThreadReplyInput";
        self.change("addPullRequestReviewThreadReply", takes, &input, "clientMutationId").map(drop)
    }

    /// Resolves a conversation about lines, or opens it again.
    pub fn resolve(&self, thread: &str, is_resolved: bool) -> Result<()> {
        let (name, takes) = match is_resolved {
            true => ("resolveReviewThread", "ResolveReviewThreadInput"),
            false => ("unresolveReviewThread", "UnresolveReviewThreadInput"),
        };
        self.change(name, takes, &json!({ "threadId": thread }), "clientMutationId").map(drop)
    }

    /// Takes back something about lines that is not sent yet.
    pub fn take_back(&self, comment: &str) -> Result<()> {
        let takes = "DeletePullRequestReviewCommentInput";
        self.change("deletePullRequestReviewComment", takes, &json!({ "id": comment }), "clientMutationId").map(drop)
    }

    /// Merges a pull request as it is at `commit`, so that nothing goes in which came since the user looked.
    pub fn merge(&self, number: u64, commit: &str, method: Method, when: When) -> Result<()> {
        let method = match method {
            Method::Merge => "--merge",
            Method::Squash => "--squash",
            Method::Rebase => "--rebase",
        };
        let number = number.to_string();
        let mut arguments = vec!["pr", "merge", &number, method, "--match-head-commit", commit];
        match when {
            When::Now => {}
            When::Ready => arguments.push("--auto"),
            When::Regardless => arguments.push("--admin"),
        }
        self.gh(&arguments, None).map(drop)
    }

    /// Has a pull request wait for the user again, rather than be merged once it is ready.
    pub fn stop_auto_merge(&self, number: u64) -> Result<()> {
        self.on("merge", number, &["--disable-auto"])
    }

    /// Runs one of gh's commands for a pull request.
    fn on(&self, command: &str, number: u64, arguments: &[&str]) -> Result<()> {
        let number = number.to_string();
        self.gh(&[&["pr", command, &number], arguments].concat(), None).map(drop)
    }

    /// Says that a draft is ready for others to look at.
    pub fn leave_draft(&self, number: u64) -> Result<()> {
        self.on("ready", number, &[])
    }

    /// Brings what the base got since into the branch.
    pub fn update_branch(&self, number: u64) -> Result<()> {
        self.on("update-branch", number, &[])
    }

    pub fn close(&self, number: u64) -> Result<()> {
        self.on("close", number, &[])
    }

    pub fn reopen(&self, number: u64) -> Result<()> {
        self.on("reopen", number, &[])
    }

    /// Asks people or teams to look at a pull request, by their names with commas between.
    pub fn ask_for_review(&self, number: u64, of: &str) -> Result<()> {
        let of: String = of.split_whitespace().collect();
        self.on("edit", number, &["--add-reviewer", &of])
    }

    /// Has the checkout be on a pull request's branch, also where that is another repository's.
    pub fn check_out(&self, number: u64) -> Result<()> {
        self.on("checkout", number, &[])
    }

    /// The checkout that is on a pull request's branch: this one, or another worktree of the repository.
    pub fn checkout_of(&self, pull: &Pull) -> Option<PathBuf> {
        let of = format!("refs/heads/{}", pull.head);
        let folder = self.repo.run(&["for-each-ref", "--format=%(worktreepath)", &of]).ok()?;
        let folder = folder.lines().next().filter(|folder| !folder.is_empty())?;
        Some(PathBuf::from(folder))
    }

    /// Checks a pull request's branch out in a worktree of its own, or finds the one that has it.
    pub fn check_out_beside(&self, pull: &Pull) -> Result<PathBuf> {
        if let Some(there) = self.checkout_of(pull) {
            return Ok(there);
        }
        let said = |error: anyhow::Error| Trouble::Said(format!("{error:#}"));
        let folder = crate::worktree_folder(&self.repo.root, &pull.head).map_err(said)?;
        let there = folder.to_string_lossy();
        self.repo.run(&["worktree", "add", "--detach", &there]).map_err(said)?;
        let beside = Self { repo: Repo { root: folder.clone() }, ..self.clone() };
        beside.check_out(pull.number).inspect_err(|_| {
            let _ = self.repo.run(&["worktree", "remove", "--force", &there]);
        })?;
        Ok(folder)
    }

    /// Opens a pull request from the checkout's branch, which is pushed first as far as GitHub does not have it, and
    /// answers with its number.
    pub fn open(&self, branch: &str, words: &Words, draft: bool) -> Result<u64> {
        let to = self.repo.destination(branch);
        if self.repo.ahead_of(&to) != Some(0) {
            self.repo.push(false).map_err(|error| Trouble::Said(format!("{error:#}")))?;
        }
        let head = self.head(&to);
        let Words { title, body, base } = words;
        let mut arguments = vec!["pr", "create", "--head", &head, "--base", base, "--title", title, "--body-file", "-"];
        if draft {
            arguments.push("--draft");
        }
        let said = self.gh(&arguments, Some(body))?;
        let number = said.split_whitespace().rev().find_map(|word| number_in(word, &self.host));
        number.ok_or_else(|| Trouble::Said(format!("gh says no number: {}", said.trim())))
    }

    /// A branch by the name this repository has for it: one of another repository's comes with whose it is.
    fn head(&self, at: &Destination) -> String {
        let remotes = crate::remotes(&self.repo.root);
        let url = remotes.iter().find(|(name, _)| *name == at.remote).map(|(_, url)| url.trim_end_matches('/'));
        let owner = url.and_then(|url| url.rsplit(['/', ':']).nth(1));
        match owner.filter(|owner| !owner.eq_ignore_ascii_case(&self.owner)) {
            Some(owner) => format!("{owner}:{}", at.branch),
            None => at.branch.clone(),
        }
    }

    pub fn reword(&self, number: u64, words: &Words) -> Result<()> {
        let (number, Words { title, body, base }) = (number.to_string(), words);
        let arguments = ["pr", "edit", &number, "--title", title, "--base", base, "--body-file", "-"];
        self.gh(&arguments, Some(body)).map(drop)
    }

    /// What a pull request changes, as a diff.
    pub fn diff(&self, pull: &Pull) -> Result<String> {
        let diff = self.gh(&["pr", "diff", &pull.number.to_string(), "--color=never"], None);
        // GitHub gives none that is very large, which git does where the commits are here.
        let from_here = |why| {
            let between = format!("{}...{}", pull.base_commit, pull.commit);
            self.repo.run(&["diff", "--no-ext-diff", "--no-textconv", &between]).map_err(|_| why)
        };
        diff.or_else(|why| if why.to_string().contains("exceeded the maximum") { from_here(why) } else { Err(why) })
    }
}

/// The number in the address of a pull request.
fn number_in(address: &str, host: &str) -> Option<u64> {
    let path = address.strip_prefix("https://").or(address.strip_prefix("http://"))?.strip_prefix(host)?;
    let mut parts = path.trim_start_matches('/').split('/').skip(2);
    (parts.next()? == "pull").then(|| parts.next()?.split(['#', '?']).next()?.parse().ok())?
}

/// The pull request an address is of, if that is one of the repository that a folder is in.
pub fn pull_at(address: &str, folder: &Path) -> Option<u64> {
    let (host, path) = address.strip_prefix("https://")?.split_once('/')?;
    let number = number_in(address, host)?;
    let (owner, rest) = path.split_once('/')?;
    let (name, _) = rest.split_once('/')?;
    remote(folder, owner, name).map(|_| number)
}

/// The remote of a folder's repository that is another one, by the name it has there. Its address may go through an alias
/// for the host, so only the end of it counts.
fn remote(folder: &Path, owner: &str, name: &str) -> Option<String> {
    let of = format!("{owner}/{name}").to_lowercase();
    let is_that = |url: &str| {
        let url = url.trim_end_matches('/').to_lowercase();
        let before = url.strip_suffix(".git").unwrap_or(&url).strip_suffix(&of);
        before.is_some_and(|before| before.ends_with(['/', ':']))
    };
    crate::remotes(folder).into_iter().find(|(_, url)| is_that(url)).map(|(remote, _)| remote)
}

fn run(repo: &Repo, arguments: &[&str], input: Option<&str>) -> Result<String> {
    let said = |error: std::io::Error| Trouble::Said(format!("gh does not run: {error}"));
    let mut child = program("gh")
        .args(arguments)
        .current_dir(&repo.root)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("GH_FORCE_TTY")
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| if error.kind() == ErrorKind::NotFound { Trouble::Missing } else { said(error) })?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        // One that ended before it read everything says why itself.
        let _ = stdin.write_all(input.as_bytes());
    }
    let output = child.wait_with_output().map_err(said)?;
    let (out, error) = (String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    if output.status.success() || has_data(&out) {
        return Ok(out.into_owned());
    }
    Err(trouble(output.status.code(), &error))
}

/// Whether an answer has what was asked for, though something in it could not be given, such as checks that a token may
/// not read.
fn has_data(answer: &str) -> bool {
    let answer = serde_json::from_str::<Value>(answer).unwrap_or_default();
    answer["data"]["repository"].is_object()
}

/// What gh means by how it ended and what it wrote.
fn trouble(code: Option<i32>, error: &str) -> Trouble {
    // What stands in for gh, as a version manager's does, may say itself that there is none.
    if code == Some(127) {
        return Trouble::Missing;
    }
    if error.contains("no git remotes found") || error.contains("none of the git remotes") {
        return Trouble::Elsewhere;
    }
    if code == Some(4) || error.contains("HTTP 401") {
        return Trouble::SignedOut;
    }
    let error = error.trim();
    let words = error.strip_prefix("gh: ").or(error.strip_prefix("GraphQL: ")).unwrap_or(error);
    Trouble::Said(if words.is_empty() { "gh ended without a word".into() } else { words.into() })
}

#[cfg(test)]
mod tests {
    use super::{GitHub, Trouble, number_in, pull_at, trouble};
    use crate::Destination;
    use crate::diff::tests::repository;

    #[test]
    fn gh_is_told_apart_by_how_it_fails() {
        assert_eq!(trouble(Some(127), "git-idm: gh not found in PATH"), Trouble::Missing);
        assert_eq!(trouble(Some(4), "To get started with GitHub CLI, please run:  gh auth login"), Trouble::SignedOut);
        assert_eq!(trouble(Some(1), "no git remotes found\n"), Trouble::Elsewhere);
        let unknown = "none of the git remotes configured for this repository point to a known GitHub host. To tell gh \
                       about a new GitHub host, please use `gh auth login`";
        assert_eq!(trouble(Some(1), unknown), Trouble::Elsewhere);
        let gone = "GraphQL: Could not resolve to a Repository with the name 'a/b'. (repository)\n";
        assert_eq!(
            trouble(Some(1), gone).to_string(),
            "Could not resolve to a Repository with the name 'a/b'. (repository)"
        );
    }

    #[test]
    fn a_pull_request_is_known_by_its_address() {
        assert_eq!(number_in("https://github.com/a/b/pull/12", "github.com"), Some(12));
        assert_eq!(number_in("https://github.com/a/b/pull/12/files#r1", "github.com"), Some(12));
        assert_eq!(number_in("https://github.com/a/b/issues/12", "github.com"), None);

        let (folder, repo) = repository();
        let at = |address: &str| pull_at(address, folder.path());
        assert_eq!(at("https://github.com/Todor/shop/pull/7"), None);
        repo.run(&["remote", "add", "origin", "git@github-personal:todor/shop.git"]).unwrap();
        assert_eq!(at("https://github.com/Todor/shop/pull/7"), Some(7));
        assert_eq!(at("https://github.com/todor/other/pull/7"), None);
        assert_eq!(at("https://github.com/or/shop/pull/7"), None);
        assert_eq!(at("https://github.com/todor/shop"), None);
    }

    #[test]
    fn a_branch_of_a_fork_comes_with_whose_it_is() {
        let (_folder, repo) = repository();
        repo.run(&["remote", "add", "up", "https://github.com/shop/shop.git"]).unwrap();
        repo.run(&["remote", "add", "origin", "git@github.com:todor/shop.git"]).unwrap();
        let github =
            GitHub { repo: repo.clone(), host: "github.com".into(), owner: "shop".into(), name: "shop".into() };
        let head = |remote: &str| {
            let branch = repo.destination("fix");
            github.head(&Destination { remote: remote.into(), ..branch })
        };
        assert_eq!([head("up"), head("origin")], ["fix", "todor:fix"]);
    }
}
