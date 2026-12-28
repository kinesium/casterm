//! Sending a project's HTTP requests for the user and for agents, who share the cookies, the environment and what came
//! back.

mod known;
mod meant;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use casterm_http::{Answer as Got, Files, Ready, Request, Sources, answers, cookies, environment};
use casterm_proto::http::{Details, Exchange, Exchanges, Of, Outcome};
use casterm_proto::request::{Exchanging, Kind, Open, Requesting};
use casterm_proto::{Event, PaneId, paths};
use flume::Sender;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use self::known::{Known, environments, folder_of, make, tidy};
use self::meant::{Meant, meant, named};
use crate::asks::{Asks, Tells};
use crate::core::{Answer, Core, Message, now};
use crate::runs::project;

#[derive(Default)]
pub(crate) struct Requests {
    /// What was sent in each project, by where it starts, once somebody wanted to know.
    projects: HashMap<PathBuf, Known>,
    asks: Asks,
    last: u64,
    /// End those that are on their way.
    stops: HashMap<u64, oneshot::Sender<()>>,
    /// Held by whoever reads or writes cookies.
    cookies: Arc<Mutex<()>>,
}

/// For whom a request is sent.
struct Order {
    given: BTreeMap<String, String>,
    /// The environment that is asked for in place of the project's.
    environment: Option<String>,
    /// The agent that asks, and who tells it.
    agent: Option<(Option<PaneId>, Tells)>,
    /// The pane beside which it shows.
    beside: Option<PaneId>,
}

/// A request that is about to go out.
struct Beginning {
    exchange: Exchange,
    /// What there is to say of it so far.
    details: Details,
    is_fleeting: bool,
    /// Whether it needs the user's word, unless the environment is open to agents.
    needs_word: bool,
    beside: Option<PaneId>,
}

/// The file with a project's cookies, among those of its answers.
const COOKIES: &str = "cookies";
const SCRIPTED: &str =
    "Not all of its script was run; Casterm knows only `client.global.set` with a part of the answer";
/// What an agent hears that has waited for the user as long as it may.
const UNDECIDED: &str = "This may change something, and the user has not said yet whether it may be sent.";

/// Whether an agent has to have the user's word: for what may change something elsewhere than on this computer, and for
/// what it wrote itself that takes a secret there.
fn needs_word(ready: &Ready, of: &Of) -> bool {
    let is_own = matches!(of, Of::Text { .. });
    let may_harm = !ready.is_local() && (!ready.only_looks() || is_own && ready.has_secrets());
    may_harm || ready.options.is_asked_about
}

/// Copies an answer to where its request wants it, or beside a file that is there already, and gives where that is.
fn save_to(path: &Path, overwrites: bool, body: &Path) -> Result<PathBuf> {
    let (name, ending) = (path.file_stem().unwrap_or_default(), path.extension());
    let numbered = (1..).map(|number| {
        let mut other = path.with_file_name(format!("{}-{number}", name.to_string_lossy()));
        ending.map(|ending| other.set_extension(ending));
        other
    });
    let mut places = std::iter::once(path.to_owned()).chain(numbered);
    let place = places.find(|place| overwrites || !place.exists()).unwrap_or_else(|| path.to_owned());
    place.parent().map(std::fs::create_dir_all).transpose()?;
    std::fs::copy(body, &place).with_context(|| format!("the answer is not saved to {}", place.display()))?;
    Ok(place)
}

impl Core {
    pub(crate) fn exchanges(&self) -> impl Iterator<Item = &Exchanges> {
        self.requests.projects.values().map(|known| &known.state)
    }

    fn asks_of_requests(&mut self) -> &mut Asks {
        &mut self.requests.asks
    }

    /// Sees that what was sent in a project before is known here.
    async fn know_requests(core: &Sender<Message>, root: &Path) -> Result<()> {
        let of = root.to_owned();
        if Self::then(core, move |core| core.requests.projects.contains_key(&of)).await? {
            return Ok(());
        }
        let of = root.to_owned();
        let known = spawn_blocking(move || Known::read(&of)).await?;
        let root = root.to_owned();
        Self::then(core, move |core| {
            if core.requests.projects.contains_key(&root) {
                return;
            }
            let (folder, ids) = (folder_of(&root), known.details.keys().copied().collect());
            // What begins now has a later number.
            let first = core.next_exchange();
            core.disk.run(move || tidy(&folder, &ids, first));
            core.requests.projects.insert(root, known);
        })
        .await
    }

    fn tell_exchanges(&mut self, root: &Path) {
        if let Some(event) = self.requests.projects.get(root).map(|known| Event::Exchanges(known.state.clone())) {
            self.tell(&event);
        }
    }

    /// Answers an agent, or whoever asks on the command line, for as long as they are there.
    pub(crate) fn http(&self, cwd: Option<PathBuf>, agent: Option<PaneId>, action: Requesting, answer: Answer) {
        let (core, folder) = (self.messages.clone(), self.folder(cwd, agent));
        let work = async move {
            let root = project(folder.clone());
            Self::know_requests(&core, &root).await?;
            match action {
                Requesting::List { like } => {
                    let of = root.clone();
                    let state = Self::then(&core, move |core| core.requests.projects[&of].state.clone()).await?;
                    let list = move || {
                        let (files, names) = (casterm_http::all(&root), environments(&root));
                        let like = like.unwrap_or_default().to_lowercase();
                        answers::listed(&files, &root, &state.sent, &names, state.environment.as_deref(), &like)
                    };
                    Ok(json!({ "text": spawn_blocking(list).await? }))
                }
                Requesting::Send { request, env, timeout } => {
                    let what = format!("{agent:?} {} {env:?} {request}", root.display());
                    let again = what.clone();
                    let mut asked = Self::then(&core, move |core| core.requests.asks.again(&again)).await?;
                    if asked.is_none() {
                        let at = root.clone();
                        let meant = spawn_blocking(move || named(&request, &folder, &at)).await??;
                        if let Some((name, _)) = meant.request.prompts.first() {
                            bail!("it asks the user for {name}, so it is theirs to send");
                        }
                        let begin = move |core: &mut Self| {
                            let id = core.next_exchange();
                            (id, core.requests.asks.begin(id, what))
                        };
                        let (id, (tells, new)) = Self::then(&core, begin).await?;
                        asked = Some(new);
                        let order = Order {
                            given: BTreeMap::new(),
                            environment: env,
                            agent: Some((agent, tells.clone())),
                            beside: agent,
                        };
                        let core = core.clone();
                        tokio::spawn(async move {
                            let told = Self::send_one(&core, &root, meant, order, id).await;
                            tells
                                .tell(id, told.map_err(|error| format!("{error:#}")), &core, Self::asks_of_requests)
                                .await;
                        });
                    }
                    let (asked, waits) = (asked.context("nothing was asked")?, Duration::from_secs(timeout));
                    Self::hear(&core, Self::asks_of_requests, asked, waits, UNDECIDED).await
                }
            }
        };
        self.answer_while_heard(work, answer);
    }

    /// Does what a window asks.
    pub(crate) fn exchange(
        &self,
        root: PathBuf,
        action: Exchanging,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let core = self.messages.clone();
        async move {
            Self::know_requests(&core, &root).await?;
            let of = root.clone();
            match action {
                Exchanging::Look => Self::then(&core, move |core| core.tell_exchanges(&of)).await?,
                Exchanging::Send { which, given, beside } => {
                    let requests = spawn_blocking(move || meant(&which, &of)).await??;
                    for request in requests {
                        let id = Self::then(&core, Self::next_exchange).await?;
                        let order = Order { given: given.clone(), environment: None, agent: None, beside };
                        // What went wrong is where its answer would be.
                        if Self::send_one(&core, &root, request, order, id).await.is_err() {
                            break;
                        }
                    }
                }
                Exchanging::Curl { which, given } => {
                    let requests = spawn_blocking(move || meant(&which, &of)).await??;
                    let request = requests.into_iter().next().context("there is no request")?;
                    let (ready, _) = Self::made_ready(&core, &root, &request, given, None).await?;
                    return Ok(json!({ "text": casterm_http::as_curl(&ready) }));
                }
                Exchanging::Stop { id } => {
                    let stop = Self::then(&core, move |core| core.requests.stops.remove(&id)).await?;
                    stop.map(|stop| stop.send(()));
                }
                Exchanging::Details { id } => {
                    let details = move |core: &mut Self| core.requests.projects[&of].details.get(&id).cloned();
                    let details = Self::then(&core, details).await?;
                    return Ok(json!(details.context("this answer is not kept any more")?));
                }
                Exchanging::Use { environment } => {
                    let used = move |core: &mut Self| {
                        core.change_exchanges(&of, |known| known.state.environment = environment)
                    };
                    Self::then(&core, used).await?;
                }
                Exchanging::OpenToAgents { environment, is_open } => {
                    let open = move |known: &mut Known| {
                        known.state.open_to_agents.retain(|known| *known != environment);
                        known.state.open_to_agents.extend(is_open.then_some(environment));
                    };
                    Self::then(&core, move |core| core.change_exchanges(&of, open)).await?;
                }
                Exchanging::Decide { id, agrees } => {
                    Self::then(&core, move |core| core.requests.asks.decide(id, agrees)).await??;
                }
                Exchanging::Forget => {
                    let forget = move |core: &mut Self| {
                        core.change_exchanges(&of, Known::forget);
                        // Those that are on their way stay.
                        let ids = core.requests.projects[&of].details.keys().copied().collect();
                        let (folder, first) = (folder_of(&of), core.next_exchange());
                        core.disk.run(move || tidy(&folder, &ids, first));
                        core.requests.cookies.clone()
                    };
                    let cookies = Self::then(&core, forget).await?;
                    spawn_blocking(move || {
                        let _held = cookies.lock().unwrap_or_else(PoisonError::into_inner);
                        let _ = std::fs::remove_file(folder_of(&root).join(COOKIES));
                    })
                    .await?;
                }
            }
            Ok(Value::Null)
        }
    }

    /// Changes what is known of a project's exchanges, which every window is told of.
    fn change_exchanges(&mut self, root: &Path, change: impl FnOnce(&mut Known)) {
        let Some(known) = self.requests.projects.get_mut(root) else { return };
        change(known);
        let kept = known.to_keep();
        self.disk.run(move || {
            if let Err(error) = kept.write() {
                eprintln!("what was sent is not saved: {error}");
            }
        });
        self.tell_exchanges(root);
    }

    /// A number for an exchange, which none had in an earlier daemon either.
    fn next_exchange(&mut self) -> u64 {
        let millis = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        self.requests.last = millis.max(self.requests.last + 1);
        self.requests.last
    }

    /// Replaces a request's variables, and gives it with the environment they are from.
    async fn made_ready(
        core: &Sender<Message>,
        root: &Path,
        meant: &Meant,
        given: BTreeMap<String, String>,
        environment: Option<String>,
    ) -> Result<(Ready, Option<String>)> {
        let (of, file, at) = (meant.of.clone(), meant.file.clone(), root.to_owned());
        let known = move |core: &mut Self| {
            let known = &core.requests.projects[&at];
            (known.earlier(&of, &file), known.kept.clone(), known.state.environment.clone())
        };
        let (earlier, kept, chosen) = Self::then(core, known).await?;
        let (request, folder, root) = (meant.request.clone(), meant.folder.clone(), root.to_owned());
        let file = meant.file.clone();
        let is_asked_for = environment.is_some();
        let chosen = environment.or(chosen);
        let make = move || {
            let environments = environment::names(&folder, &root)?;
            if let Some(asked) = chosen.as_ref().filter(|asked| is_asked_for && !environments.contains(asked)) {
                let there_are = if environments.is_empty() { "none".into() } else { environments.join(", ") };
                bail!("there is no environment {asked}; there are {there_are}");
            }
            let sources = Sources {
                line: request.line,
                environment: environment::of(&folder, &root, chosen.as_deref())?,
                chosen: chosen.clone().filter(|chosen| environments.contains(chosen)),
                environments,
                file,
                given,
                kept,
                earlier,
                folder,
                root,
            };
            anyhow::Ok((casterm_http::ready(&request, &sources)?, sources.chosen))
        };
        spawn_blocking(make).await?
    }

    /// Sends a request once it may be, and gives what an agent is told of its answer. Everyone who looks sees it meanwhile.
    async fn send_one(core: &Sender<Message>, root: &Path, meant: Meant, order: Order, id: u64) -> Result<Value> {
        let Order { given, environment, agent, beside } = order;
        let made = Self::made_ready(core, root, &meant, given, environment).await;
        let (pane, tells) = agent.map_or((None, None), |(pane, tells)| (pane, Some(tells)));
        let exchange = Exchange {
            id,
            method: meant.request.method.clone(),
            url: meant.request.url.clone(),
            environment: None,
            by_agent: tells.is_some(),
            agent: pane,
            since: now(),
            outcome: Outcome::Runs { status: None, size: 0 },
            of: meant.of,
        };
        let is_fleeting = meant.request.options.is_not_kept;
        let mut begins = Beginning { exchange, details: Details::default(), is_fleeting, needs_word: false, beside };
        let at = root.to_owned();
        let (ready, used) = match made {
            Ok(made) => made,
            Err(error) => {
                let why = sentence(&format!("{error:#}"));
                let outcome = Outcome::Failed { why: why.clone() };
                Self::then(core, move |core| {
                    core.begin_exchange(&at, begins);
                    core.exchange_over(&at, id, outcome, None);
                })
                .await?;
                bail!(why);
            }
        };
        begins.exchange.method.clone_from(&ready.method);
        begins.exchange.url.clone_from(&ready.url.told);
        begins.exchange.environment = used;
        // What comes bit by bit is there to be read from the start.
        begins.details = Details { body: Some(folder_of(root).join(id.to_string())), ..ready.details() };
        begins.needs_word = tells.is_some() && needs_word(&ready, &begins.exchange.of);
        let (stop, word) = Self::then(core, move |core| core.begin_exchange(&at, begins)).await?;
        if let (Some(word), Some(tells)) = (word, tells) {
            let (word, at) = (tells.word(word).await, root.to_owned());
            let decided = move |core: &mut Self| {
                core.requests.asks.is_decided(id);
                match word {
                    Some(true) => core.exchange_is(&at, id, Outcome::Runs { status: None, size: 0 }),
                    _ => core.exchange_over(&at, id, Outcome::Refused { by_user: word.is_some() }, None),
                }
            };
            Self::then(core, decided).await?;
            ensure!(word != Some(false), "the user refused this");
            ensure!(word.is_some(), "nobody waited for it any more");
        }
        let got = tokio::select! {
            got = Self::exchanged(core, root, &ready, &meant.request, id) => Some(got),
            _ = stop => None,
        };
        let (outcome, found) = match &got {
            None => (Outcome::Stopped, None),
            Some(Err(error)) => (Outcome::Failed { why: format!("{error:#}") }, None),
            Some(Ok((got, kept))) => (
                Outcome::Answered { status: got.status, took: got.took, size: got.size },
                Some((got.details.clone(), kept.clone())),
            ),
        };
        let at = root.to_owned();
        Self::then(core, move |core| core.exchange_over(&at, id, outcome, found)).await?;
        let (got, _) = got.context("the user stopped it")??;
        let text = format!("{} {}\n{}", ready.method, ready.url.told, answers::told(&got, &ready.secrets));
        // One that is a picture can be looked at.
        let image = got.details.body.filter(|_| got.details.headers.iter().any(is_picture));
        Ok(json!({ "text": text, "image": image }))
    }

    /// Sends a request and does what its file says of the answer. Gives that, with the variables scripts took out of it.
    async fn exchanged(
        core: &Sender<Message>,
        root: &Path,
        ready: &Ready,
        request: &Request,
        id: u64,
    ) -> Result<(Got, Vec<(String, String)>)> {
        let held = Self::then(core, |core| core.requests.cookies.clone()).await?;
        let folder = folder_of(root);
        let (own, body, all) =
            (folder.join(format!("{id}.cookies")), folder.join(id.to_string()), folder.join(COOKIES));
        let (to, from, holds) = (own.clone(), all.clone(), held.clone());
        let before = move || {
            make(&folder)?;
            let _held = holds.lock().unwrap_or_else(PoisonError::into_inner);
            let cookies = std::fs::read_to_string(from).unwrap_or_default();
            std::fs::write(to, &cookies)?;
            anyhow::Ok(cookies)
        };
        let before = spawn_blocking(before).await??;
        let tell = |status, size| {
            let at = root.to_owned();
            let told = move |core: &mut Self| core.exchange_is(&at, id, Outcome::Runs { status, size });
            // Where the core has much to do, what comes next says as much.
            let _ = core.try_send(Message::Then(Box::new(told)));
        };
        let got = casterm_http::send(ready, &Files { cookies: &own, body: &body }, tell).await;
        let (handlers, saves_to) = (request.handlers.clone(), ready.saves_to.clone());
        let is_told = !ready.notes.is_empty();
        let after = move || {
            {
                let _held = held.lock().unwrap_or_else(PoisonError::into_inner);
                if let Ok(after) = std::fs::read_to_string(&own) {
                    cookies::merge(&all, &before, &after)?;
                }
                let _ = std::fs::remove_file(&own);
            }
            let mut got = got?;
            let (kept, is_all) = casterm_http::kept(&handlers, &got.details);
            let notes = &mut got.details.notes;
            if !is_all && !is_told {
                notes.push(SCRIPTED.into());
            }
            if let Some((path, overwrites)) = saves_to {
                notes.push(match save_to(&path, overwrites, &body) {
                    Ok(place) => format!("Saved to {}", paths::short(&place)),
                    Err(error) => format!("{error:#}"),
                });
            }
            Ok((got, kept))
        };
        spawn_blocking(after).await?
    }

    /// Takes note of a request that is about to go out, and gives what may stop it, and the user's word where it waits for
    /// that.
    fn begin_exchange(
        &mut self,
        root: &Path,
        begins: Beginning,
    ) -> (oneshot::Receiver<()>, Option<oneshot::Receiver<bool>>) {
        let Beginning { mut exchange, details, is_fleeting, needs_word, beside } = begins;
        let (stop, stopped) = oneshot::channel();
        let id = exchange.id;
        self.requests.stops.insert(id, stop);
        let near = beside.or_else(|| self.state.focused().filter(|_| exchange.by_agent));
        let shown = near.and_then(|_| {
            self.show_tool(near, !exchange.by_agent, Open { kind: Some(Kind::Requests), ..Open::default() })
        });
        // Whether the user sees the answer depends on the pane, and an answer may be here at once.
        self.tell_state();
        let known = self.requests.projects.entry(root.to_owned()).or_default();
        let environment = exchange.environment.clone().unwrap_or_default();
        let waits = needs_word && !known.state.open_to_agents.contains(&environment);
        let word = waits.then(|| self.requests.asks.wait(id));
        if waits {
            exchange.outcome = Outcome::Waits;
        }
        let what = format!("{} {}", exchange.method, exchange.url);
        if is_fleeting {
            known.fleeting.insert(id);
        }
        known.details.insert(id, details);
        known.state.sent.push(exchange);
        let gone = known.let_go();
        self.disk.run(move || gone.iter().for_each(|file| drop(std::fs::remove_file(file))));
        if waits {
            self.notify(shown, "An agent wants to send something".into(), what);
        }
        self.tell_exchanges(root);
        (stopped, word)
    }

    /// Takes note of how far an exchange is, unless it is over already.
    fn exchange_is(&mut self, root: &Path, id: u64, outcome: Outcome) {
        let known = self.requests.projects.get_mut(root).and_then(|known| known.exchange(id));
        if let Some(exchange) = known.filter(|exchange| !exchange.outcome.is_over()) {
            exchange.outcome = outcome;
            self.tell_exchanges(root);
        }
    }

    /// Takes note of what became of an exchange, with what came back, and the variables scripts took out of that.
    fn exchange_over(
        &mut self,
        root: &Path,
        id: u64,
        outcome: Outcome,
        found: Option<(Details, Vec<(String, String)>)>,
    ) {
        self.requests.stops.remove(&id);
        self.change_exchanges(root, |known| {
            if let Some((details, kept)) = found {
                known.details.insert(id, details);
                known.kept.extend(kept);
                known.state.kept = known.kept.keys().cloned().collect();
            }
            if let Some(exchange) = known.exchange(id) {
                exchange.outcome = outcome;
            }
        });
    }
}

/// Whether a header says that the answer is a picture of the kind agents take.
fn is_picture((name, value): &(String, String)) -> bool {
    name.eq_ignore_ascii_case("Content-Type") && value.starts_with("image/png")
}

/// An error as a sentence of its own.
fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use casterm_http::{Sources, environment, parse, ready};
    use casterm_proto::http::Of;

    use super::{needs_word, save_to};

    #[test]
    fn an_agents_request_waits_only_where_it_may_do_harm() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::fs::write(root.join(environment::PRIVATE), r#"{ "$shared": { "key": "s3cret" } }"#).unwrap();
        let waits = |text: &str, is_own: bool| {
            let environment = environment::of(root, root, None).unwrap();
            let sources = Sources { file: parse(text), line: 9, environment, ..Sources::default() };
            let ready = ready(&sources.file.requests[0], &sources).unwrap();
            let text = Of::Text { text: text.into() };
            needs_word(&ready, &if is_own { text } else { Of::File { path: "a.http".into(), key: "a".into() } })
        };
        assert!(!waits("GET https://a.io", true) && !waits("POST http://localhost:3000/x", true));
        assert!(waits("POST https://a.io/x", false) && waits("DELETE https://a.io/x", true));
        assert!(waits("GET https://a.io?k={{key}}", true), "it takes a secret elsewhere");
        assert!(!waits("GET https://a.io?k={{key}}", false), "the project itself does that");
        assert!(!waits("GET http://127.0.0.1?k={{key}}", true));
        assert!(waits("# @note\nGET http://localhost", false), "its author wants the user to be asked");
    }

    #[test]
    fn an_answer_is_saved_beside_one_that_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let (body, path) = (folder.path().join("body"), folder.path().join("out/a.json"));
        std::fs::write(&body, "1").unwrap();
        let name = |overwrites| save_to(&path, overwrites, &body).unwrap().file_name().unwrap().to_owned();
        assert_eq!([name(false), name(false), name(true), name(false)], ["a.json", "a-1.json", "a.json", "a-2.json"]);
    }
}
