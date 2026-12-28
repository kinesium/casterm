//! The databases a project names in its own files, with what lets one in.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use casterm_proto::paths;
use regex::Regex;
use serde_json::Value;

use crate::address::{Address, PORT, Server, Tls};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// What it is asked for by, which is no other one's name.
    pub name: String,
    pub address: Address,
    /// The files that name it, such as `.env (DATABASE_URL)`.
    pub from: Vec<String>,
}

type Variables = BTreeMap<String, String>;

/// How deep below the root is looked, and what is not looked into.
const DEPTH: usize = 4;
const SKIPPED: [&str; 11] =
    ["node_modules", "target", "dist", "build", "bin", "obj", "vendor", "venv", "Pods", "__pycache__", "DerivedData"];
/// A project with more files than this keeps them as its data.
const MOST_FILES: usize = 12;

/// The files with variables, those that win in most frameworks first.
const VARIABLES: [&str; 4] = [".env.local", ".env.development.local", ".env.development", ".env"];
const NO_VARIABLES: [&str; 7] = ["example", "sample", "template", "dist", "defaults", "vault", "schema"];

static URL: LazyLock<Regex> = LazyLock::new(|| pattern(r#"\burl\s*[:=]\s*["'`]([^"'`]+)["'`]"#));
static CREDENTIALS: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?s)dbCredentials\s*:\s*\{(.*?)\}"));
static PAIRS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r#""[^"]*(?i:host|data ?source|filename)\s*=(?:[^"\\]|\\.)*""#));

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Every database a project names, the nearest to its root first.
pub fn find(root: &Path) -> Vec<Found> {
    let mut folders = vec![root.to_owned()];
    if paths::is_project(root) {
        collect(root, DEPTH, &mut folders);
    }
    let mut looking = Looking { root, services: Vec::new(), found: Vec::new() };
    let composed: Vec<_> = folders.iter().flat_map(|folder| looking.composed(folder)).collect();
    for folder in &folders {
        looking.variables(folder);
        looking.configured(folder);
    }
    composed.into_iter().for_each(|(address, from)| looking.add(address, from));
    folders.iter().for_each(|folder| looking.files(folder));
    named(looking.found)
}

fn collect(folder: &Path, depth: usize, folders: &mut Vec<PathBuf>) {
    let Some(depth) = depth.checked_sub(1) else { return };
    let mut inside: Vec<PathBuf> = entries(folder).filter(|path| path.is_dir()).collect();
    inside.sort();
    for folder in inside {
        let name = name_of(&folder);
        if !name.starts_with('.') && !SKIPPED.contains(&name.as_str()) {
            folders.push(folder.clone());
            collect(&folder, depth, folders);
        }
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path())
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Gives each a name of its own: its database's, and for those that share one what tells them apart.
fn named(mut found: Vec<Found>) -> Vec<Found> {
    for at in 0..found.len() {
        let (before, rest) = found.split_at_mut(at);
        let own = &mut rest[0];
        let is_taken = |name: &str| before.iter().any(|other| other.name == name);
        if !is_taken(&own.name) {
            continue;
        }
        let user = if let Address::Postgres(server) = &own.address { Some(&server.user) } else { None };
        let as_user = user.map(|user| format!("{} as {user}", own.name));
        let from = own.from.first().map(|from| format!("{} in {from}", own.name));
        let numbered = (2..).map(|number| format!("{} {number}", own.name));
        let free = as_user.into_iter().chain(from).chain(numbered).find(|name| !is_taken(name));
        own.name = free.unwrap_or_default();
    }
    found
}

/// A service of a Compose file that other devices reach at a port of this computer.
struct Service {
    name: String,
    port: u16,
    published: u16,
}

struct Looking<'a> {
    root: &'a Path,
    services: Vec<Service>,
    found: Vec<Found>,
}

impl Looking<'_> {
    fn add(&mut self, address: Address, from: String) {
        let address = self.seen_from_here(address);
        match self.found.iter_mut().find(|known| known.address.is_same(&address)) {
            Some(known) => {
                if !known.from.contains(&from) {
                    known.from.push(from);
                }
                if known.address.password().is_none() {
                    known.address = address;
                }
            }
            None => self.found.push(Found { name: address.name(), address, from: vec![from] }),
        }
    }

    /// An address as it is from outside the containers, in which services go by their names.
    fn seen_from_here(&self, address: Address) -> Address {
        let Address::Postgres(server) = address else { return address };
        let is_service = |it: &&Service| it.name == server.host && it.port == server.port;
        match self.services.iter().find(is_service) {
            Some(service) => Address::Postgres(Server { host: "localhost".into(), port: service.published, ..server }),
            None => Address::Postgres(server),
        }
    }

    fn short(&self, path: &Path) -> String {
        path.strip_prefix(self.root).unwrap_or(path).display().to_string()
    }

    /// The files of variables, in which an address may be under any name.
    fn variables(&mut self, folder: &Path) {
        let mut files: Vec<PathBuf> = entries(folder).filter(|path| is_of_variables(path)).collect();
        let rank = |path: &PathBuf| VARIABLES.iter().position(|name| *name == name_of(path)).unwrap_or(VARIABLES.len());
        files.sort_by_key(|path| (rank(path), path.clone()));
        for file in files {
            for (name, value) in read_variables(&file) {
                // Prisma takes a path from the folder of its schema.
                let places = [folder.to_owned(), folder.join("prisma")];
                let address = places.iter().find_map(|place| address_of(&name, &value, place));
                if let Some(address) = address {
                    self.add(address, format!("{} ({name})", self.short(&file)));
                }
            }
        }
    }

    /// What tools are told of the databases they work on.
    fn configured(&mut self, folder: &Path) {
        for file in entries(folder).filter(|path| path.is_file()) {
            let name = name_of(&file);
            let is_drizzle = name.starts_with("drizzle.config.");
            let is_prisma = name.ends_with(".prisma");
            let is_dotnet = name.starts_with("appsettings") && name.ends_with(".json");
            let is_supabase = name == "config.toml" && folder.file_name().is_some_and(|name| name == "supabase");
            if !(is_drizzle || is_prisma || is_dotnet || is_supabase) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            let from = self.short(&file);
            if is_supabase {
                self.supabase(&text, from);
            } else if is_dotnet {
                for pairs in PAIRS.find_iter(&text).filter_map(|it| serde_json::from_str::<String>(it.as_str()).ok()) {
                    if let Some(address) = Address::from_pairs(&pairs, folder) {
                        self.add(address, from.clone());
                    }
                }
            } else {
                for url in URL.captures_iter(&text) {
                    if let Some(address) = Address::read(&url[1], folder) {
                        self.add(address, from.clone());
                    }
                }
                if let Some(address) = CREDENTIALS.captures(&text).and_then(|it| credentials(&it[1], folder)) {
                    self.add(address, from);
                }
            }
        }
    }

    /// The database Supabase runs on this computer, whose password is always the same.
    fn supabase(&mut self, text: &str, from: String) {
        let Ok(config) = text.parse::<toml::Table>() else { return };
        let port = config.get("db").and_then(|db| db.get("port")).and_then(toml::Value::as_integer);
        let Some(port) = port.map_or(Some(54322), |port| u16::try_from(port).ok()) else { return };
        let address = Address::Postgres(Server::local(port, "postgres", Some("postgres"), "postgres"));
        let project = config.get("project_id").and_then(toml::Value::as_str).unwrap_or("supabase").to_owned();
        self.add(address, from);
        // They are all called postgres.
        if let Some(own) = self.found.last_mut().filter(|own| own.name == "postgres") {
            own.name = project;
        }
    }

    /// The databases of a folder's Compose files: those they run, and those they tell others of.
    fn composed(&mut self, folder: &Path) -> Vec<(Address, String)> {
        let mut files: Vec<PathBuf> = entries(folder).filter(|path| is_compose(path)).collect();
        // The one without a word between is the one that `docker compose` takes.
        files.sort_by_key(|path| (name_of(path).matches('.').count(), path.clone()));
        let own = read_variables(&folder.join(".env"));
        let mut found = Vec::new();
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            let Ok(compose) = serde_saphyr::from_str::<Value>(&text) else { continue };
            for (name, service) in compose["services"].as_object().into_iter().flatten() {
                let given = given(service, folder, &own);
                let ports = ports(&service["ports"], &own);
                let published = ports.iter().map(|(published, port)| (name.clone(), *port, *published));
                self.services.extend(published.map(|(name, port, published)| Service { name, port, published }));
                let from = format!("{} ({name})", self.short(&file));
                let image = service["image"].as_str().map(|image| expand(image, &own)).unwrap_or_default();
                if is_postgres(&image, &given)
                    && let Some((published, _)) = ports.iter().find(|(_, port)| *port == PORT)
                {
                    let user = given.get("POSTGRES_USER").map_or("postgres", String::as_str);
                    let database = given.get("POSTGRES_DB").map_or(user, String::as_str);
                    let password = given.get("POSTGRES_PASSWORD").map(String::as_str);
                    let server = Server::local(*published, user, password, database);
                    found.push((Address::Postgres(server), from.clone()));
                }
                let told = given.iter().filter_map(|(name, value)| address_of(name, value, folder));
                found.extend(told.map(|address| (address, from.clone())));
            }
        }
        found
    }

    /// Files that are databases themselves.
    fn files(&mut self, folder: &Path) {
        let is_named = |path: &PathBuf| {
            let ends =
                path.extension().is_some_and(|end| ["db", "db3", "sqlite", "sqlite3"].iter().any(|it| end == *it));
            ends && path.is_file()
        };
        let mut files: Vec<PathBuf> = entries(folder).filter(is_named).filter(|path| is_sqlite(path)).collect();
        files.sort();
        for file in files {
            let known = self.found.iter().filter(|it| matches!(it.address, Address::Sqlite(_))).count();
            if known < MOST_FILES {
                let from = self.short(&file);
                self.add(Address::Sqlite(file), from);
            }
        }
    }
}

/// Whether a file is a SQLite database, whatever it is called.
pub fn is_sqlite(path: &Path) -> bool {
    let mut start = [0; 16];
    let read = std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut start));
    read.is_ok() && &start == b"SQLite format 3\0"
}

fn is_of_variables(path: &Path) -> bool {
    let name = name_of(path);
    let is_one = name == ".env" || name.starts_with(".env.");
    is_one && path.is_file() && !NO_VARIABLES.iter().any(|word| name.contains(word))
}

fn is_compose(path: &Path) -> bool {
    let name = name_of(path);
    let is_named = ["compose.", "docker-compose."].iter().any(|start| name.starts_with(start));
    is_named && (name.ends_with(".yaml") || name.ends_with(".yml")) && path.is_file()
}

fn is_postgres(image: &str, given: &Variables) -> bool {
    let image = image.rsplit('/').next().unwrap_or_default().split([':', '@']).next().unwrap_or_default();
    ["postgres", "postgis", "timescale", "pgvector"].iter().any(|name| image.contains(name))
        || image.is_empty() && given.contains_key("POSTGRES_PASSWORD")
}

/// The address a variable holds, if it is one. A file could be anything, so its variable has to say what it is.
fn address_of(name: &str, value: &str, folder: &Path) -> Option<Address> {
    let says_so = ["DATABASE", "DB", "SQLITE", "SQL"].iter().any(|word| name.to_uppercase().contains(word));
    let is_server = value.starts_with("postgres");
    (says_so || is_server).then(|| Address::read(value, folder)).flatten()
}

/// The parts of an address in the object of a tool's settings, as far as they are written there.
fn credentials(text: &str, folder: &Path) -> Option<Address> {
    let variables: Variables = VARIABLES.iter().rev().flat_map(|name| read_variables(&folder.join(name))).collect();
    let value = |name: &str| {
        let written =
            Regex::new(&format!(r#"\b{name}\s*:\s*(?:["'`]([^"'`]*)["'`]|process\.env\.(\w+)|(\d+))"#)).ok()?;
        let found = written.captures(text)?;
        let variable = || variables.get(found.get(2)?.as_str()).cloned();
        found.get(1).or(found.get(3)).map(|it| it.as_str().to_owned()).or_else(variable)
    };
    let user = value("user").unwrap_or_else(|| "postgres".into());
    Some(Address::Postgres(Server {
        host: value("host")?,
        port: value("port").and_then(|port| port.parse().ok()).unwrap_or(PORT),
        password: value("password").map(crate::Secret::new),
        database: value("database")?,
        user,
        tls: Tls::default(),
        options: None,
    }))
}

/// What a service is given as its environment, by its files and then by itself.
fn given(service: &Value, folder: &Path, own: &Variables) -> Variables {
    let mut given = Variables::new();
    let files = match &service["env_file"] {
        Value::Array(files) => files.iter().collect(),
        Value::Null => Vec::new(),
        file => vec![file],
    };
    for file in files {
        if let Some(file) = file.as_str().or_else(|| file["path"].as_str()) {
            given.extend(read_variables(&folder.join(expand(file, own))));
        }
    }
    let mut give = |name: &str, value: &Value| {
        let value = match value {
            Value::String(value) => expand(value, own),
            // One without a value comes from where Compose runs.
            Value::Null => return drop(own.get(name).map(|value| given.insert(name.to_owned(), value.clone()))),
            value => value.to_string(),
        };
        given.insert(name.to_owned(), value);
    };
    match &service["environment"] {
        Value::Object(pairs) => pairs.iter().for_each(|(name, value)| give(name, value)),
        Value::Array(pairs) => {
            for pair in pairs.iter().filter_map(Value::as_str) {
                match pair.split_once('=') {
                    Some((name, value)) => give(name, &value.into()),
                    None => give(pair, &Value::Null),
                }
            }
        }
        _ => {}
    }
    given
}

/// The ports of this computer that lead into a container, each with the one it leads to.
fn ports(ports: &Value, own: &Variables) -> Vec<(u16, u16)> {
    let number = |value: &Value| match value {
        Value::Number(number) => number.as_u64().and_then(|port| u16::try_from(port).ok()),
        Value::String(text) => expand(text, own).parse().ok(),
        _ => None,
    };
    let one = |port: &Value| match port {
        Value::Object(port) => Some((number(port.get("published")?)?, number(port.get("target")?)?)),
        Value::String(port) => {
            let port = expand(port, own);
            let mut parts = port.trim_end_matches("/tcp").rsplit(':');
            let inside = parts.next()?.parse().ok()?;
            Some((parts.next()?.parse().ok()?, inside))
        }
        _ => None,
    };
    ports.as_array().into_iter().flatten().filter_map(one).collect()
}

fn read_variables(file: &Path) -> Variables {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut variables = Variables::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches("export ");
        let Some((name, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else { continue };
        let value = value.trim();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'' | '`')) => {
                let inside = &value[1..];
                let inside = &inside[..inside.find(quote).unwrap_or(inside.len())];
                if quote == '\'' { inside.to_owned() } else { expand(inside, &variables) }
            }
            // A comment comes after a space, or it is a part of a password.
            _ => expand(value.split(" #").next().unwrap_or_default().trim(), &variables),
        };
        variables.insert(name.trim().to_owned(), value);
    }
    variables
}

/// A text with the variables it names, as `$NAME`, `${NAME}` or `${NAME:-otherwise}`.
fn expand(text: &str, variables: &Variables) -> String {
    let mut expanded = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        expanded.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            expanded.push('$');
            rest = after;
        } else if let Some(end) = rest.strip_prefix('{').and_then(closing) {
            let inside = &rest[1..=end];
            let name = inside.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(inside.len());
            let (name, otherwise) = inside.split_at(name);
            let value = variables.get(name).filter(|value| !(value.is_empty() && otherwise.starts_with(':')));
            let otherwise = otherwise.trim_start_matches(':').strip_prefix('-');
            expanded.push_str(&value.cloned().or_else(|| Some(expand(otherwise?, variables))).unwrap_or_default());
            rest = &rest[end + 2..];
        } else {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            let name = &rest[..end];
            match variables.get(name) {
                Some(value) => expanded.push_str(value),
                // Whoever has a dollar in a password rarely thinks of variables.
                None => {
                    expanded.push('$');
                    expanded.push_str(name);
                }
            }
            rest = &rest[end..];
        }
    }
    expanded.push_str(rest);
    expanded
}

/// Where the brace closes that was opened right before a text.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 1;
    text.char_indices()
        .find(|(_, c)| {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            depth == 0
        })
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        folder
    }

    /// Each database as its name, address, password and the files it is from.
    fn found(folder: &Path) -> Vec<(String, String, Option<String>, Vec<String>)> {
        let password = |it: &Found| it.address.password().map(|password| password.reveal().to_owned());
        find(folder).into_iter().map(|it| (it.name.clone(), it.address.to_string(), password(&it), it.from)).collect()
    }

    #[test]
    fn a_compose_file_and_the_variables_beside_it_are_one_database() {
        let compose = r#"
x-common: &common
  restart: always
services:
  db:
    <<: *common
    image: postgres:16-alpine
    environment:
      POSTGRES_USER: ${DB_USER:-shop}
      POSTGRES_PASSWORD: ${DB_PASSWORD}
      POSTGRES_DB: shop
    ports: ["127.0.0.1:${DB_PORT:-5442}:5432"]
  api:
    build: .
    environment:
      - DATABASE_URL=postgres://gateway:gate@db:5432/shop
      - REDIS_URL=redis://redis:6379
  cache:
    image: redis:7
    ports: ["6379:6379"]
"#;
        let env = "DB_PASSWORD='p$ss'\n# a comment\nexport DATABASE_URL=\"postgres://shop:p$ss@db:5432/shop\" # it\n";
        let project =
            project(&[("compose.yaml", compose), (".env", env), (".env.example", "DATABASE_URL=postgres://x/y")]);
        let found = found(project.path());
        assert_eq!(found.len(), 2, "{found:?}");
        let (name, address, password, from) = &found[0];
        assert_eq!((name.as_str(), address.as_str()), ("shop", "postgres://shop@localhost:5442/shop"));
        assert_eq!(
            (password.as_deref(), &from[..]),
            (Some("p$ss"), &[".env (DATABASE_URL)".into(), "compose.yaml (db)".into()][..])
        );
        let (name, address, password, from) = &found[1];
        assert_eq!((name.as_str(), address.as_str()), ("shop as gateway", "postgres://gateway@localhost:5442/shop"));
        assert_eq!((password.as_deref(), &from[..]), (Some("gate"), &["compose.yaml (api)".to_owned()][..]));
    }

    #[test]
    fn a_service_may_have_its_variables_in_a_file_and_its_port_in_parts() {
        let compose = "services:\n  postgres:\n    image: docker.io/timescale/timescaledb:latest-pg16\n    env_file: [db.env]\n    ports:\n      - target: 5432\n        published: \"5433\"\n";
        let project = project(&[
            ("infra/docker-compose.yml", compose),
            ("infra/db.env", "POSTGRES_USER=ts\nPOSTGRES_PASSWORD=1\n"),
        ]);
        let found = found(project.path());
        assert_eq!(found[0].1, "postgres://ts@localhost:5433/ts");
        assert_eq!((found[0].2.as_deref(), found[0].3[0].as_str()), (Some("1"), "infra/docker-compose.yml (postgres)"));
    }

    #[test]
    fn tools_say_where_their_database_is() {
        let drizzle = "export default { dbCredentials: { host: 'localhost', port: 5444, user: process.env.PG_USER, database: 'dz' } }";
        let project = project(&[
            ("supabase/config.toml", "project_id = \"fit\"\n[db]\nport = 54329\n"),
            ("drizzle.config.ts", drizzle),
            (".env", "PG_USER=dora\nDATABASE_URL=file:./dev.db\n"),
            ("prisma/schema.prisma", "datasource db {\n  provider = \"sqlite\"\n  url = env(\"DATABASE_URL\")\n}"),
            ("prisma/dev.db", "SQLite format 3\0"),
            (
                "api/appsettings.Development.json",
                "{ // why\n \"ConnectionStrings\": { \"Main\": \"Host=localhost;Port=5445;Database=net;Username=n;Password=q\" } }",
            ),
            ("data/notes.db", "no database"),
            ("node_modules/x/test.sqlite", "SQLite format 3\0"),
        ]);
        let mut found: Vec<_> = found(project.path()).into_iter().map(|(name, address, ..)| (name, address)).collect();
        found.sort();
        let file = paths::short(&project.path().join("prisma/dev.db"));
        let expected = [
            ("dev.db", file.as_str()),
            ("dz", "postgres://dora@localhost:5444/dz"),
            ("fit", "postgres://postgres@localhost:54329/postgres"),
            ("net", "postgres://n@localhost:5445/net"),
        ];
        assert_eq!(found, expected.map(|(name, address)| (name.to_owned(), address.to_owned())));
    }

    #[test]
    fn variables_are_expanded_as_compose_does() {
        let variables = Variables::from([("A".into(), "1".into()), ("EMPTY".into(), String::new())]);
        let expand = |text: &str| super::expand(text, &variables);
        assert_eq!(expand("$A-${A}-${B:-x${A}}-${B-y}-${EMPTY:-z}-${EMPTY-z}-$$A-${B:?no}"), "1-1-x1-y-z--$A-");
        assert_eq!((expand("pa$$word$"), expand("a$b")), ("pa$word$".into(), "a$b".into()));
    }
}
