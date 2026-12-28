//! Containers, as the engine tells of them.

use std::path::PathBuf;

use jiff::Timestamp;
use serde_json::Value;

use crate::engine::{Result, ask, here, run, why};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    pub state: State,
    /// Since when it runs, or has ended, in seconds; none where it never ran.
    pub since: Option<u64>,
    /// Why it could not be started, or what the last check of its health said.
    pub said: Option<String>,
    /// How many times the engine has started it again by itself.
    pub restarts: u64,
    pub ports: Vec<Port>,
    pub mounts: Vec<Mount>,
    pub part: Option<Part>,
}

/// How a container is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It was made and not started yet.
    New,
    /// The engine could not start it.
    Refused,
    /// It runs, and nothing checks its health.
    Up,
    /// It runs, and its health is not known yet.
    Starting,
    Healthy,
    Unhealthy,
    Paused,
    /// It ended with an exit code, and the engine is about to start it again.
    Restarting(i64),
    /// It has done what it was for.
    Done,
    /// It was stopped, or ended together with its engine.
    Stopped,
    OutOfMemory,
    /// It ended by itself with an exit code that means trouble.
    Failed(i64),
}

/// A port of a container that can be reached from outside.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Port {
    pub inside: u16,
    pub outside: u16,
    pub is_udp: bool,
    /// The only address of the engine's computer that has it, where not all of them do.
    pub only_at: Option<String>,
}

/// What of outside a container sees at one of its paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub of: Source,
    pub at: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A volume by its name.
    Volume(String),
    Folder(PathBuf),
}

/// What a container is in a Compose project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub project: String,
    pub service: String,
    /// Which one of the service's it is.
    pub number: u32,
    /// Whether it was made for a single command.
    pub is_for_once: bool,
    pub place: Option<Place>,
}

/// Where a Compose project was made, and from which files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub folder: PathBuf,
    pub files: Vec<PathBuf>,
    /// The files with variables, where they were named.
    pub environments: Vec<PathBuf>,
}

/// What a program ends with that was told to, and what the engine notes for all that ran as it ended itself.
const STOPPED: [i64; 4] = [130, 137, 143, 255];
/// As much of what a check says as is read at a glance.
const SAID: usize = 400;

/// Every container there is, whether it runs or not.
pub fn containers() -> Result<Vec<Container>> {
    let ids = run(&["container", "ls", "--all", "--quiet", "--no-trunc"])?;
    let ids: Vec<&str> = ids.lines().collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (said, trouble) = ask(&[&["container", "inspect"], ids.as_slice()].concat())?;
    let inspected = serde_json::from_str::<Vec<Value>>(&said).unwrap_or_default();
    match trouble {
        Some(trouble) if inspected.is_empty() => Err(trouble),
        // One that went away since is told of as missing, beside all others.
        _ => Ok(inspected.iter().map(Container::read).collect()),
    }
}

impl Container {
    fn read(of: &Value) -> Self {
        let (state, config) = (&of["State"], &of["Config"]);
        let is = State::read(state);
        // One that is paused is not healthy either, though its checks were fine before.
        let mut checks = state["Health"]["Log"].as_array().into_iter().flatten();
        let last_check = checks.rfind(|check| check["ExitCode"] != 0);
        let said = match is {
            State::Refused => why(&text(&state["Error"])).to_owned(),
            State::Unhealthy => last_check.map(|check| text(&check["Output"])).unwrap_or_default(),
            _ => String::new(),
        };
        let said = said.trim();
        Self {
            id: text(&of["Id"]),
            name: text(&of["Name"]).trim_start_matches('/').to_owned(),
            image: text(&config["Image"]),
            since: seconds(&state[if is.is_up() { "StartedAt" } else { "FinishedAt" }]),
            said: (!said.is_empty()).then(|| said[..said.floor_char_boundary(SAID)].to_owned()),
            restarts: of["RestartCount"].as_u64().unwrap_or(0),
            ports: ports(&of["NetworkSettings"]["Ports"]),
            mounts: of["Mounts"].as_array().into_iter().flatten().filter_map(Mount::read).collect(),
            part: Part::read(&config["Labels"]),
            state: is,
        }
    }

    /// What it is called among those of its project.
    pub fn title(&self) -> String {
        match &self.part {
            None => self.name.clone(),
            Some(Part { service, is_for_once: true, .. }) => format!("{service}, for once"),
            Some(Part { service, number: ..=1, .. }) => service.clone(),
            Some(Part { service, number, .. }) => format!("{service} {number}"),
        }
    }

    /// The volumes it has, by their names.
    pub fn volumes(&self) -> impl Iterator<Item = &str> {
        self.mounts.iter().filter_map(|mount| match &mount.of {
            Source::Volume(name) => Some(name.as_str()),
            Source::Folder(_) => None,
        })
    }

    /// Its first port that a browser can show something of.
    pub fn page(&self) -> Option<&Port> {
        self.ports.iter().find(|port| port.is_page())
    }
}

impl State {
    fn read(state: &Value) -> Self {
        let code = state["ExitCode"].as_i64().unwrap_or(0);
        match state["Status"].as_str().unwrap_or_default() {
            "running" => match state["Health"]["Status"].as_str() {
                Some("healthy") => Self::Healthy,
                Some("unhealthy") => Self::Unhealthy,
                Some("starting") => Self::Starting,
                _ => Self::Up,
            },
            "paused" => Self::Paused,
            "restarting" => Self::Restarting(code),
            _ if !text(&state["Error"]).is_empty() => Self::Refused,
            "created" => Self::New,
            _ if code == 0 => Self::Done,
            _ if state["OOMKilled"] == true => Self::OutOfMemory,
            _ if STOPPED.contains(&code) => Self::Stopped,
            _ => Self::Failed(code),
        }
    }

    /// Whether its program is there.
    pub fn is_up(self) -> bool {
        matches!(self, Self::Up | Self::Starting | Self::Healthy | Self::Unhealthy | Self::Paused)
    }

    /// Whether something is wrong with it.
    pub fn is_bad(self) -> bool {
        matches!(self, Self::Refused | Self::Unhealthy | Self::Restarting(1..) | Self::OutOfMemory | Self::Failed(_))
    }
}

impl Port {
    /// Where others reach it, on an engine's computer.
    pub fn address(&self, host: &str) -> String {
        let at = self.only_at.as_deref().unwrap_or(host);
        // The sixth version of addresses has colons itself.
        if at.contains(':') && !at.starts_with('[') {
            return format!("[{at}]:{}", self.outside);
        }
        format!("{at}:{}", self.outside)
    }

    /// Whether a browser may show something of it. Databases, queues and the like have ports of their own.
    pub fn is_page(&self) -> bool {
        const OTHERS: [u16; 25] = [
            22, 25, 53, 389, 465, 587, 636, 1025, 1433, 1521, 1883, 2181, 2379, 3306, 4222, 5432, 5433, 5672, 6379,
            6432, 7687, 9042, 9092, 11211, 27017,
        ];
        !self.is_udp && !OTHERS.contains(&self.inside)
    }
}

/// The ports that are published, each once, though it is at the addresses of both kinds.
fn ports(published: &Value) -> Vec<Port> {
    let mut ports: Vec<Port> = Vec::new();
    for (inside, bindings) in published.as_object().into_iter().flatten() {
        let (number, protocol) = inside.split_once('/').unwrap_or((inside, "tcp"));
        for binding in bindings.as_array().into_iter().flatten() {
            let (Ok(inside), Ok(outside)) = (number.parse(), text(&binding["HostPort"]).parse()) else { continue };
            let at = text(&binding["HostIp"]);
            let is_everywhere = ["", "0.0.0.0", "::", "127.0.0.1", "::1"].contains(&at.as_str());
            ports.push(Port { inside, outside, is_udp: protocol == "udp", only_at: (!is_everywhere).then_some(at) });
        }
    }
    ports.sort();
    ports.dedup();
    ports
}

impl Mount {
    fn read(of: &Value) -> Option<Self> {
        let source = match of["Type"].as_str()? {
            "volume" => Source::Volume(text(&of["Name"])),
            "bind" => Source::Folder(here(of["Source"].as_str()?)),
            _ => return None,
        };
        Some(Self { of: source, at: text(&of["Destination"]) })
    }
}

impl Part {
    /// What Compose writes on each container that it makes.
    fn read(labels: &Value) -> Option<Self> {
        let label = |name: &str| labels[format!("com.docker.compose.{name}")].as_str().filter(|it| !it.is_empty());
        let files = |name: &str| label(name).unwrap_or_default().split(',').filter(|it| !it.is_empty()).map(here);
        let place = label("project.working_dir").map(|folder| Place {
            folder: here(folder),
            files: files("project.config_files").collect(),
            environments: files("project.environment_file").collect(),
        });
        Some(Self {
            project: label("project")?.to_owned(),
            service: label("service").unwrap_or_default().to_owned(),
            number: label("container-number").and_then(|number| number.parse().ok()).unwrap_or(1),
            is_for_once: label("oneoff") == Some("True"),
            place,
        })
    }
}

fn text(of: &Value) -> String {
    of.as_str().unwrap_or_default().to_owned()
}

/// A time in seconds; the engine's word for never is the first year there was.
fn seconds(time: &Value) -> Option<u64> {
    let time: Timestamp = time.as_str()?.parse().ok()?;
    u64::try_from(time.as_second()).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::{Container, Port, Source, State};

    /// A container as the engine tells of it, in a state and of a service of a project.
    pub fn container(name: &str, state: Value, project: &str, service: &str, folder: &str) -> Container {
        let mut labels = json!({});
        if !project.is_empty() {
            labels = json!({
                "com.docker.compose.project": project,
                "com.docker.compose.service": service,
                "com.docker.compose.container-number": "1",
                "com.docker.compose.oneoff": "False",
                "com.docker.compose.project.working_dir": folder,
                "com.docker.compose.project.config_files": format!("{folder}/compose.yaml,{folder}/more.yaml"),
            });
        }
        Container::read(&json!({
            "Id": format!("{name}-id"), "Name": format!("/{name}"), "State": state, "RestartCount": 2,
            "Config": { "Image": "busybox:1.37", "Labels": labels },
            "Mounts": [
                { "Type": "volume", "Name": format!("{project}_data"), "Destination": "/data" },
                { "Type": "bind", "Source": "/host_mnt/Users/me/shop/web", "Destination": "/www" },
                { "Type": "tmpfs", "Destination": "/run" },
            ],
            "NetworkSettings": { "Ports": {
                "9000/tcp": null,
                "80/tcp": [{ "HostIp": "0.0.0.0", "HostPort": "8080" }, { "HostIp": "::", "HostPort": "8080" }],
                "53/udp": [{ "HostIp": "10.0.0.7", "HostPort": "5353" }],
                "5432/tcp": [{ "HostIp": "127.0.0.1", "HostPort": "5432" }],
            } },
        }))
    }

    fn state(state: Value) -> State {
        State::read(&state)
    }

    #[test]
    fn a_container_is_read_with_its_ports_and_its_place() {
        let running = json!({ "Status": "running", "StartedAt": "2026-12-28T03:06:38.154153128Z", "ExitCode": 0 });
        let web = container("shop-web-1", running, "shop", "web", "/Users/me/shop");
        assert_eq!((web.name.as_str(), web.title().as_str(), web.state), ("shop-web-1", "web", State::Up));
        assert_eq!((web.since, web.restarts), (Some(1_798_427_198), 2));
        let ports: Vec<_> = web.ports.iter().map(|port| (port.inside, port.address("there"), port.is_page())).collect();
        let expected = [(53, "10.0.0.7:5353", false), (80, "there:8080", true), (5432, "there:5432", false)];
        assert_eq!(ports, expected.map(|(inside, address, is_page)| (inside, address.to_owned(), is_page)));
        assert_eq!(web.page().map(|port: &Port| port.outside), Some(8080));
        assert_eq!(web.volumes().collect::<Vec<_>>(), ["shop_data"]);
        assert_eq!(web.mounts[1].of, Source::Folder("/Users/me/shop/web".into()));
        let place = web.part.unwrap().place.unwrap();
        assert_eq!(place.files, [Path::new("/Users/me/shop/compose.yaml"), Path::new("/Users/me/shop/more.yaml")]);
        let lonely = container("lonely", json!({ "Status": "created" }), "", "", "");
        assert_eq!((lonely.title().as_str(), lonely.part, lonely.since), ("lonely", None, None));
    }

    #[test]
    fn what_was_stopped_is_told_from_what_went_wrong() {
        let healthy = |health: &str| state(json!({ "Status": "running", "Health": { "Status": health } }));
        assert_eq!(
            ["healthy", "unhealthy", "starting", "none"].map(healthy),
            [State::Healthy, State::Unhealthy, State::Starting, State::Up]
        );
        let ended = |code: i64| state(json!({ "Status": "exited", "ExitCode": code, "OOMKilled": false }));
        assert_eq!(
            [0, 143, 137, 255, 3].map(ended),
            [State::Done, State::Stopped, State::Stopped, State::Stopped, State::Failed(3)]
        );
        let killed = state(json!({ "Status": "exited", "ExitCode": 137, "OOMKilled": true }));
        assert!(killed == State::OutOfMemory && killed.is_bad() && !killed.is_up());
        let again = |code: i64| state(json!({ "Status": "restarting", "ExitCode": code }));
        assert!(again(1).is_bad() && !again(0).is_bad());
    }

    #[test]
    fn a_container_says_why_it_does_not_run_as_it_should() {
        let why = "driver failed on endpoint web (d41): Bind for 0.0.0.0:80 failed: port is already allocated";
        let refused = json!({ "Status": "created", "ExitCode": 128, "Error": why });
        let refused = container("web", refused, "", "", "");
        assert_eq!(refused.state, State::Refused);
        assert_eq!(refused.said.as_deref(), Some("Bind for 0.0.0.0:80 failed: port is already allocated"));
        let sick = |checks: Value| {
            let state = json!({ "Status": "running", "Health": { "Status": "unhealthy", "Log": checks } });
            container("sick", state, "", "", "").said
        };
        let (fine, bad) = (json!({ "ExitCode": 0, "Output": "fine" }), json!({ "ExitCode": 1, "Output": "no page\n" }));
        assert_eq!((sick(json!([fine, bad])).as_deref(), sick(json!([fine]))), (Some("no page"), None));
    }
}
