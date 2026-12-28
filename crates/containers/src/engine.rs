//! Docker's engine: where it is, whether it answers, what it tells of by itself, and what starts it.

use std::fmt;
use std::io::{ErrorKind, Read as _};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use casterm_proto::environment::program;
use casterm_proto::paths;
use url::Url;

use crate::stream::Stream;

/// Why there is nothing from Docker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// There is no docker command on this computer.
    Missing,
    /// No engine answers.
    Off,
    /// What docker said.
    Said(String),
}

pub type Result<T> = std::result::Result<T, Trouble>;

impl fmt::Display for Trouble {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        to.write_str(match self {
            Self::Missing => "the docker command is not installed",
            Self::Off => "Docker does not run",
            Self::Said(words) => words,
        })
    }
}

impl std::error::Error for Trouble {}

/// A command that runs docker, with what that has to find around it.
pub(crate) fn ready(mut command: Command) -> Command {
    // Compose takes the files of the folder it runs in for a project's, also where it is only told the project's name.
    command.current_dir("/").env_remove("COMPOSE_FILE").env("DOCKER_CLI_HINTS", "false");
    command
}

/// What docker answers, with its trouble beside that where it has an answer all the same.
pub(crate) fn ask(arguments: &[&str]) -> Result<(String, Option<Trouble>)> {
    let output = ready(program("docker")).args(arguments).stdin(Stdio::null()).output().map_err(not_run)?;
    let trouble =
        (!output.status.success()).then(|| trouble(output.status.code(), &String::from_utf8_lossy(&output.stderr)));
    Ok((String::from_utf8_lossy(&output.stdout).into_owned(), trouble))
}

pub(crate) fn run(arguments: &[&str]) -> Result<String> {
    let (said, trouble) = ask(arguments)?;
    trouble.map_or(Ok(said), Err)
}

pub(crate) fn not_run(error: std::io::Error) -> Trouble {
    match error.kind() {
        ErrorKind::NotFound => Trouble::Missing,
        _ => Trouble::Said(format!("docker does not run: {error}")),
    }
}

/// How docker says that nothing answers it, or no longer does.
const OFF: [&str; 4] =
    ["Is the docker daemon running", "failed to connect to the docker API", "error during connect", "unexpected EOF"];

/// What docker means by how it ended and what it wrote.
fn trouble(code: Option<i32>, error: &str) -> Trouble {
    // What stands in for docker, as a version manager's does, may say itself that there is none.
    if code == Some(127) {
        return Trouble::Missing;
    }
    if OFF.iter().any(|sign| error.contains(sign)) && !error.contains("permission denied") {
        return Trouble::Off;
    }
    // It ends with which of those that were named it could not start, as if nobody knew.
    let lines = error.lines().map(str::trim).filter(|line| !line.is_empty());
    let lines: Vec<&str> = lines.filter(|line| !line.contains("failed to start containers:")).collect();
    let words = lines.last().map_or("docker ended without a word", |line| line);
    Trouble::Said(why(words).to_owned())
}

/// What went wrong, without what the engine was about and by which numbers it knows it.
pub(crate) fn why(words: &str) -> &str {
    let words = words.strip_prefix("Error response from daemon: ").unwrap_or(words);
    match words.rsplit_once("): ") {
        Some((before, why)) if before.contains(" endpoint ") => why,
        _ => words,
    }
}

/// Where docker finds its engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint(String);

/// An app or a command that has an engine on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Starter {
    pub name: &'static str,
    /// What an endpoint of its engine has in it.
    mark: &'static str,
    /// The app, or else the command.
    app: Option<&'static str>,
    command: &'static [&'static str],
}

const STARTERS: [Starter; 5] = [
    Starter { name: "OrbStack", mark: ".orbstack/", app: Some("OrbStack"), command: &[] },
    Starter { name: "Docker Desktop", mark: ".docker/", app: Some("Docker"), command: &[] },
    Starter { name: "Rancher Desktop", mark: ".rd/", app: Some("Rancher Desktop"), command: &[] },
    Starter { name: "Colima", mark: "colima/", app: None, command: &["colima", "start"] },
    Starter { name: "Podman", mark: "podman", app: None, command: &["podman", "machine", "start"] },
];

/// Where an engine is unless docker was told otherwise, which is often a link to where one really is.
const USUAL: &str = "/var/run/docker.sock";

impl Endpoint {
    /// The one docker talks to now, by its context or the user's variables.
    pub fn current() -> Result<Self> {
        let said = run(&["context", "inspect", "--format", "{{.Endpoints.docker.Host}}"])?;
        Ok(Self(said.trim().to_owned()))
    }

    pub fn address(&self) -> &str {
        &self.0
    }

    /// The computer on which its containers' ports are.
    pub fn host(&self) -> String {
        let is_here = |host: &String| {
            let address = host.trim_matches(['[', ']']).parse::<IpAddr>();
            host.is_empty() || address.is_ok_and(|address| address.is_loopback())
        };
        let host = Url::parse(&self.0).ok().and_then(|url| url.host_str().map(str::to_owned));
        host.filter(|host| !is_here(host)).unwrap_or_else(|| "localhost".into())
    }

    /// What starts the engine, where that is one of this computer.
    pub fn starter(&self) -> Option<Starter> {
        let socket = self.0.strip_prefix("unix://")?;
        let there = std::fs::read_link(socket).unwrap_or_else(|_| socket.into());
        let there = there.to_string_lossy();
        let own = STARTERS.into_iter().find(|starter| there.contains(starter.mark) && starter.is_installed());
        own.or_else(|| STARTERS.into_iter().find(|starter| socket == USUAL && starter.is_installed()))
    }
}

impl Starter {
    fn is_installed(&self) -> bool {
        match self.app {
            Some(app) => {
                let folders = [PathBuf::from("/Applications"), paths::user_home().join("Applications")];
                folders.iter().any(|folder| folder.join(format!("{app}.app")).is_dir())
            }
            None => is_there(self.command[0]),
        }
    }

    /// Has it start the engine, which takes some seconds more to answer.
    pub fn start(&self) -> Result<()> {
        let mut command = match self.app {
            // Without its window, and leaving the user where they are.
            Some(app) => {
                let mut open = Command::new("open");
                open.args(["-g", "-j", "-a", app]);
                open
            }
            None => {
                let mut command = program(self.command[0]);
                command.args(&self.command[1..]);
                command
            }
        };
        let output = command.stdin(Stdio::null()).output().map_err(not_run)?;
        let error = String::from_utf8_lossy(&output.stderr);
        let last = error.lines().map(str::trim).rfind(|line| !line.is_empty());
        match output.status.success() {
            true => Ok(()),
            false => Err(Trouble::Said(last.unwrap_or("it ended without a word").to_owned())),
        }
    }
}

/// Whether the user's shell finds a command.
fn is_there(command: &str) -> bool {
    let mut asked = program("sh");
    asked.args(["-c", "command -v \"$0\"", command]).stdin(Stdio::null()).stdout(Stdio::null());
    asked.status().is_ok_and(|status| status.success())
}

/// What the engine tells of by itself: that a container or a volume came, went, or is not as it was. It ends with the
/// engine.
pub struct Events {
    /// Something changed; closed at the end.
    pub changed: flume::Receiver<()>,
    _stream: Stream,
}

/// What changes something that shows. A check of a container's health is several events, of which only a new result does.
const TOLD: [&str; 11] =
    ["create", "start", "restart", "die", "destroy", "remove", "rename", "pause", "unpause", "update", "health_status"];

impl Events {
    /// Listens from some seconds ago on, so that nothing is lost between two that listen.
    pub fn listen() -> Result<Self> {
        let since = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs().saturating_sub(5).to_string();
        let only = TOLD.map(|event| format!("event={event}"));
        let only = ["type=container", "type=volume"].into_iter().chain(only.iter().map(String::as_str));
        let mut arguments = vec!["events", "--format", "{{.Action}}", "--since", &since];
        arguments.extend(only.flat_map(|only| ["--filter", only]));
        let (stream, mut told) = Stream::start(&arguments)?;
        let (tell, changed) = flume::bounded(1);
        std::thread::spawn(move || {
            let mut some = [0; 4096];
            while told.read(&mut some).is_ok_and(|read| read > 0) {
                // One that waits already says it.
                let _ = tell.try_send(());
            }
        });
        Ok(Self { changed, _stream: stream })
    }
}

/// A folder of this computer as its own programs know it. Docker Desktop puts where it has it in its machine before.
pub(crate) fn here(path: &str) -> PathBuf {
    Path::new("/").join(path.strip_prefix("/host_mnt/").unwrap_or(path))
}

#[cfg(test)]
mod tests {
    use super::{Endpoint, Trouble, trouble};

    #[test]
    fn docker_is_told_apart_by_how_it_fails() {
        let off = [
            "Cannot connect to the Docker daemon at unix:///a/docker.sock. Is the docker daemon running?",
            "failed to connect to the docker API at unix:///nowhere.sock; check if the path is correct",
            "unexpected EOF",
        ];
        assert!(off.iter().all(|error| trouble(Some(1), error) == Trouble::Off));
        assert_eq!(trouble(Some(127), ""), Trouble::Missing);
        let said = |error: &str| trouble(Some(1), error).to_string();
        let taken = "Error response from daemon: failed to set up container networking: driver failed programming \
                     external connectivity on endpoint shop (d416): Bind for 0.0.0.0:80 failed: port is already \
                     allocated\nfailed to start containers: shop\n";
        assert_eq!(said(taken), "Bind for 0.0.0.0:80 failed: port is already allocated");
        let used = "Error response from daemon: remove shop_db: volume is in use - [b6b9]\n";
        assert_eq!(said(used), "remove shop_db: volume is in use - [b6b9]");
        let denied = "permission denied while trying to connect to the docker API at unix:///var/run/docker.sock";
        assert_eq!(said(denied), denied);
    }

    #[test]
    fn ports_are_on_the_computer_the_engine_is_on() {
        let host = |endpoint: &str| Endpoint(endpoint.into()).host();
        let here = ["unix:///a/docker.sock", "tcp://127.0.0.1:2375", "tcp://localhost:2375", "tcp://[::1]:2375"];
        assert!(here.iter().all(|endpoint| host(endpoint) == "localhost"));
        assert_eq!((host("ssh://me@server"), host("tcp://10.0.0.7:2376")), ("server".into(), "10.0.0.7".into()));
    }
}
