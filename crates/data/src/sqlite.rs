//! A session with a SQLite file.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use casterm_proto::database::{Column, Rows, Table};
use rusqlite::types::ValueRef;
use rusqlite::{Connection, InterruptHandle, OpenFlags};

use crate::page::{self, Page};
use crate::sql;

#[derive(Clone)]
pub struct Session {
    connection: Arc<Mutex<Connection>>,
    stop: Arc<InterruptHandle>,
}

pub type Known = Vec<Table>;

/// How long to wait for a program that writes to the file.
const WAITS_FOR: Duration = Duration::from_secs(5);
/// What there is of a value that is no text.
const MOST_BYTES: usize = 64;
/// Tells the rows of a table apart that has no key of its own.
pub const ROW_ID: &str = "rowid";

impl Session {
    pub async fn connect(file: &Path, only_looks: bool) -> Result<Self> {
        let file = file.to_owned();
        let open = move || {
            ensure!(file.is_file(), "{} is gone", file.display());
            let access = if only_looks { OpenFlags::SQLITE_OPEN_READ_ONLY } else { OpenFlags::SQLITE_OPEN_READ_WRITE };
            let connection = Connection::open_with_flags(&file, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
            connection.busy_timeout(WAITS_FOR)?;
            // A program that relies on them turns them on itself, so whoever changes rows here should too.
            connection.pragma_update(None, "foreign_keys", true)?;
            let stop = Arc::new(connection.get_interrupt_handle());
            Ok(Self { connection: Arc::new(Mutex::new(connection)), stop })
        };
        tokio::task::spawn_blocking(open).await?
    }

    pub fn stop(&self) -> Arc<InterruptHandle> {
        self.stop.clone()
    }

    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let connection = self.connection.clone();
        let work = move || work(&mut connection.lock().unwrap_or_else(|broken| broken.into_inner()));
        tokio::task::spawn_blocking(work).await?
    }

    pub async fn known(&self) -> Result<Known> {
        self.with(|connection| {
            let mut listed = connection.prepare(
                "SELECT name, type = 'view' FROM sqlite_schema WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite\\_%'
                 ESCAPE '\\' ORDER BY name COLLATE NOCASE",
            )?;
            let named = listed.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let named: Vec<(String, bool)> = named.collect::<Result<_, _>>()?;
            named.into_iter().map(|(name, is_view)| table(connection, name, is_view)).collect()
        })
        .await
    }

    /// Runs a statement and answers with a page of its rows, of those that have any.
    pub async fn run(&self, statement: &str, from: u64, known: Arc<Known>) -> Result<Rows> {
        let statement = statement.to_owned();
        self.with(move |connection| {
            let started = Instant::now();
            let paged = sql::page(&statement, from, page::LENGTH as u64 + 1);
            // What is wrong is told of what was written, and not of the page around it.
            let plain = connection.prepare(&statement)?;
            let paged = if sql::has_pages(&statement) { connection.prepare(&paged).ok() } else { None };
            let has_pages = paged.is_some();
            let mut asked = paged.unwrap_or(plain);
            let only_looks = asked.readonly();
            let columns: Vec<(String, String)> = asked
                .columns()
                .map(|column| (column.name().to_owned(), column.decl_type().unwrap_or_default().to_lowercase()))
                .collect();
            let places: Vec<(Option<String>, Option<String>)> = asked
                .columns_with_metadata()
                .map(|column| (column.table_name().map(Into::into), column.origin_name().map(Into::into)))
                .collect();
            let mut page = Page::default();
            let mut rows = asked.query([])?;
            while let Some(row) = rows.next()? {
                let cells = (0..columns.len()).map(|at| Ok(row.get_ref(at)?)).collect::<Result<Vec<_>>>()?;
                page.push(cells.into_iter().map(text));
            }
            drop(rows);
            page.count = (!only_looks).then(|| connection.changes());
            Ok(page.finish(columns, has_pages, source(&places, &known), started))
        })
        .await
    }

    /// Makes changes that each are to one row, or none of them. In a transaction the user began they are a part of it,
    /// for the user to commit.
    pub async fn apply(&self, statements: &[String]) -> Result<()> {
        let statements = statements.to_owned();
        self.with(move |connection| {
            let transaction = connection.savepoint()?;
            for statement in &statements {
                let changed = transaction.execute(statement, []).with_context(|| statement.clone())?;
                if changed != 1 {
                    return Err(page::not_one(statement, changed as u64));
                }
            }
            Ok(transaction.commit()?)
        })
        .await
    }
}

fn table(connection: &Connection, name: String, is_view: bool) -> Result<Table> {
    let mut asked =
        connection.prepare("SELECT name, type, \"notnull\", dflt_value, pk, hidden FROM pragma_table_xinfo(?)")?;
    let columns = asked.query_map([&name], |row| {
        let (is_key, hidden): (i64, i64) = (row.get(4)?, row.get(5)?);
        Ok(Column {
            name: row.get(0)?,
            kind: row.get::<_, String>(1)?.to_lowercase(),
            is_nullable: !row.get::<_, bool>(2)? && is_key == 0,
            is_key: is_key > 0,
            is_given: row.get::<_, Option<String>>(3)?.is_some() || hidden > 1,
            refers_to: None,
        })
    })?;
    let mut columns: Vec<Column> = columns.collect::<Result<_, _>>()?;
    let mut keys = columns.iter_mut().filter(|column| column.is_key);
    match (keys.next(), keys.next()) {
        // Such a one is the row's own number.
        (Some(only), None) if only.kind == "integer" => only.is_given = true,
        (None, _) if !is_view => {
            let own = Column {
                name: ROW_ID.into(),
                kind: "integer".into(),
                is_nullable: false,
                is_key: true,
                is_given: true,
                refers_to: None,
            };
            columns.insert(0, own);
        }
        _ => {}
    }
    let mut asked = connection.prepare("SELECT \"from\", \"table\", \"to\" FROM pragma_foreign_key_list(?)")?;
    let mut keys = asked.query([&name])?;
    while let Some(key) = keys.next()? {
        let (own, table, column): (String, String, Option<String>) = (key.get(0)?, key.get(1)?, key.get(2)?);
        if let Some(own) = columns.iter_mut().find(|column| column.name.eq_ignore_ascii_case(&own)) {
            own.refers_to = Some(format!("{table}.{}", column.as_deref().unwrap_or("id")));
        }
    }
    Ok(Table { schema: "main".into(), name, is_view, columns })
}

/// The table all rows of an answer are from, if its key is among their columns.
fn source(places: &[(Option<String>, Option<String>)], known: &Known) -> Option<casterm_proto::database::Source> {
    let mut tables = places.iter().filter_map(|(table, _)| table.as_ref());
    let first = tables.next()?;
    let table = known.iter().find(|table| table.name == *first && !table.is_view)?;
    let name = |(_, column): &(_, Option<String>)| column.clone();
    tables.all(|table| table == first).then(|| page::source(table, places.iter().map(name).collect())).flatten()
}

fn text(value: ValueRef) -> Option<String> {
    Some(match value {
        ValueRef::Null => return None,
        ValueRef::Integer(number) => number.to_string(),
        ValueRef::Real(number) => format!("{number:?}"),
        ValueRef::Text(text) => String::from_utf8_lossy(text).into_owned(),
        ValueRef::Blob(bytes) => {
            let shown: String = bytes.iter().take(MOST_BYTES).map(|byte| format!("{byte:02x}")).collect();
            if bytes.len() > MOST_BYTES {
                format!("x'{shown}…' ({} bytes)", bytes.len())
            } else {
                format!("x'{shown}'")
            }
        }
    })
}
