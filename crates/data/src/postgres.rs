//! A session with a Postgres server. It answers in text, as people read it, so no type has to be known.

use std::collections::{HashMap, HashSet};
use std::pin::pin;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, ensure};
use casterm_proto::database::{Column, Rows, Source, Table};
use futures::TryStreamExt;
use native_tls::TlsConnector;
use postgres_native_tls::MakeTlsConnector;
use tokio_postgres::config::SslMode;
use tokio_postgres::error::{ErrorPosition, SqlState};
use tokio_postgres::types::{Kind, Type};
use tokio_postgres::{CancelToken, Client, Config, Error, SimpleQueryMessage};

use crate::address::{Server, Tls};
use crate::page::{self, Page};
use crate::sql;

pub struct Session {
    client: Client,
    tls: MakeTlsConnector,
}

/// What there is in the database, with the numbers the server has for it.
#[derive(Default)]
pub struct Known {
    pub tables: Vec<Table>,
    /// The place of a table by its number, and of its columns by theirs.
    places: HashMap<u32, (usize, HashMap<i16, usize>)>,
}

const CONNECTS_WITHIN: Duration = Duration::from_secs(8);

/// Of everything a role may see, without what belongs to the server.
const TABLES: &str = "SELECT c.oid, n.nspname, c.relname, c.relkind IN ('v', 'm')
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE c.relkind IN ('r', 'p', 'v', 'm', 'f') AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
ORDER BY n.nspname = 'public' DESC, n.nspname, c.relname";
const COLUMNS: &str = "SELECT a.attrelid, a.attnum, a.attname, format_type(a.atttypid, a.atttypmod), NOT a.attnotnull,
  a.atthasdef OR a.attidentity <> ''
FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace
WHERE a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
  AND n.nspname !~ '^pg_' AND n.nspname <> 'information_schema'
ORDER BY a.attrelid, a.attnum";
/// Primary keys, and what foreign ones refer to, a row for each of their columns.
const KEYS: &str = "SELECT k.conrelid, u.own, k.contype = 'p', f.relname, a.attname
FROM pg_constraint k CROSS JOIN LATERAL unnest(k.conkey, k.confkey) AS u (own, other)
LEFT JOIN pg_class f ON f.oid = k.confrelid
LEFT JOIN pg_attribute a ON a.attrelid = k.confrelid AND a.attnum = u.other
WHERE k.contype IN ('p', 'f')";

impl Session {
    pub async fn connect(server: &Server) -> Result<Self> {
        let mut config = Config::new();
        config.host(&server.host).port(server.port).user(&server.user).dbname(&server.database);
        config.application_name("Casterm").connect_timeout(CONNECTS_WITHIN).ssl_mode(match server.tls {
            Tls::Never => SslMode::Disable,
            Tls::IfOffered => SslMode::Prefer,
            Tls::Encrypted | Tls::Verified => SslMode::Require,
        });
        if let Some(password) = &server.password {
            config.password(password.reveal());
        }
        if let Some(options) = &server.options {
            config.options(options);
        }
        // As Postgres's own clients have it, only an address that asks for it says whom to trust.
        let trusts = server.tls != Tls::Verified;
        let tls = TlsConnector::builder()
            .danger_accept_invalid_certs(trusts)
            .danger_accept_invalid_hostnames(trusts)
            .build()?;
        let tls = MakeTlsConnector::new(tls);
        let connecting = tokio::time::timeout(CONNECTS_WITHIN, config.connect(tls.clone())).await;
        let place = format!("{}:{}", server.host, server.port);
        let connected = connecting.with_context(|| format!("{place} does not answer"))?;
        let (client, connection) = connected.map_err(|error| match error.as_db_error() {
            Some(said) => anyhow!("{}", said.message()),
            None if server.password.is_none() && error.to_string().contains("password") => {
                anyhow!("{} needs a password there, which no file of the project names", server.user)
            }
            None if refuses(&error) => anyhow!("nothing runs at {place}"),
            None => anyhow!("cannot connect to {place}: {}", root_of(&error)),
        })?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(Self { client, tls })
    }

    pub fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    pub fn stop(&self) -> Stop {
        Stop { token: self.client.cancel_token(), tls: self.tls.clone() }
    }

    pub async fn known(&self) -> Result<Known> {
        let mut known = Known::default();
        for row in self.texts(TABLES).await? {
            let [Some(id), Some(schema), Some(name), Some(is_view)] = &row[..] else { continue };
            let table =
                Table { schema: schema.clone(), name: name.clone(), is_view: is_view == "t", columns: Vec::new() };
            known.places.insert(id.parse()?, (known.tables.len(), HashMap::new()));
            known.tables.push(table);
        }
        for row in self.texts(COLUMNS).await? {
            let [Some(table), Some(number), Some(name), Some(kind), Some(is_nullable), Some(is_given)] = &row[..]
            else {
                continue;
            };
            let Some((table, columns)) = known.places.get_mut(&table.parse()?) else { continue };
            let of_table = &mut known.tables[*table].columns;
            columns.insert(number.parse()?, of_table.len());
            of_table.push(Column {
                name: name.clone(),
                kind: kind.clone(),
                is_nullable: is_nullable == "t",
                is_key: false,
                is_given: is_given == "t",
                refers_to: None,
            });
        }
        for row in self.texts(KEYS).await? {
            let [Some(table), Some(number), Some(is_key), other, column] = &row[..] else { continue };
            let Some((table, columns)) = known.places.get(&table.parse()?) else { continue };
            let Some(place) = columns.get(&number.parse()?) else { continue };
            let own = &mut known.tables[*table].columns[*place];
            own.is_key |= is_key == "t";
            if let (Some(other), Some(column)) = (other, column) {
                own.refers_to = Some(format!("{other}.{column}"));
            }
        }
        Ok(known)
    }

    async fn texts(&self, sql: &str) -> Result<Vec<Vec<Option<String>>>> {
        let messages = self.client.simple_query(sql).await.map_err(|error| told(&error, sql))?;
        let rows = messages.into_iter().filter_map(|message| match message {
            SimpleQueryMessage::Row(row) => Some((0..row.len()).map(|at| row.get(at).map(str::to_owned)).collect()),
            _ => None,
        });
        Ok(rows.collect())
    }

    /// Runs a statement in a transaction that the server lets change nothing, whatever the statement calls.
    pub async fn look(&self, statement: &str, from: u64, known: &Known) -> Result<Rows> {
        // One that was given up may have left its own open. What it reads is set apart before it runs, after which
        // nothing in it can ask for more.
        self.client.batch_execute("ROLLBACK; BEGIN READ ONLY; SET LOCAL statement_timeout = '60s'; SELECT 1").await?;
        let looked = self.run(statement, from, known).await;
        self.client.batch_execute("ROLLBACK").await?;
        looked
    }

    /// Runs a statement and answers with a page of its rows, of those that have any.
    pub async fn run(&self, statement: &str, from: u64, known: &Known) -> Result<Rows> {
        let started = Instant::now();
        ensure!(!sql::copies_here(statement), "COPY to and from STDIN and STDOUT is for psql, which has a file for it");
        let described = match self.client.prepare(statement).await {
            Ok(described) => Some(described),
            // Between here and the server may be one that hands out connections, and mixes up what is prepared in them.
            Err(error) if is_mixed_up(&error) => None,
            Err(error) => return Err(told(&error, statement)),
        };
        let paged = sql::page(statement, from, page::LENGTH as u64 + 1);
        let has_pages = sql::has_pages(statement) && self.client.prepare(&paged).await.is_ok();
        let columns = described.as_ref().map(|described| described.columns()).unwrap_or_default();
        let is_flag: Vec<bool> = columns.iter().map(|column| *column.type_() == Type::BOOL).collect();
        let mut page = Page::default();
        let mut names: Vec<String> = Vec::new();
        let asked = if has_pages { &paged } else { statement };
        let answer = self.client.simple_query_raw(asked).await.map_err(|error| told(&error, statement))?;
        let mut answer = pin!(answer);
        while let Some(message) = answer.try_next().await.map_err(|error| told(&error, statement))? {
            match message {
                SimpleQueryMessage::RowDescription(columns) => {
                    names = columns.iter().map(|column| column.name().to_owned()).collect();
                }
                SimpleQueryMessage::Row(row) => {
                    let cell = |at: usize| match row.get(at)? {
                        "t" if is_flag.get(at) == Some(&true) => Some("true".into()),
                        "f" if is_flag.get(at) == Some(&true) => Some("false".into()),
                        text => Some(text.into()),
                    };
                    page.push((0..row.len()).map(cell));
                }
                SimpleQueryMessage::CommandComplete(count) => page.count = Some(count),
                _ => {}
            }
        }
        let kind = |at: usize| columns.get(at).map(|column| kind_of(column.type_())).unwrap_or_default();
        let named = names.into_iter().enumerate().map(|(at, name)| (name, kind(at))).collect();
        let source = known.source(columns);
        Ok(page.finish(named, has_pages, source, started))
    }

    /// Makes changes that each are to one row, or none of them. In a transaction the user began they are a part of it,
    /// for the user to commit.
    pub async fn apply(&self, statements: &[String]) -> Result<()> {
        // Only the first statement of a transaction is as old as that.
        let began = self.texts("SELECT now() < statement_timestamp()").await?;
        let is_inside = began.first().is_some_and(|row| row[0].as_deref() == Some("t"));
        let [begin, commit, undo] = if is_inside {
            ["SAVEPOINT casterm", "RELEASE SAVEPOINT casterm", "ROLLBACK TO SAVEPOINT casterm"]
        } else {
            ["BEGIN", "COMMIT", "ROLLBACK"]
        };
        self.client.batch_execute(begin).await.map_err(|error| told(&error, ""))?;
        for statement in statements {
            let done = self.client.simple_query(statement).await.map_err(|error| told(&error, statement));
            let changed = done.map(|messages| {
                messages.iter().find_map(|message| match message {
                    SimpleQueryMessage::CommandComplete(count) => Some(*count),
                    _ => None,
                })
            });
            let failed = match changed {
                Ok(Some(1)) => continue,
                Ok(count) => page::not_one(statement, count.unwrap_or(0)),
                Err(error) => error,
            };
            self.client.batch_execute(undo).await?;
            return Err(failed);
        }
        self.client.batch_execute(commit).await.map_err(|error| told(&error, ""))
    }
}

impl Known {
    /// The table all rows of an answer are from, if its key is among their columns.
    fn source(&self, columns: &[tokio_postgres::Column]) -> Option<Source> {
        let ids: HashSet<u32> = columns.iter().filter_map(tokio_postgres::Column::table_oid).collect();
        let [id] = ids.into_iter().collect::<Vec<_>>()[..] else { return None };
        let (table, places) = self.places.get(&id)?;
        let table = &self.tables[*table];
        let name = |column: &tokio_postgres::Column| {
            let place = places.get(&column.column_id()?)?;
            (column.table_oid() == Some(id)).then(|| table.columns[*place].name.clone())
        };
        page::source(table, columns.iter().map(name).collect())
    }
}

/// Ends what a session is doing.
pub struct Stop {
    token: CancelToken,
    tls: MakeTlsConnector,
}

impl Stop {
    pub async fn stop(self) -> Result<()> {
        Ok(self.token.cancel_query(self.tls).await?)
    }
}

fn kind_of(kind: &Type) -> String {
    match kind.kind() {
        Kind::Array(of) => format!("{}[]", kind_of(of)),
        _ => kind.name().to_owned(),
    }
}

fn is_mixed_up(error: &Error) -> bool {
    let codes = [SqlState::DUPLICATE_PSTATEMENT, SqlState::INVALID_SQL_STATEMENT_NAME];
    error.code().is_some_and(|code| codes.contains(code))
}

/// What the server said is wrong with a statement, and where in it.
fn told(error: &Error, statement: &str) -> anyhow::Error {
    let Some(said) = error.as_db_error() else { return anyhow!("{}", root_of(error)) };
    let line = said.position().and_then(|position| match position {
        ErrorPosition::Original(at) => Some(statement.chars().take(*at as usize).filter(|c| *c == '\n').count() + 1),
        ErrorPosition::Internal { .. } => None,
    });
    let mut words = said.message().to_owned();
    if let Some(line) = line.filter(|line| *line > 1) {
        words.push_str(&format!(", in line {line}"));
    }
    for more in [said.detail(), said.hint()].into_iter().flatten() {
        words.push_str(&format!("\n{more}"));
    }
    anyhow!(words)
}

/// The causes of an error, the one behind all others at the end.
fn causes(error: &Error) -> impl Iterator<Item = &(dyn std::error::Error + 'static)> {
    std::iter::successors(std::error::Error::source(error), |cause| cause.source())
}

fn refuses(error: &Error) -> bool {
    let is_refused = |cause: &std::io::Error| cause.kind() == std::io::ErrorKind::ConnectionRefused;
    causes(error).any(|cause| cause.downcast_ref().is_some_and(is_refused))
}

/// The cause behind an error that only says where it happened.
fn root_of(error: &Error) -> String {
    causes(error).last().map_or_else(|| error.to_string(), ToString::to_string)
}
