//! Running a project's tests, in a run among its others, and keeping what became of each for windows and agents.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use casterm_lang::runs::Run;
use casterm_lang::testing::{self, Job, REPORT, Test};
use casterm_paper::name_of;
use casterm_proto::request::Debugging;
use casterm_proto::testing::{Outcome, RUN, TestState, Tested, Tests, Went};
use casterm_proto::{Event, PaneId, paths};
use casterm_term::shell_words;
use flume::Sender;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use crate::core::{Core, Message};
use crate::runs::project;

/// More tests than this are counted rather than listed for an agent.
const LISTED: usize = 300;

/// What became of the tests of each project, by where it starts, once somebody wanted to know.
#[derive(Default)]
pub(crate) struct Testing(HashMap<PathBuf, Known>);

#[derive(Default)]
struct Known {
    state: TestState,
    /// What ran last, and the pane it is in.
    last: Option<(PaneId, Arc<Plan>)>,
    /// How often tests were started, so that what an earlier run left is not taken for a later one's.
    turn: u64,
    /// Whether the user has stopped them.
    is_stopped: bool,
    /// Tell those that wait for the run to end.
    waiting: Vec<oneshot::Sender<Value>>,
}

/// Which tests are to run.
pub(crate) enum Which {
    /// Files, folders and lines as people write them, and tests by their names; all without any.
    These {
        at: Vec<String>,
        tests: Vec<Tests>,
    },
    Failed,
    Again,
}

struct Plan {
    asked: Vec<Tests>,
    jobs: Vec<Job>,
    /// The folder with the reports of all of them, for as long as they are read.
    reports: PathBuf,
    by_agent: bool,
}

impl Testing {
    pub fn states(&self) -> impl Iterator<Item = &TestState> {
        self.0.values().map(|known| &known.state)
    }

    fn in_pane(&mut self, pane: PaneId) -> Option<&mut Known> {
        self.0.values_mut().find(|known| known.last.as_ref().is_some_and(|(it, _)| *it == pane))
    }
}

/// Where what became of a project's tests is kept.
fn kept(root: &Path) -> PathBuf {
    paths::home().join("tests").join(format!("{}.json", name_of(root)))
}

/// The tests someone means by a file, a folder, or a file with the line of one.
fn meant(at: &str, folder: &Path) -> Result<Tests> {
    let whole = |path: &str| {
        let path = folder.join(paths::expand(path));
        // Every test is known by the one way to its file from the project.
        if path.iter().any(|part| part == "..") {
            path.canonicalize().unwrap_or(path)
        } else {
            path.components().collect()
        }
    };
    let path: PathBuf = whole(at);
    if path.exists() {
        return Ok(Tests::in_path(path));
    }
    let (file, line) = at.rsplit_once(':').with_context(|| format!("there is no file {at}"))?;
    let (path, line) = (whole(file), line.parse().with_context(|| format!("there is no file {at}"))?);
    let text = std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    let tests = testing::find(&path, &text);
    let test = testing::at_line(&tests, line).with_context(|| format!("there is no test at line {line} of {file}"))?;
    Ok(Tests { path, names: test.names.clone() })
}

/// One script for the commands of a plan, which shows each as one would type it before it runs.
fn script(jobs: &[Job], root: &Path) -> String {
    let mut lines = vec!["failed=0".to_owned()];
    for job in jobs {
        let word = |path: &Path| shell_words(&[path.to_string_lossy()]);
        let (reports, report) = (word(&job.reports), word(&job.reports.join(REPORT)));
        lines.push(format!("rm -rf {reports}; mkdir -p {reports}; cd {} || exit", word(&job.cwd)));
        let within = job.cwd.strip_prefix(root).unwrap_or(&job.cwd).display().to_string();
        let shown = format!("{within}$ {}", shell_words(&job.typed)).trim_start_matches('$').trim_start().to_owned();
        lines.push(format!("printf '\\033[2m%s\\033[0m\\n' {}", shell_words(&[shown])));
        let given: String = job.env.iter().map(|(name, value)| format!("{name}={} ", shell_words(&[value]))).collect();
        let command = given + &shell_words(&job.command);
        lines.push(if job.is_heard() {
            format!(
                "{{ {command} 2>&1; echo $? > {reports}/code; }} | tee {report}; [ \"$(cat {reports}/code)\" = 0 ] || failed=1"
            )
        } else {
            format!("{command} || failed=1")
        });
    }
    lines.push("exit $failed".into());
    lines.join("\n")
}

/// The tests of a project as an agent reads them.
fn listed(files: &BTreeMap<PathBuf, Vec<Test>>, results: &[Tested], root: &Path, like: &str, failed: bool) -> String {
    let (mut lines, mut left) = (Vec::new(), 0);
    for (path, tests) in files {
        let file = path.strip_prefix(root).unwrap_or(path).display().to_string();
        let mut own = Vec::new();
        for test in tests.iter().filter(|test| !test.is_group) {
            let name = test.names.join(" > ");
            let became = results.iter().filter(|it| it.path == *path && it.names == test.names);
            let outcome = became.map(|it| it.outcome).max();
            let is_like = file.to_lowercase().contains(like) || name.to_lowercase().contains(like);
            if is_like && (!failed || outcome == Some(Outcome::Failed)) {
                let outcome = match outcome {
                    Some(Outcome::Passed) => ", passed",
                    Some(Outcome::Failed) => ", failed",
                    Some(Outcome::Skipped) => ", skipped",
                    None => "",
                };
                own.push(format!("  {}: {name}{outcome}", test.line));
            }
        }
        if lines.len() + own.len() > LISTED {
            left += own.len();
        } else if !own.is_empty() {
            lines.push(file);
            lines.extend(own);
        }
    }
    if left > 0 {
        lines.push(format!("and {left} more; say what is in their names or files"));
    }
    if lines.is_empty() { "No such tests were found".into() } else { lines.join("\n") }
}

/// How tests went, with what is wrong with those that failed.
fn told(went: &Went, results: &[Tested], root: &Path) -> String {
    let failed = results.iter().filter(|test| test.outcome == Outcome::Failed).map(|test| {
        let file = test.path.strip_prefix(root).unwrap_or(&test.path).display();
        let line = test.line.map(|line| format!(":{line}")).unwrap_or_default();
        let case = test.case.as_ref().map(|case| format!(" ({case})")).unwrap_or_default();
        let message = test.message.as_deref().unwrap_or("It failed").lines().map(|line| format!("  {line}"));
        let name = if test.names.is_empty() { "none of it ran".into() } else { test.names.join(" > ") };
        format!("{file}{line}: {name}{case}\n{}", message.collect::<Vec<_>>().join("\n"))
    });
    std::iter::once(went.words()).chain(failed).collect::<Vec<_>>().join("\n\n")
}

impl Core {
    /// Sees that what became of a project's tests before is known here.
    async fn know_tests(core: &Sender<Message>, root: &Path) -> Result<()> {
        let of = root.to_owned();
        if Self::then(core, move |core| core.testing.0.contains_key(&of)).await? {
            return Ok(());
        }
        let of = root.to_owned();
        let read = move || std::fs::read(kept(&of)).ok().and_then(|kept| serde_json::from_slice(&kept).ok());
        let results: Vec<Tested> = spawn_blocking(read).await?.unwrap_or_default();
        let root = root.to_owned();
        Self::then(core, move |core| {
            let state = TestState { root: root.clone(), results, ..TestState::default() };
            core.testing.0.entry(root).or_insert(Known { state, ..Known::default() });
        })
        .await
    }

    /// The project's tests, with what became of them.
    pub(crate) fn tests(
        &self,
        cwd: Option<PathBuf>,
        like: Option<String>,
        failed: bool,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, folder) = (self.messages.clone(), self.folder(cwd, None));
        async move {
            let root = project(folder);
            Self::know_tests(&core, &root).await?;
            let of = root.clone();
            let results = Self::then(&core, move |core| core.testing.0[&of].state.results.clone()).await?;
            let like = like.unwrap_or_default().to_lowercase();
            let list = move || listed(&testing::all(&root), &results, &root, &like, failed);
            Ok(json!({ "text": spawn_blocking(list).await? }))
        }
    }

    /// Tells everyone what became of a project's tests, as a window asks that shows them.
    pub(crate) fn tell_tests(&self, cwd: PathBuf) -> impl Future<Output = Result<()>> + Send + use<> {
        let core = self.messages.clone();
        async move {
            let root = project(cwd);
            Self::know_tests(&core, &root).await?;
            Self::then(&core, move |core| core.tell_of_tests(&root)).await
        }
    }

    fn tell_of_tests(&mut self, root: &Path) {
        if let Some(event) = self.testing.0.get(root).map(|known| Event::Tests(known.state.clone())) {
            self.tell(&event);
        }
    }

    /// Runs tests, and answers once they have run, or has them start under the debugger. `agent` is the pane of the agent
    /// that asks.
    pub(crate) fn test(
        &self,
        cwd: Option<PathBuf>,
        agent: Option<PaneId>,
        which: Which,
        debug: bool,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let (core, folder) = (self.messages.clone(), self.folder(cwd, agent));
        async move {
            let root = project(folder.clone());
            Self::know_tests(&core, &root).await?;
            let of = root.clone();
            let asked = match which {
                Which::These { at, tests } if at.is_empty() && tests.is_empty() => vec![Tests::in_path(root.clone())],
                Which::These { at, tests } => {
                    let at = move || at.iter().map(|at| meant(at, &folder)).collect::<Result<Vec<_>>>();
                    spawn_blocking(at).await??.into_iter().chain(tests).collect()
                }
                Which::Failed => {
                    let failed = Self::then(&core, move |core| failed(&core.testing.0[&of].state)).await?;
                    ensure!(!failed.is_empty(), "no test failed last");
                    failed
                }
                Which::Again => {
                    let last = move |core: &mut Self| Some(core.testing.0[&of].last.as_ref()?.1.asked.clone());
                    Self::then(&core, last).await?.context("no tests ran here yet")?
                }
            };
            // A folder for each run, as the one before may still be writing its own.
            let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
            let reports = std::env::temp_dir().join("casterm-tests").join(format!("{}-{since}", name_of(&root)));
            let (within, wanted, into) = (root.clone(), asked.clone(), reports.clone());
            let mut jobs = spawn_blocking(move || testing::jobs(&within, &wanted, &into)).await??;
            if debug {
                let Some(job) = jobs.pop().filter(|_| jobs.is_empty()) else {
                    bail!("these tests take several commands, of which one is debugged at a time")
                };
                let action = Debugging::Start { name: None, command: job.debugged };
                return Self::then(&core, move |core| core.debug(Some(job.cwd), agent, action)).await?.await;
            }
            let plan = Plan { asked, jobs, reports, by_agent: agent.is_some() };
            let ended = Self::then(&core, move |core| core.start_tests(plan, &root)).await??;
            Ok(ended.await?)
        }
    }

    /// Starts tests in place of those that run, and gives what then tells how they went.
    fn start_tests(&mut self, plan: Plan, root: &Path) -> Result<oneshot::Receiver<Value>> {
        let command = script(&plan.jobs, root);
        let run = Run { name: RUN.into(), command, cwd: root.to_owned(), env: BTreeMap::new(), debug: None };
        let pane = self.start_run(run, root)?;
        let (tell, ended) = oneshot::channel();
        let known = self.testing.0.entry(root.to_owned()).or_default();
        known.stop_waiting("Other tests took the place of these");
        known.waiting.push(tell);
        known.last = Some((pane, Arc::new(plan)));
        self.tests_run_again(pane);
        Ok(ended)
    }

    /// Takes note that the tests in a pane run, from the start.
    pub(crate) fn tests_run_again(&mut self, pane: PaneId) {
        let Some(known) = self.testing.in_pane(pane) else { return };
        let Some((_, plan)) = &known.last else { return };
        known.state.running.clone_from(&plan.asked);
        (known.state.went, known.is_stopped) = (None, false);
        known.turn += 1;
        let root = known.state.root.clone();
        self.tell_of_tests(&root);
    }

    /// Takes note that the user stops what runs in a pane, so that nobody tells them of it.
    pub(crate) fn tests_stopped(&mut self, pane: PaneId) {
        if let Some(known) = self.testing.in_pane(pane) {
            known.is_stopped = true;
        }
    }

    /// Reads what became of the tests in a pane, as their run ends.
    pub(crate) fn tests_ended(&mut self, pane: PaneId, code: i32) {
        let Some(known) = self.testing.in_pane(pane).filter(|known| !known.state.running.is_empty()) else { return };
        let Some((_, plan)) = known.last.clone() else { return };
        let (turn, core) = (known.turn, self.messages.clone());
        self.runtime.spawn(async move {
            let ran = plan.clone();
            let read = move || {
                let results = ran.jobs.iter().flat_map(|job| testing::read(job, &ran.asked)).collect::<Vec<_>>();
                let _ = std::fs::remove_dir_all(&ran.reports);
                results
            };
            let results = spawn_blocking(read).await.unwrap_or_default();
            Self::then(&core, move |core| core.tests_went(pane, turn, code, &plan, results)).await
        });
    }

    fn tests_went(&mut self, pane: PaneId, turn: u64, code: i32, plan: &Plan, results: Vec<Tested>) {
        let Some(known) = self.testing.in_pane(pane).filter(|known| known.turn == turn) else { return };
        let count = |outcome| results.iter().filter(|test| test.outcome == outcome).count();
        let went = Went {
            passed: count(Outcome::Passed),
            failed: count(Outcome::Failed),
            skipped: count(Outcome::Skipped),
            is_partial: code != 0 && count(Outcome::Failed) == 0,
            pane,
            by_agent: plan.by_agent,
        };
        let state = &mut known.state;
        let mut text = told(&went, &results, &state.root);
        // What was to run and says nothing did not, so what became of it before is no news of it any more.
        state.results.retain(|test| !plan.asked.iter().any(|tests| tests.hear_of(&test.path, &test.names)));
        state.results.extend(results);
        state.running.clear();
        state.went = (!known.is_stopped).then(|| went.clone());
        let (root, results, waiting) =
            (state.root.clone(), serde_json::to_vec(&state.results), std::mem::take(&mut known.waiting));
        let file = kept(&root);
        self.disk.run(move || {
            let saved = results.map_err(std::io::Error::from).and_then(|results| paths::write(&file, results));
            if let Err(error) = saved {
                eprintln!("what became of the tests is not saved: {error}");
            }
        });
        self.tell_of_tests(&root);
        if went.passed + went.failed + went.skipped == 0 || went.is_partial {
            text = self.with_screen(pane, format!("{}:", went.words()));
        }
        for waiting in waiting {
            let answer = json!({ "text": text, "passed": went.passed, "failed": went.failed, "skipped": went.skipped });
            let _ = waiting.send(answer);
        }
    }

    /// Takes note that the pane tests run in is gone, and they with it.
    pub(crate) fn tests_closed(&mut self, pane: PaneId) {
        let Some(known) = self.testing.in_pane(pane) else { return };
        known.stop_waiting("Their pane was closed");
        known.turn += 1;
        if !std::mem::take(&mut known.state.running).is_empty() {
            let root = known.state.root.clone();
            self.tell_of_tests(&root);
        }
    }
}

impl Known {
    fn stop_waiting(&mut self, why: &str) {
        for waiting in self.waiting.drain(..) {
            let _ = waiting.send(json!({ "text": why }));
        }
    }
}

/// The tests that failed last, each once however many cases it has.
fn failed(state: &TestState) -> Vec<Tests> {
    let mut failed: Vec<Tests> = Vec::new();
    for test in state.results.iter().filter(|test| test.outcome == Outcome::Failed) {
        let tests = Tests { path: test.path.clone(), names: test.names.clone() };
        if !failed.contains(&tests) {
            failed.push(tests);
        }
    }
    failed
}
