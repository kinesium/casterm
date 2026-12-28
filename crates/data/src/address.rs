//! Where a database is, as projects write it down: a URL, a file, or the pairs .NET has.

use std::fmt;
use std::path::{Path, PathBuf};

use casterm_proto::database::Engine;
use casterm_proto::paths;
use percent_encoding::percent_decode_str;
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub enum Address {
    Postgres(Server),
    Sqlite(PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: Option<Secret>,
    pub database: String,
    pub tls: Tls,
    /// What the server is told besides, such as which of its branches is meant.
    pub options: Option<String>,
}

/// How sure a connection has to be, as `sslmode` says it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tls {
    Never,
    #[default]
    IfOffered,
    Encrypted,
    /// Encrypted, and with whom the address names.
    Verified,
}

/// A password, which nothing prints.
#[derive(Clone, PartialEq)]
pub struct Secret(String);

impl Secret {
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into())
    }

    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("…")
    }
}

pub const PORT: u16 = 5432;

impl Server {
    pub fn local(port: u16, user: &str, password: Option<&str>, database: &str) -> Self {
        let password = password.map(Secret::new);
        let (host, user, database) = ("localhost".into(), user.to_owned(), database.to_owned());
        Self { host, port, user, password, database, tls: Tls::default(), options: None }
    }

    /// Whether this is this computer, by whichever of its names.
    pub fn is_local(&self) -> bool {
        matches!(self.host.as_str(), "localhost" | "127.0.0.1" | "::1" | "[::1]" | "0.0.0.0")
            || self.host.starts_with('/')
    }
}

impl Address {
    /// Reads an address as a file in `folder` has it.
    pub fn read(text: &str, folder: &Path) -> Option<Self> {
        let text = text.trim();
        let scheme = text.split([':', '+']).next()?;
        if matches!(scheme, "postgres" | "postgresql") {
            return postgres(text).map(Self::Postgres);
        }
        let path = sqlite(text)?;
        path.into_iter().map(|path| folder.join(path)).find(|path| path.is_file()).map(Self::Sqlite)
    }

    /// Reads the pairs of a .NET connection string, such as `Host=localhost;Database=shop`.
    pub fn from_pairs(text: &str, folder: &Path) -> Option<Self> {
        let pairs: Vec<(String, &str)> = text
            .split(';')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (name.trim().to_lowercase().replace(' ', ""), value.trim()))
            .collect();
        let value = |names: &[&str]| pairs.iter().find(|(name, _)| names.contains(&name.as_str())).map(|(_, it)| *it);
        if let Some(host) = value(&["host"]) {
            let user = value(&["username", "userid", "user", "uid"]).unwrap_or("postgres");
            return Some(Self::Postgres(Server {
                host: host.split(',').next()?.to_owned(),
                port: value(&["port"]).and_then(|port| port.parse().ok()).unwrap_or(PORT),
                user: user.to_owned(),
                password: value(&["password", "pwd"]).map(Secret::new),
                database: value(&["database", "db"]).unwrap_or(user).to_owned(),
                tls: value(&["sslmode"]).map(tls).unwrap_or_default(),
                options: None,
            }));
        }
        let file = folder.join(value(&["datasource", "filename"])?);
        file.is_file().then_some(Self::Sqlite(file))
    }

    pub fn engine(&self) -> Engine {
        match self {
            Self::Postgres(_) => Engine::Postgres,
            Self::Sqlite(_) => Engine::Sqlite,
        }
    }

    /// What people call it: its database's name, or its file's.
    pub fn name(&self) -> String {
        match self {
            Self::Postgres(server) => server.database.clone(),
            Self::Sqlite(path) => path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        }
    }

    /// Whether two lead to the same database as the same user, whatever they call the computer.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Postgres(one), Self::Postgres(two)) => {
                (one.host == two.host || one.is_local() && two.is_local())
                    && (one.port, &one.user, &one.database) == (two.port, &two.user, &two.database)
            }
            (Self::Sqlite(one), Self::Sqlite(two)) => {
                one == two || one.canonicalize().ok().is_some_and(|one| two.canonicalize().is_ok_and(|two| one == two))
            }
            _ => false,
        }
    }

    pub fn password(&self) -> Option<&Secret> {
        match self {
            Self::Postgres(server) => server.password.as_ref(),
            Self::Sqlite(_) => None,
        }
    }

    pub fn with_password(self, password: Option<Secret>) -> Self {
        match self {
            Self::Postgres(server) => Self::Postgres(Server { password, ..server }),
            file => file,
        }
    }
}

/// An address as it may be shown and written down: without its password.
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Sqlite(path) => f.write_str(&paths::short(path)),
            Self::Postgres(server) => {
                let Server { host, port, user, database, tls, .. } = server;
                let mode = match tls {
                    Tls::Never => "?sslmode=disable",
                    Tls::IfOffered => "",
                    Tls::Encrypted => "?sslmode=require",
                    Tls::Verified => "?sslmode=verify-full",
                };
                write!(f, "postgres://{user}@{host}:{port}/{database}{mode}")
            }
        }
    }
}

fn tls(mode: &str) -> Tls {
    match mode.to_lowercase().replace('-', "").as_str() {
        "disable" => Tls::Never,
        "require" => Tls::Encrypted,
        "verifyca" | "verifyfull" => Tls::Verified,
        _ => Tls::IfOffered,
    }
}

fn postgres(text: &str) -> Option<Server> {
    let url = Url::parse(text).ok()?;
    let decoded = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
    let asked = |name: &str| url.query_pairs().find(|(it, _)| it == name).map(|(_, value)| value.into_owned());
    let host = url.host_str().map(decoded).filter(|host| !host.is_empty()).or_else(|| asked("host"));
    let user = Some(decoded(url.username())).filter(|user| !user.is_empty()).or_else(|| asked("user"));
    let user = user.unwrap_or_else(|| "postgres".into());
    let database = decoded(url.path().trim_start_matches('/'));
    Some(Server {
        host: host.unwrap_or_else(|| "localhost".into()),
        port: url.port().or_else(|| asked("port")?.parse().ok()).unwrap_or(PORT),
        password: url.password().map(decoded).or_else(|| asked("password")).map(Secret::new),
        database: if database.is_empty() { user.clone() } else { database },
        user,
        tls: asked("sslmode").map(|mode| tls(&mode)).unwrap_or_default(),
        options: asked("options"),
    })
}

/// The paths a SQLite address may mean. Three slashes are one of a path from here to SQLAlchemy, and of one from the root
/// to everything else.
fn sqlite(text: &str) -> Option<Vec<PathBuf>> {
    let is_file = |path: &str| [".db", ".sqlite", ".sqlite3", ".db3"].iter().any(|end| path.ends_with(end));
    let without_options = |text: &str| text.split('?').next().unwrap_or_default().to_owned();
    let Some((scheme, rest)) = text.split_once(':') else {
        return is_file(text).then(|| vec![text.into()]);
    };
    if !matches!(scheme.split('+').next(), Some("sqlite" | "sqlite3" | "file")) {
        return None;
    }
    let rest = without_options(rest);
    let paths = match (rest.strip_prefix("///"), rest.strip_prefix("//")) {
        (Some(path), _) => vec![path.into(), Path::new("/").join(path)],
        (None, Some(path)) => vec![path.trim_start_matches("localhost").into()],
        (None, None) => vec![PathBuf::from(&rest)],
    };
    (!rest.is_empty() && !rest.contains(":memory:")).then_some(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Server {
        match Address::read(text, Path::new("/")) {
            Some(Address::Postgres(server)) => server,
            other => panic!("{text} is {other:?}"),
        }
    }

    #[test]
    fn an_address_is_read_with_whatever_its_driver_adds() {
        let server =
            read("postgresql+asyncpg://app:p%40ss%2Fword@db.example.com:6543/shop?sslmode=require&schema=public");
        assert_eq!((server.host.as_str(), server.port, server.user.as_str()), ("db.example.com", 6543, "app"));
        assert_eq!(server.password.as_ref().map(Secret::reveal), Some("p@ss/word"));
        assert_eq!((server.database.as_str(), server.tls), ("shop", Tls::Encrypted));
        let server = read("postgres://localhost");
        assert_eq!((server.port, server.user.as_str(), server.database.as_str()), (PORT, "postgres", "postgres"));
        assert_eq!(read("postgres:///shop?host=/var/run/postgresql").host, "/var/run/postgresql");
        assert_eq!(Address::read("https://a.io", Path::new("/")), None);
        assert_eq!(Address::read("redis://localhost:6379", Path::new("/")), None);
    }

    #[test]
    fn a_password_is_never_shown() {
        let address = Address::read("postgres://app:hunter2@db.example.com/shop?sslmode=verify-full", Path::new("/"));
        let address = address.unwrap();
        assert_eq!(address.to_string(), "postgres://app@db.example.com:5432/shop?sslmode=verify-full");
        assert!(!format!("{address:?}").contains("hunter2"));
        // What is written down is read as the same.
        let again = Address::read(&address.to_string(), Path::new("/")).unwrap();
        assert!(again.is_same(&address) && again.password().is_none());
    }

    #[test]
    fn a_file_is_found_by_each_way_to_write_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("dev.db");
        std::fs::write(&file, "").unwrap();
        let absolute = file.display();
        for text in ["file:./dev.db", "file:dev.db?mode=ro", "sqlite:///dev.db", "sqlite://dev.db", "sqlite:dev.db"] {
            let found = Address::read(text, folder.path());
            assert!(found.is_some_and(|it| it.is_same(&Address::Sqlite(file.clone()))), "{text}");
        }
        for text in
            [format!("sqlite:///{absolute}"), format!("sqlite+aiosqlite://{absolute}"), format!("file:{absolute}")]
        {
            let found = Address::read(&text, Path::new("/"));
            assert!(found.is_some_and(|it| it.is_same(&Address::Sqlite(file.clone()))), "{text}");
        }
        for text in ["file:./gone.db", "sqlite::memory:", "sqlite://", "dev.txt"] {
            assert_eq!(Address::read(text, folder.path()), None, "{text}");
        }
    }

    #[test]
    fn pairs_are_an_address_too() {
        let text = "Host=127.0.0.1; Port=5433;Database=shop;User Id=app;Password=x=y;SSL Mode=Require";
        let Some(Address::Postgres(server)) = Address::from_pairs(text, Path::new("/")) else { panic!("a server") };
        assert_eq!((server.port, server.user.as_str(), server.tls), (5433, "app", Tls::Encrypted));
        assert_eq!(server.password.as_ref().map(Secret::reveal), Some("x=y"));
        assert!(Address::Postgres(server).is_same(&Address::Postgres(Server::local(5433, "app", None, "shop"))));
        // SQL Server's look much the same.
        assert_eq!(Address::from_pairs("Server=.;Database=shop;Trusted_Connection=True", Path::new("/")), None);
    }
}
