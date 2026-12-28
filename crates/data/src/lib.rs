//! A project's databases: where its own files say they are, what is in them, and what SQL answers there.
//!
//! The daemon holds the sessions with them. Nothing that leaves this crate has a password.

mod address;
pub mod answers;
mod complete;
mod found;
mod kept;
mod keychain;
mod page;
mod postgres;
pub mod sql;
mod sqlite;
pub mod written;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use casterm_proto::database::{Database, Rows, Table};

pub use self::address::{Address, Secret};
pub use self::complete::{Is, Suggestion, complete};
pub use self::found::is_sqlite;
use self::kept::Kept;

/// A project, and the folder in which Casterm keeps what the user says of its databases.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Project {
    pub root: PathBuf,
    pub folder: PathBuf,
}

/// The databases of every project, connected to as something is asked of them.
#[derive(Clone, Default)]
pub struct Databases {
    links: Arc<Mutex<HashMap<PathBuf, Vec<Arc<Link>>>>>,
}

/// One database, with the sessions there are with it.
struct Link {
    of: Database,
    address: Address,
    /// Whether the user added it, so that its password is in the keychain.
    is_added: bool,
    /// The user's session, in which what they set and began stays.
    own: tokio::sync::Mutex<Option<Session>>,
    /// One that changes nothing: it reads what there is, and runs what agents ask.
    looking: tokio::sync::Mutex<Option<Session>>,
    known: Mutex<Option<Arc<Known>>>,
    stop: Mutex<Option<Stop>>,
    used: Mutex<Instant>,
}

enum Session {
    Postgres(Box<postgres::Session>),
    Sqlite(sqlite::Session),
}

enum Known {
    Postgres(postgres::Known),
    Sqlite(Arc<sqlite::Known>),
}

enum Stop {
    Postgres(Box<postgres::Stop>),
    Sqlite(Arc<rusqlite::InterruptHandle>),
}

/// A session nobody has used for this long ends.
const IDLE: Duration = Duration::from_secs(15 * 60);

fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(|broken| broken.into_inner())
}

impl Databases {
    /// The databases a project names, and those the user added, as its files say it now.
    pub async fn list(&self, project: &Project) -> Result<Vec<Database>> {
        Ok(self.look_up(project).await?.iter().map(|link| link.of.clone()).collect())
    }

    async fn look_up(&self, project: &Project) -> Result<Vec<Arc<Link>>> {
        let looked = project.clone();
        let (kept, found) =
            tokio::task::spawn_blocking(move || (Kept::read(&looked.folder), found::find(&looked.root))).await?;
        let kept = kept?;
        let own = kept.added.iter().filter_map(|added| Some((added.name.clone(), added.address()?, Vec::new(), true)));
        let named = found.into_iter().map(|found| (found.name, found.address, found.from, false));
        let mut links = lock(&self.links);
        let before = links.remove(&project.root).unwrap_or_default();
        let mut now: Vec<Arc<Link>> = Vec::new();
        for (name, address, from, is_added) in own.chain(named) {
            // What the user added goes before what has its name.
            if now.iter().any(|link| link.of.name == name) {
                continue;
            }
            let is_open_to_agents = kept.open_to_agents.contains(&name);
            let (engine, shown) = (address.engine(), address.to_string());
            let of = Database { name, engine, address: shown, from, is_open_to_agents };
            // One that is as it was keeps its sessions.
            let known = before.iter().find(|link| link.of == of && link.address == address);
            now.push(known.cloned().unwrap_or_else(|| Arc::new(Link::new(of, address, is_added))));
        }
        links.insert(project.root.clone(), now.clone());
        Ok(now)
    }

    /// A database by its name, or the only one there is without it.
    async fn link(&self, project: &Project, name: Option<&str>) -> Result<Arc<Link>> {
        let find = |links: &[Arc<Link>]| match name {
            Some(name) => links.iter().find(|link| link.of.name.eq_ignore_ascii_case(name)).cloned(),
            None if links.len() == 1 => links.first().cloned(),
            None => None,
        };
        let known = lock(&self.links).get(&project.root).and_then(|links| find(links));
        if let Some(link) = known {
            return Ok(link);
        }
        let links = self.look_up(project).await?;
        find(&links).ok_or_else(|| {
            let names = links.iter().map(|link| link.of.name.as_str()).collect::<Vec<_>>().join(", ");
            match name {
                _ if links.is_empty() => anyhow!(
                    "no file of this project names a database: neither .env nor Compose, Drizzle, Prisma or Supabase"
                ),
                Some(name) => anyhow!("there is no database {name}, but {names}"),
                None => anyhow!("say which database is meant: {names}"),
            }
        })
    }

    /// What a database is called and where it is.
    pub async fn named(&self, project: &Project, name: Option<&str>) -> Result<Database> {
        Ok(self.link(project, name).await?.of.clone())
    }

    /// The tables and views of a database, read again when asked to.
    pub async fn tables(&self, project: &Project, name: Option<&str>, again: bool) -> Result<Vec<Table>> {
        let link = self.link(project, name).await?;
        if again {
            lock(&link.known).take();
        }
        Ok(link.known().await?.tables().to_vec())
    }

    /// Runs a statement of the user's, and answers with a page of its rows.
    pub async fn run(&self, project: &Project, name: Option<&str>, statement: &str, from: u64) -> Result<Rows> {
        let (statement, link) = (sql::only(statement)?, self.link(project, name).await?);
        // Without it a statement runs all the same, but nothing says what its rows are from.
        let known = link.known().await.unwrap_or_else(|_| link.nothing());
        let mut own = link.own.lock().await;
        let session = link.session(&mut own, false).await?;
        *lock(&link.stop) = Some(session.stop());
        let ran = match (session, &*known) {
            (Session::Postgres(session), Known::Postgres(known)) => session.run(statement, from, known).await,
            (Session::Sqlite(session), Known::Sqlite(known)) => session.run(statement, from, known.clone()).await,
            _ => bail!("the database became another one"),
        };
        lock(&link.stop).take();
        if matches!(sql::verb(statement).as_str(), "CREATE" | "ALTER" | "DROP") {
            lock(&link.known).take();
        }
        link.clone().rest_soon();
        ran
    }

    /// Runs a statement that only looks, where the database lets it change nothing.
    pub async fn look(&self, project: &Project, name: Option<&str>, statement: &str) -> Result<Rows> {
        let (statement, link) = (sql::only(statement)?, self.link(project, name).await?);
        ensure!(sql::only_looks(statement), "this may change the database");
        let known = link.known().await.unwrap_or_else(|_| link.nothing());
        let mut looking = link.looking.lock().await;
        let ran = match (link.session(&mut looking, true).await?, &*known) {
            (Session::Postgres(session), Known::Postgres(known)) => session.look(statement, 0, known).await,
            (Session::Sqlite(session), Known::Sqlite(known)) => session.run(statement, 0, known.clone()).await,
            _ => bail!("the database became another one"),
        };
        link.clone().rest_soon();
        ran
    }

    /// Makes changes that each are to one row, or none of them where one fails.
    pub async fn apply(&self, project: &Project, name: Option<&str>, statements: &[String]) -> Result<()> {
        let link = self.link(project, name).await?;
        let mut own = link.own.lock().await;
        let applied = match link.session(&mut own, false).await? {
            Session::Postgres(session) => session.apply(statements).await,
            Session::Sqlite(session) => session.apply(statements).await,
        };
        link.clone().rest_soon();
        applied
    }

    /// Ends what the user has running in a database.
    pub async fn stop(&self, project: &Project, name: Option<&str>) -> Result<()> {
        let link = self.link(project, name).await?;
        let stop = lock(&link.stop).take();
        match stop {
            Some(Stop::Postgres(stop)) => stop.stop().await,
            Some(Stop::Sqlite(stop)) => {
                stop.interrupt();
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Adds a database by its address, whose password goes to the keychain, and gives its name.
    pub async fn add(&self, project: &Project, address: &str) -> Result<String> {
        let (at, address) = (project.clone(), address.to_owned());
        let name = tokio::task::spawn_blocking(move || {
            let mut kept = Kept::read(&at.folder)?;
            let name = kept.add(&address, &at.root)?;
            kept.write(&at.folder).map(|()| name)
        });
        let name = name.await??;
        self.look_up(project).await?;
        Ok(name)
    }

    /// Forgets a database the user added, with its password.
    pub async fn forget(&self, project: &Project, name: &str) -> Result<()> {
        self.keep(project, name, Kept::forget).await
    }

    /// Lets agents change a database without asking, or no longer.
    pub async fn open_to_agents(&self, project: &Project, name: &str, is_open: bool) -> Result<()> {
        self.keep(project, name, move |kept, name| {
            kept.open_to_agents.retain(|it| it != name);
            kept.open_to_agents.extend(is_open.then(|| name.to_owned()));
        })
        .await
    }

    async fn keep(
        &self,
        project: &Project,
        name: &str,
        change: impl FnOnce(&mut Kept, &str) + Send + 'static,
    ) -> Result<()> {
        let (folder, name) = (project.folder.clone(), name.to_owned());
        tokio::task::spawn_blocking(move || {
            let mut kept = Kept::read(&folder)?;
            change(&mut kept, &name);
            kept.write(&folder)
        })
        .await??;
        self.look_up(project).await?;
        Ok(())
    }
}

impl Link {
    fn new(of: Database, address: Address, is_added: bool) -> Self {
        Self {
            of,
            address,
            is_added,
            own: tokio::sync::Mutex::default(),
            looking: tokio::sync::Mutex::default(),
            known: Mutex::default(),
            stop: Mutex::default(),
            used: Mutex::new(Instant::now()),
        }
    }

    /// The session in a place, begun anew when there is none or the server ended it.
    async fn session<'a>(&self, place: &'a mut Option<Session>, only_looks: bool) -> Result<&'a Session> {
        *lock(&self.used) = Instant::now();
        if place.as_ref().is_none_or(Session::is_closed) {
            *place = Some(self.connect(only_looks).await?);
        }
        place.as_ref().ok_or_else(|| anyhow!("there is no session"))
    }

    async fn connect(&self, only_looks: bool) -> Result<Session> {
        match &self.address {
            Address::Sqlite(file) => Ok(Session::Sqlite(sqlite::Session::connect(file, only_looks).await?)),
            Address::Postgres(server) => {
                let mut server = server.clone();
                if self.is_added && server.password.is_none() {
                    let address = self.of.address.clone();
                    server.password = tokio::task::spawn_blocking(move || keychain::password(&address)).await?;
                }
                Ok(Session::Postgres(Box::new(postgres::Session::connect(&server).await?)))
            }
        }
    }

    /// What there is in the database, as it was when that was asked first.
    async fn known(self: &Arc<Self>) -> Result<Arc<Known>> {
        if let Some(known) = lock(&self.known).clone() {
            return Ok(known);
        }
        let mut looking = self.looking.lock().await;
        // Somebody else may have asked meanwhile.
        if let Some(known) = lock(&self.known).clone() {
            return Ok(known);
        }
        let known = match self.session(&mut looking, true).await? {
            Session::Postgres(session) => Known::Postgres(session.known().await?),
            Session::Sqlite(session) => Known::Sqlite(Arc::new(session.known().await?)),
        };
        let known = Arc::new(known);
        *lock(&self.known) = Some(known.clone());
        self.clone().rest_soon();
        Ok(known)
    }

    fn nothing(&self) -> Arc<Known> {
        Arc::new(match self.address {
            Address::Postgres(_) => Known::Postgres(postgres::Known::default()),
            Address::Sqlite(_) => Known::Sqlite(Arc::default()),
        })
    }

    /// Ends the sessions once nobody has used them for a while.
    fn rest_soon(self: Arc<Self>) {
        let last = *lock(&self.used);
        tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            if *lock(&self.used) == last {
                self.own.lock().await.take();
                self.looking.lock().await.take();
            }
        });
    }
}

impl Session {
    fn is_closed(&self) -> bool {
        matches!(self, Self::Postgres(session) if session.is_closed())
    }

    fn stop(&self) -> Stop {
        match self {
            Self::Postgres(session) => Stop::Postgres(Box::new(session.stop())),
            Self::Sqlite(session) => Stop::Sqlite(session.stop()),
        }
    }
}

impl Known {
    fn tables(&self) -> &[Table] {
        match self {
            Self::Postgres(known) => &known.tables,
            Self::Sqlite(tables) => tables,
        }
    }
}

#[cfg(test)]
mod tests;
