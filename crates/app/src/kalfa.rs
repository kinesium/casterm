//! `casterm kalfa <verb>`: what kalfa asks of the program that has the sessions, for work that one session gives to
//! another. Its contract is `docs/contract.md` in its repository: one JSON document on standard input, and one on
//! standard output. A session is a pane, by its number.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use casterm_proto::client::Connection;
use casterm_proto::request::NewAgent;
use casterm_proto::{AgentState, Pane, PaneContent, PaneId, Request, State, Then, paths};
use clap::ValueEnum;
use serde::Deserialize;
use serde_json::{Value, json};

const PROTOCOL: u64 = 1;
/// Whose session it is and what it is for, which kalfa gives a session it starts and reads again in the list.
const AGENT_VAR: &str = "KALFA_AGENT";
const ROLE_VAR: &str = "KALFA_AGENT_ROLE";
/// The session of an agent that the user talks to.
const MAIN_ROLE: &str = "main";

#[derive(Clone, Copy, ValueEnum)]
pub enum Verb {
    /// The sessions there are, and what their agents do.
    Sessions,
    /// Starts one with its first prompt.
    Start,
    /// Gives one its next prompt.
    Prompt,
    /// Closes one once its turn has ended.
    Close,
    /// Tells the user something.
    Notify,
}

#[derive(Deserialize)]
struct Start {
    cwd: PathBuf,
    prompt: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    /// Its name, or a program of kalfa's that starts it.
    harness: Option<String>,
}

#[derive(Deserialize)]
struct Prompt {
    id: String,
    text: String,
    when: When,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum When {
    Ready,
    Queued,
}

#[derive(Deserialize)]
struct Close {
    id: String,
    result: Option<String>,
}

#[derive(Deserialize)]
struct Notify {
    text: String,
    session: Option<String>,
    agent: Option<String>,
}

/// Answers a verb on standard output, also that it failed, which the exit code says too.
pub fn answer(verb: Verb) -> Result<()> {
    let mut document = String::new();
    std::io::stdin().read_to_string(&mut document)?;
    // kalfa asks from outside Casterm too, for work that begins while no window is open.
    let answered = Connection::open_or_start(&paths::socket())
        .and_then(|mut daemon| ask(verb, &document, |request| daemon.ask(request)));
    let mut answer = answered.as_ref().cloned().unwrap_or_else(|error| json!({ "error": format!("{error:#}") }));
    answer["protocol"] = json!(PROTOCOL);
    println!("{answer}");
    if answered.is_err() {
        std::process::exit(1);
    }
    Ok(())
}

fn ask(verb: Verb, document: &str, mut daemon: impl FnMut(Request) -> Result<Value>) -> Result<Value> {
    let mut state = || Ok::<State, anyhow::Error>(serde_json::from_value(daemon(Request::State)?)?);
    match verb {
        // Whoever reaches the socket can type into every terminal, so kalfa shuts it to a session that works for
        // somebody else.
        Verb::Sessions => Ok(json!({ "sessions": sessions(&state()?), "sockets": [paths::socket()] })),
        Verb::Start => {
            let Start { cwd, prompt, env, harness } = read(document)?;
            let cwd = cwd.canonicalize().with_context(|| format!("no folder {}", cwd.display()))?;
            let started = daemon(Request::NewAgent(NewAgent {
                agent: harness,
                prompt: Some(prompt),
                cwd: Some(cwd),
                background: true,
                own_session: true,
                env,
                ..NewAgent::default()
            }))?;
            Ok(json!({ "id": started["pane"].to_string() }))
        }
        Verb::Prompt => {
            let Prompt { id, text, when } = read(document)?;
            let answer = daemon(Request::Prompt { pane: pane(&id)?, text, now: when == When::Ready })?;
            Ok(match answer["why"].as_str() {
                Some(why) => json!({ "taken": false, "why": why }),
                None => json!({ "taken": true }),
            })
        }
        Verb::Close => {
            let Close { id, result } = read(document)?;
            daemon(Request::CloseAfterTurn { pane: pane(&id)?, result })?;
            Ok(json!({}))
        }
        Verb::Notify => {
            let Notify { text, session, agent } = read(document)?;
            let state = state()?;
            let its = session.and_then(|id| pane(&id).ok()).filter(|pane| state.panes.contains_key(pane));
            let pane = its.or_else(|| main_session(&state, &agent?));
            daemon(Request::Notify { title: "kalfa".into(), body: text, pane })?;
            Ok(json!({}))
        }
    }
}

fn read<'a, T: Deserialize<'a>>(document: &'a str) -> Result<T> {
    serde_json::from_str(document).context("the document on standard input")
}

fn pane(id: &str) -> Result<PaneId> {
    let Ok(pane) = id.parse() else { bail!("{id} is no session of Casterm's") };
    Ok(pane)
}

/// What a pane's program was started with for kalfa.
fn told<'a>(pane: &'a Pane, variable: &str) -> Option<&'a String> {
    match &pane.content {
        PaneContent::Terminal { env, .. } => env.get(variable),
        _ => None,
    }
}

fn main_session(state: &State, agent: &str) -> Option<PaneId> {
    let is_it = |pane: &&Pane| {
        told(pane, AGENT_VAR).is_some_and(|its| its == agent)
            && told(pane, ROLE_VAR).is_none_or(|role| role == MAIN_ROLE)
    };
    state.panes.values().find(is_it).map(|pane| pane.id)
}

fn sessions(state: &State) -> Vec<Value> {
    let terminals = state.panes.values().filter(|pane| matches!(pane.content, PaneContent::Terminal { .. }));
    terminals.map(|pane| session(pane, state)).collect()
}

fn session(pane: &Pane, state: &State) -> Value {
    let (agent, role) = (told(pane, AGENT_VAR), told(pane, ROLE_VAR));
    let is_agent = pane.agent.is_some() || agent.is_some();
    let has_more =
        state.after_turns.iter().any(|next| next.pane == pane.id && !matches!(next.then, Then::Close { .. }));
    let doing = match pane.agent_state() {
        Some(AgentState::Blocked) => "asking",
        Some(AgentState::Idle | AgentState::Done | AgentState::Failed) if !has_more => "idle",
        // Also one that has only just started.
        _ => "working",
    };
    let mut session = json!({
        "id": pane.id.to_string(),
        "cwd": pane.cwd,
        "name": pane.title,
        "kind": if is_agent { "agent" } else { "shell" },
    });
    let ended = pane.exited.is_some();
    let more = [
        ("agent", agent.map(|agent| json!(agent))),
        ("role", role.map(|role| json!(role))),
        ("state", (is_agent && !ended).then(|| json!(doing))),
        ("ended", ended.then(|| json!(true))),
    ];
    for (name, value) in more {
        if let Some(value) = value {
            session[name] = value;
        }
    }
    session
}

#[cfg(test)]
mod tests {
    use casterm_proto::{AfterTurn, Agent};

    use super::*;

    fn pane(id: PaneId, agent: Option<AgentState>, env: &[(&str, &str)]) -> Pane {
        let env = env.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect();
        Pane {
            id,
            content: PaneContent::Terminal { command: Vec::new(), run: None, env },
            title: format!("pane {id}"),
            cwd: "/work/shop".into(),
            agent: agent.map(|state| Agent {
                name: "castro".into(),
                state,
                message: None,
                ask: None,
                progress: None,
                since: 0,
                resume: None,
            }),
            exited: None,
        }
    }

    fn state(panes: Vec<Pane>) -> State {
        State { panes: panes.into_iter().map(|pane| (pane.id, pane)).collect(), ..State::default() }
    }

    #[test]
    fn the_sessions_are_the_terminals_with_what_kalfa_started_them_with() {
        let worker = [(AGENT_VAR, "shop"), (ROLE_VAR, "worker")];
        let mut state = state(vec![
            pane(1, None, &[]),
            pane(2, Some(AgentState::Done), &worker),
            pane(3, Some(AgentState::Blocked), &[]),
            pane(4, None, &worker),
            pane(5, Some(AgentState::Idle), &[]),
            Pane { content: PaneContent::Git, ..pane(6, None, &[]) },
        ]);
        state.after_turns.push(AfterTurn { pane: 5, then: Then::Prompt("Go on".into()) });
        let listed = sessions(&state);
        let of = |field: &str| listed.iter().map(|session| session[field].clone()).collect::<Vec<_>>();
        assert_eq!(of("id"), ["1", "2", "3", "4", "5"]);
        assert_eq!(of("kind"), ["shell", "agent", "agent", "agent", "agent"]);
        assert_eq!(of("state"), [json!(null), json!("idle"), json!("asking"), json!("working"), json!("working")]);
        assert_eq!(listed[1]["agent"], "shop");
        assert_eq!(listed[1]["role"], "worker");
    }

    #[test]
    fn a_verb_asks_the_daemon_and_answers_as_kalfa_reads_it() {
        let mut asked = Vec::new();
        let mut run = |verb, document: &str, answer: Value| {
            ask(verb, document, |request| {
                asked.push(request);
                Ok(answer.clone())
            })
        };
        let start = r#"{"protocol":1,"cwd":"/","prompt":"Do it","name":"shop","harness":"castro","env":{"KALFA_AGENT":"shop"}}"#;
        assert_eq!(run(Verb::Start, start, json!({ "pane": 7 })).unwrap(), json!({ "id": "7" }));
        let ready = r#"{"id":"7","text":"Go on","when":"ready"}"#;
        assert_eq!(run(Verb::Prompt, ready, json!({ "taken": true, "text": "" })).unwrap(), json!({ "taken": true }));
        let busy = json!({ "taken": false, "why": "its turn has not ended" });
        assert_eq!(run(Verb::Prompt, ready, busy.clone()).unwrap(), busy);
        assert_eq!(run(Verb::Close, r#"{"id":"7","task":"t","result":"Merged"}"#, json!(null)).unwrap(), json!({}));
        assert!(run(Verb::Close, r#"{"id":"b1"}"#, json!(null)).is_err());
        let env = BTreeMap::from([(AGENT_VAR.to_owned(), "shop".to_owned())]);
        let agent = NewAgent {
            agent: Some("castro".into()),
            prompt: Some("Do it".into()),
            cwd: Some("/".into()),
            background: true,
            own_session: true,
            env,
            ..NewAgent::default()
        };
        assert_eq!(
            asked,
            [
                Request::NewAgent(agent),
                Request::Prompt { pane: 7, text: "Go on".into(), now: true },
                Request::Prompt { pane: 7, text: "Go on".into(), now: true },
                Request::CloseAfterTurn { pane: 7, result: Some("Merged".into()) },
            ]
        );
    }
}
