//! Pull requests, in a list and on a page of their own. The queries call each field by the name it has here.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::checks::{self, Check, CheckState, Tip, contexts, rollup};
use super::read::{list, login, login_if_any, nodes, part, time, time_if_any};
use super::{GitHub, Result, Trouble};

/// A pull request in a list.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Listed {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: PullState,
    pub draft: bool,
    #[serde(deserialize_with = "login")]
    pub author: String,
    pub head: String,
    /// The last commit of its branch.
    pub commit: String,
    pub base: String,
    /// Whether its branch is another repository's.
    pub fork: bool,
    #[serde(deserialize_with = "time")]
    pub updated: u64,
    /// Whether it is the user's own.
    pub own: bool,
    pub comments: Option<usize>,
    /// What became of all its checks.
    #[serde(deserialize_with = "rollup")]
    pub checks: Option<CheckState>,
    #[serde(deserialize_with = "nodes")]
    opinions: Vec<Opinion>,
}

impl Listed {
    /// What those who looked at it say in all: one that wants changes outweighs any that would take it.
    pub fn opinion(&self) -> Option<OpinionState> {
        let of = |state| self.opinions.iter().any(|it| it.state == state).then_some(state);
        of(OpinionState::ChangesRequested).or_else(|| of(OpinionState::Approved))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PullState {
    Open,
    Closed,
    Merged,
}

/// What someone last thought of a pull request.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Opinion {
    #[serde(deserialize_with = "login")]
    pub author: String,
    pub state: OpinionState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum OpinionState {
    Pending,
    Commented,
    Approved,
    ChangesRequested,
    Dismissed,
}

/// The pull requests of a repository.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub pulls: Vec<Listed>,
    /// How many there are, of which `pulls` has the last that changed.
    pub total: usize,
    /// Those the user is asked to look at.
    pub asked: Vec<u64>,
    /// The one of the branch that was asked for.
    pub of_branch: Option<Listed>,
    /// Where that branch is at GitHub, with the checks of it.
    pub tip: Option<Tip>,
    pub rules: Rules,
}

/// What a repository allows.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Rules {
    permission: Option<String>,
    merge: bool,
    squash: bool,
    rebase: bool,
    /// How the user merged here the last time.
    method: Method,
    default_branch: Option<Named>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
struct Named {
    name: String,
}

impl Rules {
    pub fn may_merge(&self) -> bool {
        self.permission.as_deref().is_some_and(|may| matches!(may, "ADMIN" | "MAINTAIN" | "WRITE"))
    }

    /// The branch that others go into; none before the first commit.
    pub fn default_branch(&self) -> Option<&str> {
        self.default_branch.as_ref().map(|branch| branch.name.as_str())
    }

    /// The ways to merge there are, the one the user took last before the others.
    pub fn methods(&self) -> Vec<Method> {
        let all = [(Method::Merge, self.merge), (Method::Squash, self.squash), (Method::Rebase, self.rebase)];
        let mut methods: Vec<Method> = all.into_iter().filter(|(_, is)| *is).map(|(method, _)| method).collect();
        methods.sort_by_key(|method| *method != self.method);
        methods
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Method {
    #[default]
    Merge,
    Squash,
    Rebase,
}

/// All that a pull request's page shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub pull: Pull,
    pub rules: Rules,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Pull {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub state: PullState,
    pub draft: bool,
    pub url: String,
    #[serde(deserialize_with = "login")]
    pub author: String,
    #[serde(deserialize_with = "time")]
    pub created: u64,
    /// When it was merged or closed.
    #[serde(deserialize_with = "time_if_any")]
    pub ended: Option<u64>,
    #[serde(deserialize_with = "login_if_any")]
    pub merged_by: Option<String>,
    pub head: String,
    /// The commit its branch is at.
    pub commit: String,
    pub base: String,
    pub base_commit: String,
    pub fork: bool,
    pub added: usize,
    pub removed: usize,
    pub files: usize,
    pub own: bool,
    #[serde(deserialize_with = "nodes")]
    pub labels: Vec<Label>,

    pub merging: MergeState,
    /// Whether it waits in the merge queue, and whether its base has one.
    pub queued: bool,
    pub has_queue: bool,
    pub auto: Option<AutoMerge>,
    pub may_reword: bool,
    pub may_close: bool,
    pub may_reopen: bool,
    pub may_wait: bool,
    pub may_stop_waiting: bool,
    pub may_update: bool,
    pub may_override: bool,

    pub decision: Option<Decision>,
    /// Those who are asked to look at it.
    #[serde(deserialize_with = "nodes")]
    reviewers: Vec<Reviewer>,
    #[serde(deserialize_with = "nodes")]
    pub opinions: Vec<Opinion>,
    #[serde(deserialize_with = "nodes")]
    begun: Vec<Begun>,
    #[serde(deserialize_with = "nodes")]
    pub comments: Vec<Comment>,
    #[serde(deserialize_with = "nodes")]
    pub reviews: Vec<Reviewed>,
    #[serde(deserialize_with = "nodes")]
    pub threads: Vec<Thread>,
    #[serde(deserialize_with = "contexts")]
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Reviewer {
    of: Option<Asked>,
}

/// A person, or a team by its name.
#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Asked {
    login: Option<String>,
    name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Begun {
    id: String,
}

impl Pull {
    /// Whether the user has begun a review and not sent it.
    pub fn has_begun(&self) -> bool {
        !self.begun.is_empty()
    }

    pub(super) fn begun(&self) -> Option<&str> {
        self.begun.first().map(|review| review.id.as_str())
    }

    /// The names of those who are asked to look at it.
    pub fn reviewers(&self) -> impl Iterator<Item = &str> {
        let asked = self.reviewers.iter().filter_map(|reviewer| reviewer.of.as_ref());
        asked.filter_map(|asked| asked.login.as_deref().or(asked.name.as_deref()))
    }

    /// How many comments on lines the user has written and not sent.
    pub fn unsent(&self) -> usize {
        self.threads.iter().flat_map(|thread| &thread.comments).filter(|comment| comment.is_unsent()).count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    pub name: String,
    /// Its color, as six hexadecimal digits.
    pub color: String,
}

/// What stands between a pull request and its base.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum MergeState {
    Clean,
    HasHooks,
    /// Checks that need not pass did not, or run.
    Unstable,
    /// What the repository asks for is not there yet.
    Blocked,
    /// The base has moved on, and has to be in the branch.
    Behind,
    /// It conflicts with its base.
    Dirty,
    Draft,
    /// GitHub has not worked it out yet.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AutoMerge {
    pub method: Method,
    #[serde(deserialize_with = "login")]
    pub by: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Decision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

/// Something that was said, about a pull request as a whole or in a thread about its lines.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Comment {
    pub id: String,
    #[serde(deserialize_with = "login")]
    pub author: String,
    pub body: String,
    #[serde(deserialize_with = "time")]
    pub created: u64,
    /// The lines it is about, as they were, for one in a thread.
    #[serde(default)]
    pub hunk: String,
    #[serde(default)]
    state: Option<String>,
}

impl Comment {
    /// Whether only the user sees it, as it is in a review they have not sent.
    pub fn is_unsent(&self) -> bool {
        self.state.as_deref() == Some("PENDING")
    }
}

/// A review with what it says as a whole.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Reviewed {
    pub id: String,
    #[serde(deserialize_with = "login")]
    pub author: String,
    pub body: String,
    pub state: OpinionState,
    /// When it was sent.
    #[serde(deserialize_with = "time_if_any")]
    pub sent: Option<u64>,
}

/// A conversation about some lines.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Thread {
    pub id: String,
    pub resolved: bool,
    /// Whether the lines are others by now.
    pub outdated: bool,
    pub path: String,
    /// The last line it is about; none where that is gone, or where it is about the file.
    pub line: Option<usize>,
    /// The line it was about when it began.
    pub first_line: Option<usize>,
    pub side: Side,
    pub may_reply: bool,
    pub may_resolve: bool,
    pub may_reopen: bool,
    #[serde(deserialize_with = "nodes")]
    pub comments: Vec<Comment>,
}

/// The file before a pull request, or with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Side {
    Left,
    Right,
}

const LISTED: &str = "number url title state draft: isDraft author { login } head: headRefName commit: headRefOid \
    base: baseRefName fork: isCrossRepository updated: updatedAt own: viewerDidAuthor comments: totalCommentsCount \
    checks: statusCheckRollup { state } \
    opinions: latestOpinionatedReviews(first: 20) { nodes { state author { login } } }";

const RULES: &str = "permission: viewerPermission merge: mergeCommitAllowed squash: squashMergeAllowed \
    rebase: rebaseMergeAllowed method: viewerDefaultMergeMethod default_branch: defaultBranchRef { name }";

const PULL: &str = "id number title body state draft: isDraft url author { login } created: createdAt ended: closedAt \
    merged_by: mergedBy { login } head: headRefName commit: headRefOid base: baseRefName base_commit: baseRefOid \
    fork: isCrossRepository added: additions removed: deletions files: changedFiles own: viewerDidAuthor \
    labels(first: 20) { nodes { name color } } \
    merging: mergeStateStatus queued: isInMergeQueue has_queue: isMergeQueueEnabled \
    auto: autoMergeRequest { method: mergeMethod by: enabledBy { login } } \
    may_reword: viewerCanUpdate may_close: viewerCanClose may_reopen: viewerCanReopen \
    may_wait: viewerCanEnableAutoMerge may_stop_waiting: viewerCanDisableAutoMerge may_update: viewerCanUpdateBranch \
    may_override: viewerCanMergeAsAdmin decision: reviewDecision \
    reviewers: reviewRequests(first: 20) { nodes { of: requestedReviewer { ... on User { login } ... on Bot { login } \
        ... on Mannequin { login } ... on Team { name } } } } \
    opinions: latestOpinionatedReviews(first: 20) { nodes { state author { login } } } \
    begun: reviews(states: PENDING, first: 1) { nodes { id } } \
    comments(last: 100) { nodes { id author { login } body created: createdAt } } \
    reviews(last: 100) { nodes { id author { login } body state sent: submittedAt } } \
    threads: reviewThreads(last: 100) { nodes { id resolved: isResolved outdated: isOutdated path line \
        first_line: originalLine side: diffSide may_reply: viewerCanReply may_resolve: viewerCanResolve \
        may_reopen: viewerCanUnresolve \
        comments(first: 100) { nodes { id author { login } body created: createdAt hunk: diffHunk state } } } }";

/// The one of a branch's pull requests that counts, of which the last that was made comes first: the one that is open, or
/// else the last.
fn own_of(mut pulls: Vec<Listed>) -> Option<Listed> {
    // Someone else's repository may have a branch of the same name.
    pulls.retain(|pull| !pull.fork || pull.own);
    let open = pulls.iter().position(|pull| pull.state == PullState::Open);
    (!pulls.is_empty()).then(|| pulls.swap_remove(open.unwrap_or(0)))
}

impl GitHub {
    /// The open pull requests, or those that are not any more, the last that changed first, with what there is of a
    /// branch.
    pub fn list(&self, branch: Option<&str>, closed: bool) -> Result<List> {
        let states = if closed { "[CLOSED, MERGED]" } else { "OPEN" };
        let tip = checks::tip_fields();
        let query = format!(
            "query($owner: String!, $name: String!, $branch: String!, $ref: String!, $on_branch: Boolean!, \
             $asked: String!) {{ \
             asked: search(query: $asked, type: ISSUE, first: 50) {{ nodes {{ ... on PullRequest {{ number }} }} }} \
             repository(owner: $owner, name: $name) {{ {RULES} \
             pulls: pullRequests(states: {states}, first: 100, orderBy: {{ field: UPDATED_AT, direction: DESC }}) \
             {{ total: totalCount nodes {{ {LISTED} }} }} \
             of_branch: pullRequests(headRefName: $branch, first: 10, orderBy: {{ field: CREATED_AT, direction: DESC }}) \
             @include(if: $on_branch) {{ nodes {{ {LISTED} }} }} \
             tip: ref(qualifiedName: $ref) @include(if: $on_branch) {{ target {{ ... on Commit {{ {tip} }} }} }} }} }}"
        );
        let name = branch.unwrap_or_default();
        let variables = json!({
            "branch": name,
            "ref": format!("refs/heads/{name}"),
            "on_branch": branch.is_some(),
            "asked": format!("{} is:open review-requested:@me", self.scope()),
        });
        let answer: Value = self.ask(&query, variables)?;
        let repository = &answer["repository"];
        let numbers = list::<Value>(&answer["asked"])?;
        Ok(List {
            pulls: list(&repository["pulls"])?,
            total: repository["pulls"]["total"].as_u64().unwrap_or_default() as usize,
            asked: numbers.iter().filter_map(|pull| pull["number"].as_u64()).collect(),
            of_branch: own_of(list(&repository["of_branch"])?),
            tip: part(&repository["tip"]["target"])?,
            rules: part(repository)?,
        })
    }

    /// The pull request of each of some branches that has one, in one question.
    pub fn of_branches(&self, branches: &[String]) -> Result<HashMap<String, Listed>> {
        let names = (0..branches.len()).map(|at| format!(", $b{at}: String!")).collect::<String>();
        let each = (0..branches.len()).map(|at| {
            format!(
                "b{at}: pullRequests(headRefName: $b{at}, first: 10, orderBy: {{ field: CREATED_AT, direction: DESC }}) \
                 {{ nodes {{ {LISTED} }} }} "
            )
        });
        let query = format!(
            "query($owner: String!, $name: String!{names}) {{ repository(owner: $owner, name: $name) {{ {} }} }}",
            each.collect::<String>()
        );
        let variables = branches.iter().enumerate().map(|(at, branch)| (format!("b{at}"), json!(branch)));
        let answer: Value = self.ask(&query, Value::Object(variables.collect()))?;
        let of = |(at, branch): (usize, &String)| {
            let pull = own_of(list(&answer["repository"][format!("b{at}")]).ok()?)?;
            Some((branch.clone(), pull))
        };
        Ok(branches.iter().enumerate().filter_map(of).collect())
    }

    /// The pull requests, open or not, that have some words, or are what GitHub's own search takes them for.
    pub fn find(&self, words: &str) -> Result<Vec<Listed>> {
        let query = format!(
            "query($words: String!) {{ found: search(query: $words, type: ISSUE, first: 50) {{ nodes {{ \
             ... on PullRequest {{ {LISTED} }} }} }} }}"
        );
        let answer: Value = self.post(&query, &json!({ "words": format!("{} {words}", self.scope()) }))?;
        list(&answer["found"])
    }

    /// What a search of this repository's pull requests begins with.
    fn scope(&self) -> String {
        format!("repo:{}/{} is:pr", self.owner, self.name)
    }

    /// Where a branch is at GitHub, with its checks; nothing where it is not there.
    pub fn tip(&self, branch: &str) -> Result<Option<Tip>> {
        let tip = checks::tip_fields();
        let query = format!(
            "query($owner: String!, $name: String!, $ref: String!) {{ repository(owner: $owner, name: $name) {{ \
             tip: ref(qualifiedName: $ref) {{ target {{ ... on Commit {{ {tip} }} }} }} }} }}"
        );
        let answer: Value = self.ask(&query, json!({ "ref": format!("refs/heads/{branch}") }))?;
        part(&answer["repository"]["tip"]["target"])
    }

    pub fn page(&self, number: u64) -> Result<Page> {
        let checks = checks::fields(true);
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{ repository(owner: $owner, name: $name) {{ {RULES} \
             pull: pullRequest(number: $number) {{ {PULL} checks: {checks} }} }} }}"
        );
        let answer: Value = self.ask(&query, json!({ "number": number }))?;
        let repository = &answer["repository"];
        if repository["pull"].is_null() {
            return Err(Trouble::Said(format!("There is no pull request #{number}")));
        }
        Ok(Page { pull: part(&repository["pull"])?, rules: part(repository)? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(number: u64, state: &str, fork: bool, own: bool) -> Listed {
        let time = "2026-12-31T03:00:00Z";
        serde_json::from_value(json!({
            "number": number, "url": format!("https://github.com/ana/shop/pull/{number}"), "title": "Tides",
            "state": state, "draft": false, "author": { "login": "ana" }, "head": "tides", "commit": "a",
            "base": "main", "fork": fork, "updated": time, "own": own, "comments": 0,
            "checks": { "state": "SUCCESS" }, "opinions": { "nodes": [] },
        }))
        .unwrap()
    }

    #[test]
    fn a_branch_stands_for_the_pull_request_that_is_open_or_else_for_its_last_one() {
        let number = |pulls: Vec<Listed>| own_of(pulls).map(|pull| pull.number);
        let (merged, closed) = (pull(9, "MERGED", false, false), pull(8, "CLOSED", false, false));
        assert_eq!(number(vec![merged.clone(), closed.clone()]), Some(9));
        assert_eq!(number(vec![merged, closed, pull(4, "OPEN", false, false)]), Some(4));
        // Of a branch with the same name in somebody else's repository nothing is known here.
        assert_eq!(number(vec![pull(7, "OPEN", true, false)]), None);
        assert_eq!(number(vec![pull(7, "OPEN", true, true)]), Some(7));
        assert_eq!(number(Vec::new()), None);
    }
}
