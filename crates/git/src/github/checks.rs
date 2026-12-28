//! What is checked of a commit: the jobs of GitHub Actions, and what other services say of it.

use std::cmp::Reverse;
use std::collections::HashSet;

use serde::{Deserialize, Deserializer};
use serde_json::json;

use super::read::{list, nodes, time, time_if_any};
use super::{GitHub, Result, Trouble};

/// What became of a check, the most urgent last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CheckState {
    /// It was not needed, or has no opinion.
    Skipped,
    Passed,
    Waits,
    Runs,
    /// It ended before it was done.
    Cancelled,
    Failed,
}

impl CheckState {
    /// By the names GitHub has for how far a check is and how it ended, or for the state another service gives.
    fn of(status: &str, conclusion: Option<&str>) -> Self {
        match (status, conclusion) {
            ("COMPLETED", Some(conclusion)) => Self::of(conclusion, None),
            ("SUCCESS", _) => Self::Passed,
            ("NEUTRAL" | "SKIPPED", _) => Self::Skipped,
            ("CANCELLED" | "STALE", _) => Self::Cancelled,
            ("IN_PROGRESS", _) => Self::Runs,
            ("QUEUED" | "WAITING" | "REQUESTED" | "PENDING" | "EXPECTED", _) => Self::Waits,
            _ => Self::Failed,
        }
    }

    pub fn is_over(self) -> bool {
        !matches!(self, Self::Waits | Self::Runs)
    }

    /// Whether a commit is not as it should be because of it.
    pub fn is_bad(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub name: String,
    /// The workflow it is a job of, or else the service it is from.
    pub of: Option<String>,
    pub state: CheckState,
    /// Whether a pull request cannot be merged without it.
    pub needed: bool,
    pub started: Option<u64>,
    pub ended: Option<u64>,
    pub url: Option<String>,
    /// Its number in GitHub Actions, if it is a job there.
    pub job: Option<u64>,
    /// What it says in a line, and at length as Markdown.
    pub title: Option<String>,
    pub summary: Option<String>,
}

/// One of the steps of a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub state: CheckState,
    pub started: Option<u64>,
    pub ended: Option<u64>,
}

/// Where a branch is at GitHub.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Tip {
    pub commit: String,
    pub headline: String,
    #[serde(deserialize_with = "time")]
    pub pushed: u64,
    #[serde(deserialize_with = "contexts")]
    pub checks: Vec<Check>,
}

/// The checks of a commit. Only for one of a pull request is it known which are needed.
pub(super) fn fields(of_pull: bool) -> String {
    let needed = if of_pull { "needed: isRequired(pullRequestNumber: $number)" } else { "" };
    format!(
        "statusCheckRollup {{ contexts(first: 100) {{ nodes {{ \
         ... on CheckRun {{ id name status conclusion started: startedAt ended: completedAt url: detailsUrl \
         job: databaseId title summary {needed} \
         suite: checkSuite {{ app {{ name }} run: workflowRun {{ event workflow {{ name }} }} }} }} \
         ... on StatusContext {{ id name: context state created: createdAt url: targetUrl \
         title: description {needed} }} }} }} }}"
    )
}

pub(super) fn tip_fields() -> String {
    format!("commit: oid headline: messageHeadline pushed: committedDate checks: {}", fields(false))
}

/// The state of all checks of a commit together.
pub(super) fn rollup<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Option<CheckState>, D::Error> {
    #[derive(Deserialize)]
    struct Rollup {
        state: String,
    }
    let rollup = Option::<Rollup>::deserialize(from)?;
    Ok(rollup.map(|rollup| match CheckState::of(&rollup.state, None) {
        // It says of none whether it runs or waits.
        CheckState::Waits => CheckState::Runs,
        state => state,
    }))
}

/// The checks of a commit, the most urgent first, and of one that ran several times the last.
pub(super) fn contexts<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<Vec<Check>, D::Error> {
    #[derive(Deserialize)]
    struct Rollup {
        #[serde(deserialize_with = "nodes")]
        contexts: Vec<Context>,
    }
    #[derive(Deserialize)]
    struct Context {
        id: String,
        name: String,
        /// Of a check how far it is and how it ended, and of what another service says only a state.
        status: Option<String>,
        conclusion: Option<String>,
        state: Option<String>,
        #[serde(default, deserialize_with = "time_if_any")]
        started: Option<u64>,
        #[serde(default, deserialize_with = "time_if_any")]
        ended: Option<u64>,
        #[serde(default, deserialize_with = "time_if_any")]
        created: Option<u64>,
        url: Option<String>,
        job: Option<u64>,
        title: Option<String>,
        summary: Option<String>,
        #[serde(default)]
        needed: bool,
        suite: Option<Suite>,
    }
    #[derive(Deserialize)]
    struct Suite {
        app: Option<Named>,
        run: Option<Run>,
    }
    #[derive(Deserialize)]
    struct Named {
        name: String,
    }
    #[derive(Deserialize)]
    struct Run {
        event: String,
        workflow: Named,
    }
    let mut contexts = Option::<Rollup>::deserialize(from)?.map(|rollup| rollup.contexts).unwrap_or_default();
    contexts.sort_by_key(|context| Reverse(context.started.or(context.created)));
    let mut known = HashSet::new();
    let mut checks = Vec::new();
    for context in contexts {
        let (app, run) = context.suite.map(|suite| (suite.app, suite.run)).unwrap_or_default();
        let (event, workflow) = run.map(|run| (run.event, run.workflow.name)).unzip();
        if !known.insert((context.name.clone(), workflow.clone(), event)) {
            continue;
        }
        let status = context.status.or(context.state).unwrap_or_default();
        let said = |words: Option<String>| words.filter(|words| !words.trim().is_empty());
        checks.push(Check {
            id: context.id,
            name: context.name,
            state: CheckState::of(&status, context.conclusion.as_deref()),
            needed: context.needed,
            started: context.started,
            ended: context.ended,
            url: context.url,
            // Those of other services have a number too, by which there is no job.
            job: context.job.filter(|_| workflow.is_some()),
            of: workflow.or(app.map(|app| app.name)),
            title: said(context.title),
            summary: said(context.summary),
        });
    }
    let order = |check: &Check| (Reverse(check.state), check.of.clone(), check.name.clone());
    checks.sort_by_key(order);
    Ok(checks)
}

/// The state of some checks together: that of the most urgent one.
pub fn worst(checks: &[Check]) -> Option<CheckState> {
    checks.iter().map(|check| check.state).max()
}

/// What became of some checks, in words.
pub fn words(checks: &[Check]) -> String {
    let count = |states: &[CheckState]| checks.iter().filter(|check| states.contains(&check.state)).count();
    let (failed, cancelled) = (count(&[CheckState::Failed]), count(&[CheckState::Cancelled]));
    let (passed, open) = (count(&[CheckState::Passed]), count(&[CheckState::Runs, CheckState::Waits]));
    let said = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(format!("1 {one}")),
        count => Some(format!("{count} {many}")),
    };
    match (failed + cancelled + open, passed) {
        (0, 0) => "No checks".into(),
        (0, 1) => "The check passed".into(),
        (0, passed) => format!("All {passed} checks passed"),
        _ => {
            let parts = [
                said(failed, "check failed", "checks failed"),
                said(cancelled, "was cancelled", "were cancelled"),
                said(open, "still runs", "still run"),
                said(passed, "passed", "passed"),
            ];
            parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
        }
    }
}

impl GitHub {
    /// The steps of a check, as far as they are.
    pub fn steps(&self, check: &str) -> Result<Vec<Step>> {
        #[derive(Deserialize)]
        struct Given {
            name: String,
            status: String,
            conclusion: Option<String>,
            #[serde(deserialize_with = "time_if_any")]
            started: Option<u64>,
            #[serde(deserialize_with = "time_if_any")]
            ended: Option<u64>,
        }
        let query = "query($id: ID!) { check: node(id: $id) { ... on CheckRun { steps(first: 100) { nodes { \
                     name status conclusion started: startedAt ended: completedAt } } } } }";
        let answer = self.post::<serde_json::Value>(query, &json!({ "id": check }))?;
        let step = |step: Given| {
            let state = CheckState::of(&step.status, step.conclusion.as_deref());
            Step { name: step.name, state, started: step.started, ended: step.ended }
        };
        Ok(list::<Given>(&answer["check"]["steps"])?.into_iter().map(step).collect())
    }

    /// What a job wrote, once it is over.
    pub fn log(&self, job: u64) -> Result<String> {
        let path = format!("repos/{}/{}/actions/jobs/{job}/logs", self.owner, self.name);
        let of_host = ["api", "--hostname", &self.host, &path];
        // Newer ones print colors only when they are told to, and older ones do not know of that.
        let log = match self.gh(&[&of_host[..], &["--allow-escape-sequences"]].concat(), None) {
            Err(Trouble::Said(words)) if words.contains("unknown flag") => self.gh(&of_host, None),
            log => log,
        };
        log.map_err(|why| match why {
            Trouble::Said(words) if words.contains("HTTP 404") || words.contains("HTTP 410") => {
                Trouble::Said("GitHub has no log of it".into())
            }
            why => why,
        })
    }

    /// Runs a job again that is over.
    pub fn run_again(&self, job: u64) -> Result<()> {
        self.gh(&["run", "rerun", "--job", &job.to_string()], None).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{Check, CheckState, contexts, words, worst};

    fn job(name: &str, status: &str, conclusion: Option<&str>, started: &str) -> Value {
        let run = json!({ "event": "push", "workflow": { "name": "CI" } });
        json!({ "id": name, "name": name, "status": status, "conclusion": conclusion, "started": started,
                "ended": null, "url": null, "job": 7, "title": "", "summary": null, "needed": true,
                "suite": { "app": { "name": "GitHub Actions" }, "run": run } })
    }

    #[test]
    fn checks_come_with_the_most_urgent_first_and_the_last_run_of_each() {
        let (early, late) = ("2026-12-27T14:00:00Z", "2026-12-27T15:00:00Z");
        let status = json!({ "id": "s", "name": "deploy", "state": "PENDING", "created": early,
                             "url": "https://a.io", "title": "Building" });
        let scan = json!({ "id": "c", "name": "scan", "status": "COMPLETED", "conclusion": "NEUTRAL", "started": early,
                           "ended": early, "url": null, "job": 8, "title": "No alerts", "summary": null,
                           "suite": { "app": { "name": "Scanner" }, "run": null } });
        let nodes = json!([
            job("test", "COMPLETED", Some("FAILURE"), early),
            job("test", "COMPLETED", Some("SUCCESS"), late),
            job("lint", "COMPLETED", Some("TIMED_OUT"), early),
            job("build", "IN_PROGRESS", None, early),
            null,
            status,
            scan,
        ]);
        let checks: Vec<Check> = contexts(json!({ "contexts": { "nodes": nodes } })).unwrap();
        let read = |check: &Check| (check.name.clone(), check.of.clone(), check.state, check.job, check.title.clone());
        let read: Vec<_> = checks.iter().map(read).collect();
        let row = |name: &str, of: Option<&str>, state, job, title: Option<&str>| {
            (name.to_owned(), of.map(str::to_owned), state, job, title.map(str::to_owned))
        };
        let expected = [
            row("lint", Some("CI"), CheckState::Failed, Some(7), None),
            row("build", Some("CI"), CheckState::Runs, Some(7), None),
            row("deploy", None, CheckState::Waits, None, Some("Building")),
            row("test", Some("CI"), CheckState::Passed, Some(7), None),
            row("scan", Some("Scanner"), CheckState::Skipped, None, Some("No alerts")),
        ];
        assert_eq!(read, expected);
        assert_eq!(worst(&checks), Some(CheckState::Failed));
        assert_eq!(words(&checks), "1 check failed, 2 still run, 1 passed");
        assert_eq!(words(&checks[3..]), "The check passed");
        assert_eq!(contexts(Value::Null).unwrap(), [], "a commit nobody checks has none");
        assert_eq!(words(&[]), "No checks");
    }
}
