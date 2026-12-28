//! What agents and the database pane ask of a project's databases. The user sees what agents ask, and what would change
//! something waits for their word.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use casterm_data::{Databases, Project, answers, sql};
use casterm_paper::Folder;
use casterm_proto::database::{Asked, Database, Outcome, Rows};
use casterm_proto::request::{Data, Kind, Open, Querying};
use casterm_proto::{Event, PaneId, Side};
use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

use crate::core::{Answer, Core, now};
use crate::runs::project;

type Told = Option<Result<Value, String>>;

#[derive(Default)]
pub(crate) struct Queries {
    databases: Databases,
    /// What agents asked, the last one at the end, and the rows they got.
    pub asked: Vec<Asked>,
    rows: HashMap<u64, Rows>,
    last: u64,
    /// Takes the user's word on what waits for it.
    undecided: HashMap<u64, oneshot::Sender<bool>>,
    /// Tell the agents that listen, and one that asks the same again, what they have not heard yet.
    unheard: HashMap<u64, Arc<watch::Sender<Told>>>,
}

/// How many of them the pane shows.
const MOST_ASKED: usize = 40;
/// An agent that was told to ask again does so within this time. After that nobody waits for the user's word any more.
const ASKS_AGAIN_WITHIN: Duration = Duration::from_secs(120);

/// A project's databases, for which Casterm keeps what the user says where it has the project's other papers.
fn of(root: PathBuf) -> Project {
    let folder = Folder::of(&root).path().to_owned();
    Project { root, folder }
}

/// The user's word on a statement, or nothing once no agent has listened for it for a while.
async fn until_nobody_waits(mut word: oneshot::Receiver<bool>, tell: &watch::Sender<Told>) -> Option<bool> {
    loop {
        tokio::select! {
            word = &mut word => return word.ok(),
            () = tell.closed() => {}
        }
        tokio::select! {
            word = &mut word => return word.ok(),
            () = tokio::time::sleep(ASKS_AGAIN_WITHIN) => {}
        }
        if tell.is_closed() {
            return None;
        }
    }
}

impl Core {
    /// Answers an agent, or whoever asks on the command line, for as long as they are there.
    pub(crate) fn database(
        &self,
        on: Option<String>,
        cwd: Option<PathBuf>,
        agent: Option<PaneId>,
        action: Querying,
        mut answer: Answer,
    ) {
        let (core, databases, folder) =
            (self.messages.clone(), self.queries.databases.clone(), self.folder(cwd, agent));
        let work = async move {
            let project = of(project(folder));
            Ok(match action {
                Querying::List => json!({ "text": answers::databases(&databases.list(&project).await?) }),
                Querying::Tables { like } => {
                    let tables = databases.tables(&project, on.as_deref(), false).await?;
                    json!({ "text": answers::tables(&tables, like.as_deref()) })
                }
                Querying::Query { sql, timeout } => {
                    let sql = sql::only(&sql)?.to_owned();
                    let database = databases.named(&project, on.as_deref()).await?;
                    let asks = move |core: &mut Self| core.agent_asks(agent, project, &database, sql);
                    let (id, mut told) = Self::then(&core, asks).await?;
                    let waits = Duration::from_secs(timeout);
                    let heard = tokio::time::timeout(waits, told.wait_for(Option::is_some)).await;
                    if let Ok(heard) = heard.map(|heard| heard.ok().and_then(|heard| heard.clone())) {
                        Self::then(&core, move |core| core.queries.unheard.remove(&id)).await?;
                        return heard.unwrap_or_else(|| Err("the daemon is ending".into())).map_err(|it| anyhow!(it));
                    }
                    let is_undecided = Self::then(&core, move |core| core.queries.undecided.contains_key(&id)).await?;
                    json!({ "text": if is_undecided {
                        "This would change the database, and the user has not said yet whether it may. Ask the same \
                         again to go on waiting."
                    } else {
                        "It still runs. Ask the same again to go on waiting."
                    }})
                }
            })
        };
        self.runtime.spawn(async move {
            tokio::select! {
                done = work => drop(answer.send(done.map_err(|error: anyhow::Error| format!("{error:#}")))),
                // It ends with whoever asks, who then listens no more.
                () = answer.closed() => {}
            }
        });
    }

    /// Runs what an agent asks, once the user agrees where it changes something, and gives where the answer comes. One
    /// that asks the same again hears the answer it has not heard.
    fn agent_asks(
        &mut self,
        agent: Option<PaneId>,
        project: Project,
        database: &Database,
        sql: String,
    ) -> (u64, watch::Receiver<Told>) {
        let own = (&project.root, &database.name, &sql, agent);
        let mut same = self.queries.asked.iter().filter(|it| (&it.root, &it.database, &it.sql, it.agent) == own);
        if let Some(again) = same.find_map(|it| Some((it.id, self.queries.unheard.get(&it.id)?.subscribe()))) {
            return again;
        }
        self.queries.last += 1;
        let (id, (tell, told)) = (self.queries.last, watch::channel(None));
        let tell = Arc::new(tell);
        let only_looks = sql::only_looks(&sql);
        let word = (!only_looks && !database.is_open_to_agents).then(|| {
            let (word, decided) = oneshot::channel();
            self.queries.undecided.insert(id, word);
            decided
        });
        self.queries.unheard.insert(id, tell.clone());
        self.queries.asked.push(Asked {
            id,
            root: project.root.clone(),
            database: database.name.clone(),
            sql: sql.clone(),
            agent,
            since: now(),
            outcome: if word.is_some() { Outcome::Waits } else { Outcome::Runs },
        });
        let shown = self.show_database(agent, &database.name);
        if word.is_some() {
            self.notify(shown, format!("An agent wants to change {}", database.name), sql.clone());
        }
        self.tell_asked();

        let (core, databases, name) = (self.messages.clone(), self.queries.databases.clone(), database.name.clone());
        self.runtime.spawn(async move {
            let word = match word {
                Some(decided) => until_nobody_waits(decided, &tell).await,
                None => Some(true),
            };
            let name = Some(name.as_str());
            let answer = match word {
                Some(true) if only_looks => databases.look(&project, name, &sql).await,
                Some(true) => databases.run(&project, name, &sql, 0).await,
                Some(false) => Err(anyhow!("the user refused this")),
                None => Err(anyhow!("nobody waited for it any more")),
            };
            let outcome = match &answer {
                _ if word != Some(true) => Outcome::Refused { by_user: word.is_some() },
                Ok(rows) if rows.columns.is_empty() => Outcome::Changed { rows: rows.count.unwrap_or(0) },
                Ok(rows) => Outcome::Rows { count: rows.rows.len() as u64, has_more: rows.has_more },
                Err(error) => Outcome::Failed { error: format!("{error:#}") },
            };
            let answered = answer.as_ref().map(|rows| json!({ "text": answers::rows(rows), "rows": rows }));
            let answered = answered.map_err(|error| format!("{error:#}"));
            let _ = Self::then(&core, move |core| core.agent_got(id, outcome, answer.ok())).await;
            tell.send_replace(Some(answered));
            // After that whoever asks the same wants to know how it is then.
            tokio::time::sleep(ASKS_AGAIN_WITHIN).await;
            let _ = Self::then(&core, move |core| core.queries.unheard.remove(&id)).await;
        });
        (id, told)
    }

    fn agent_got(&mut self, id: u64, outcome: Outcome, rows: Option<Rows>) {
        let queries = &mut self.queries;
        queries.undecided.remove(&id);
        if let Some(asked) = queries.asked.iter_mut().find(|asked| asked.id == id) {
            asked.outcome = outcome;
            queries.rows.extend(rows.map(|rows| (id, rows)));
        }
        while queries.asked.len() > MOST_ASKED
            && let Some(oldest) =
                queries.asked.iter().position(|it| !matches!(it.outcome, Outcome::Waits | Outcome::Runs))
        {
            let gone = queries.asked.remove(oldest).id;
            queries.rows.remove(&gone);
            queries.unheard.remove(&gone);
        }
        self.tell_asked();
    }

    fn tell_asked(&mut self) {
        self.tell(&Event::Asked(self.queries.asked.clone()));
    }

    /// The pane with the databases in an agent's session, which opens beside it when there is none.
    fn show_database(&mut self, agent: Option<PaneId>, name: &str) -> Option<PaneId> {
        let near = agent.filter(|agent| self.state.panes.contains_key(agent)).or_else(|| self.state.focused())?;
        let panes = self.state.session(self.state.place(near)?.0)?.panes();
        let shown = panes.into_iter().find(|pane| self.state.panes[pane].content.kind() == Kind::Database);
        shown.or_else(|| {
            let (beside, side): (_, Side) = self.room_beside(near);
            let open =
                Open { kind: Some(Kind::Database), target: Some(name.to_owned()), background: true, ..Open::default() };
            self.split(Some(beside), side, false, open).ok()
        })
    }

    /// Answers the database pane.
    pub(crate) fn data(
        &mut self,
        root: PathBuf,
        on: Option<String>,
        action: Data,
    ) -> impl Future<Output = Result<Value>> + Send + use<> {
        let databases = self.queries.databases.clone();
        let decided = match action {
            Data::Decide { id, agrees } => {
                let word = self.queries.undecided.remove(&id);
                if let Some(asked) = self.queries.asked.iter_mut().find(|it| it.id == id && agrees) {
                    asked.outcome = Outcome::Runs;
                }
                self.tell_asked();
                Some(word.ok_or_else(|| anyhow!("it waits no more")).map(|word| word.send(agrees).is_ok()))
            }
            _ => None,
        };
        let rows = if let Data::Asked { id } = action { self.queries.rows.get(&id).cloned() } else { None };
        async move {
            let (project, on) = (of(root), on.as_deref());
            let named = || on.ok_or_else(|| anyhow!("which database?"));
            Ok(match action {
                Data::List => json!(databases.list(&project).await?),
                Data::Add { address } => json!(databases.add(&project, &address).await?),
                Data::Forget => json!(databases.forget(&project, named()?).await?),
                Data::OpenToAgents { is_open } => json!(databases.open_to_agents(&project, named()?, is_open).await?),
                Data::Tables { again } => json!(databases.tables(&project, on, again).await?),
                Data::Run { sql, from } => json!(databases.run(&project, on, &sql, from).await?),
                Data::Apply { statements } => json!(databases.apply(&project, on, &statements).await?),
                Data::Stop => json!(databases.stop(&project, on).await?),
                Data::Asked { .. } => match rows {
                    Some(rows) => json!(rows),
                    None => bail!("these rows are not kept any more"),
                },
                Data::Decide { .. } => json!(decided.transpose()?),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::sync::{oneshot, watch};
    use tokio::time::{Instant, sleep};

    use super::{ASKS_AGAIN_WITHIN, until_nobody_waits};

    #[tokio::test(start_paused = true)]
    async fn a_question_stays_as_long_as_an_agent_comes_back_for_it() {
        let ((_word, decided), (tell, told)) = (oneshot::channel(), watch::channel(None));
        let started = Instant::now();
        let agent = async {
            // It is told to ask again, does so, and then the user stops it.
            drop(told);
            sleep(ASKS_AGAIN_WITHIN / 2).await;
            let again = tell.subscribe();
            sleep(ASKS_AGAIN_WITHIN * 2).await;
            drop(again);
        };
        let (word, ()) = tokio::join!(until_nobody_waits(decided, &tell), agent);
        assert_eq!(word, None);
        assert_eq!(started.elapsed().as_secs(), (ASKS_AGAIN_WITHIN * 7 / 2).as_secs());

        let ((word, decided), (tell, _told)) = (oneshot::channel(), watch::channel(None));
        word.send(true).unwrap();
        assert_eq!(until_nobody_waits(decided, &tell).await, Some(true));
        assert!(started.elapsed() < ASKS_AGAIN_WITHIN * 7 / 2 + Duration::from_secs(1));
    }
}
