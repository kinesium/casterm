//! What a real engine does, asked where `CASTERM_TEST_DOCKER` is set. It is the one docker talks to, on which nothing is
//! touched but a project of the test's own.

use std::process::Command;
use std::time::Duration;

use crate::{
    Act, Container, Events, Grouped, Line, Log, Of, Project, State, containers, grouped, kept, take_down, up_in,
    volumes_of,
};

const FILES: &str = r#"
name: casterm-test
services:
  web:
    image: busybox:1.37
    command: sh -c 'printf "\033[32mup\033[0m\n"; echo late >&2; exec httpd -f -p 80'
    ports: ["80"]
    volumes: ["kept:/kept", "/loose"]
    healthcheck: { test: "false", interval: 1s, retries: 1 }
  broken:
    image: busybox:1.37
    command: sh -c 'exit 3'
volumes:
  kept:
"#;

/// Waits until something is so, as the engine takes its time.
fn until<T>(what: &str, mut is_so: impl FnMut() -> Option<T>) -> T {
    let found = (0..150).find_map(|_| {
        std::thread::sleep(Duration::from_millis(100));
        is_so()
    });
    found.unwrap_or_else(|| panic!("never came: {what}"))
}

fn project() -> Option<Project> {
    let Grouped { own, .. } = grouped(&containers().unwrap(), |folder| folder.ends_with("casterm-test"));
    own.into_iter().next()
}

fn named(service: &str) -> Container {
    project().unwrap().containers.into_iter().find(|container| container.title() == service).unwrap()
}

/// The words of a log's lines, once it has as many.
fn lines(log: &Log, count: usize) -> Vec<Line> {
    let mut lines = Vec::new();
    until("the lines", || {
        lines.extend(log.take());
        (lines.len() >= count).then_some(())
    });
    lines
}

#[test]
fn a_project_is_followed_from_its_start_to_its_end() {
    if std::env::var_os("CASTERM_TEST_DOCKER").is_none() {
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().join("casterm-test");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("compose.yaml"), FILES).unwrap();
    let events = Events::listen().unwrap();
    let up = up_in();
    assert!(Command::new(&up[0]).args(&up[1..]).current_dir(&folder).status().unwrap().success());
    events.changed.recv_timeout(Duration::from_secs(5)).expect("an event");

    let web = until("an unhealthy one", || Some(named("web")).filter(|web| web.state == State::Unhealthy));
    assert!(web.ports.len() == 1 && web.page().is_some_and(|port| port.outside > 0));
    assert_eq!(until("the end", || Some(named("broken").state).filter(|it| !it.is_up())), State::Failed(3));

    let of = Of::Container(web.id.clone());
    let log = Log::follow(&of, None).unwrap();
    let first = lines(&log, 2);
    let mut texts: Vec<_> = first.iter().map(|line| (line.text.as_str(), line.parts.len())).collect();
    texts.sort_unstable();
    assert_eq!(texts, [("late", 0), ("up", 1)], "both of what it wrote, with its colors");
    Act::Restart.on(&of).unwrap();
    until("the end of the log", || log.grows.is_disconnected().then_some(()));
    let last = first.iter().filter_map(|line| line.time).max();
    let since = lines(&Log::follow(&of, last).unwrap(), 2);
    let news = since.iter().filter(|line| line.time > last).count();
    assert_eq!((news, since.len() - news <= 1), (2, true), "only what came since, and the last line at most");

    let of = Of::Project("casterm-test".into());
    let both = lines(&Log::follow(&of, None).unwrap(), 4);
    assert!(both.iter().all(|line| line.time.is_none() || line.of.as_deref() == Some("web-1")), "{both:?}");
    Act::Stop.on(&of).unwrap();
    assert_eq!(project().unwrap().up(), 0);

    let volumes = volumes_of(&project().unwrap()).unwrap();
    assert_eq!(volumes.len(), 2);
    let is_kept = |name: &String| kept().unwrap().volumes.iter().any(|volume| volume.name == *name);
    assert!(volumes.iter().all(is_kept));
    take_down("casterm-test", &volumes).unwrap();
    assert!(project().is_none() && !volumes.iter().any(is_kept));
}
