//! What agents and the database pane ask of a project's databases. The user sees what agents ask, and what would change
//! something waits for their word.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use casterm_data::{Databases, Project, answers, sql};
use casterm_paper::Folder;
use casterm_proto::database::{Asked, Database, Outcome, Rows};
use casterm_proto::request::{Data, Kind, Open, Querying};
use casterm_proto::{Event, PaneId};
use serde_json::{Value, json};

use crate::asks::{Asked as Waiting, Asks};
use crate::core::{Answer, Core, now};
use crate::runs::project;

#[derive(Default)]
pub(crate) struct Queries {
    databases: Databases,
    /// What agents asked, the last one at the end, and the rows they got.
    pub asked: Vec<Asked>,
    rows: HashMap<u64, Rows>,
    last: u64,
    asks: Asks,
}

/// How many of them the pane shows.
const MOST_ASKED: usize = 40;
/// What an agent hears that has waited for the user as long as it may.
const UNDECIDED: &str = "This would change the database, and the user has not said yet whether it may.";

/// A project's databases, for which Casterm keeps what the user says where it has the project's other papers.
fn of(root: PathBuf) -> Project {
    let folder = Folder::of(&root).path().to_owned();
    Project { root, folder }
}

impl Core {
    /// Answers an agent, or whoever asks on the command line, for as long as they are there.
    pub(crate) fn database(
        &self,
        on: Option<String>,
        cwd: Option<PathBuf>,
        agent: Option<PaneId>,
        action: Querying,
        answer: Answer,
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
                    let asked = Self::then(&core, asks).await?;
                    Self::hear(&core, Self::asks_of_databases, asked, Duration::from_secs(timeout), UNDECIDED).await?
                }
            })
        };
        self.answer_while_heard(work, answer);
    }

    fn asks_of_databases(&mut self) -> &mut Asks {
        &mut self.queries.asks
    }

    /// Runs what an agent asks, once the user agrees where it changes something, and gives where the answer comes.
    fn agent_asks(&mut self, agent: Option<PaneId>, project: Project, database: &Database, sql: String) -> Waiting {
        let what = format!("{agent:?} {} {} {sql}", project.root.display(), database.name);
        if let Some(again) = self.queries.asks.again(&what) {
            return again;
        }
        self.queries.last += 1;
        let id = self.queries.last;
        let only_looks = sql::only_looks(&sql);
        let word = (!only_looks && !database.is_open_to_agents).then(|| self.queries.asks.wait(id));
        let (tells, asked) = self.queries.asks.begin(id, what);
        self.queries.asked.push(Asked {
            id,
            root: project.root.clone(),
            database: database.name.clone(),
            sql: sql.clone(),
            agent,
            since: now(),
            outcome: if word.is_some() { Outcome::Waits } else { Outcome::Runs },
        });
        let target = Some(database.name.clone());
        let shown = self.show_tool(agent, false, Open { kind: Some(Kind::Database), target, ..Open::default() });
        if word.is_some() {
            self.notify(shown, format!("An agent wants to change {}", database.name), sql.clone());
        }
        self.tell_asked();

        let (core, databases, name) = (self.messages.clone(), self.queries.databases.clone(), database.name.clone());
        self.runtime.spawn(async move {
            let word = match word {
                Some(decided) => tells.word(decided).await,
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
            tells.tell(id, answered, &core, Self::asks_of_databases).await;
        });
        asked
    }

    fn agent_got(&mut self, id: u64, outcome: Outcome, rows: Option<Rows>) {
        let queries = &mut self.queries;
        queries.asks.is_decided(id);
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
        }
        self.tell_asked();
    }

    fn tell_asked(&mut self) {
        self.tell(&Event::Asked(self.queries.asked.clone()));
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
                let decided = self.queries.asks.decide(id, agrees);
                if let Some(asked) = self.queries.asked.iter_mut().find(|it| it.id == id && agrees && decided.is_ok()) {
                    asked.outcome = Outcome::Runs;
                }
                self.tell_asked();
                Some(decided)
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
