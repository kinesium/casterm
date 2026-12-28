//! Containers by the Compose projects they are of.

use std::collections::BTreeMap;
use std::path::Path;

use crate::container::{Container, Place, State};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    pub place: Option<Place>,
    /// By the names of their services.
    pub containers: Vec<Container>,
}

/// Containers as someone looks for them who works on something.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grouped {
    /// The projects that belong to what they work on.
    pub own: Vec<Project>,
    pub others: Vec<Project>,
    /// Those of no project.
    pub alone: Vec<Container>,
}

/// Groups containers, given which folders belong to what the user works on.
pub fn grouped(containers: &[Container], is_own: impl Fn(&Path) -> bool) -> Grouped {
    let mut grouped = Grouped::default();
    let mut projects: BTreeMap<&str, Vec<Container>> = BTreeMap::new();
    for container in containers {
        match &container.part {
            Some(part) => projects.entry(&part.project).or_default().push(container.clone()),
            None => grouped.alone.push(container.clone()),
        }
    }
    grouped.alone.sort_by(|a, b| a.name.cmp(&b.name));
    for (name, mut containers) in projects {
        let order = |of: &Container| of.part.as_ref().map(|it| (it.service.clone(), it.number, of.name.clone()));
        containers.sort_by_cached_key(order);
        // Folders of the same name share a project, as Compose has it.
        let places = || containers.iter().filter_map(|container| container.part.as_ref()?.place.as_ref());
        let own = places().find(|place| is_own(&place.folder));
        let of = if own.is_some() { &mut grouped.own } else { &mut grouped.others };
        let place = own.or(places().next()).cloned();
        of.push(Project { name: name.to_owned(), place, containers });
    }
    grouped
}

impl Grouped {
    pub fn projects(&self) -> impl Iterator<Item = &Project> {
        self.own.iter().chain(&self.others)
    }
}

impl Project {
    /// How many of its containers run.
    pub fn up(&self) -> usize {
        self.containers.iter().filter(|container| container.state.is_up()).count()
    }

    /// How many have done what they were for, and so are not missed.
    pub fn done(&self) -> usize {
        self.containers.iter().filter(|container| container.state == State::Done).count()
    }

    /// The command that makes what is missing of it, and what its files say differently by now.
    pub fn up_again(&self) -> Option<Vec<String>> {
        let Place { folder, files, environments } = self.place.as_ref()?;
        let mut command: Vec<String> = ["docker", "compose", "--project-name", &self.name].map(str::to_owned).to_vec();
        let mut give = |option: &str, path: &Path| {
            command.extend([option.to_owned(), path.to_string_lossy().into_owned()]);
        };
        give("--project-directory", folder);
        files.iter().for_each(|file| give("--file", file));
        environments.iter().for_each(|file| give("--env-file", file));
        command.extend(UP.map(str::to_owned));
        Some(command)
    }
}

const UP: [&str; 2] = ["up", "--detach"];

/// The command that makes and starts the containers of a folder's Compose files, to be run there.
pub fn up_in() -> Vec<String> {
    ["docker", "compose"].into_iter().chain(UP).map(str::to_owned).collect()
}

/// The line of a Compose file on which a service begins, from 1 on.
pub fn line_of(file: &Path, service: &str) -> Option<u32> {
    let text = std::fs::read_to_string(file).ok()?;
    let is_its = |line: &str| {
        let name = line.trim().trim_start_matches(['"', '\'']).strip_prefix(service);
        // Below `services:`, and before its own settings.
        line.starts_with([' ', '\t']) && name.is_some_and(|rest| rest.trim_start_matches(['"', '\'']).starts_with(':'))
    };
    let start = text.lines().position(|line| line.starts_with("services:"))?;
    let at = text.lines().skip(start).position(is_its)?;
    u32::try_from(start + at + 1).ok()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{grouped, line_of};
    use crate::container::tests::container;

    #[test]
    fn projects_come_in_order_and_those_of_the_user_first() {
        let up = || json!({ "Status": "running", "StartedAt": "2026-12-28T03:06:38Z" });
        let all = [
            container("zoo", up(), "", "", ""),
            container("blog-db-1", up(), "blog", "db", "/work/blog"),
            container("shop-web-1", up(), "shop", "web", "/work/shop/infra"),
            container("shop-db-1", json!({ "Status": "exited", "ExitCode": 1 }), "shop", "db", "/work/shop/infra"),
            container("ape", up(), "", "", ""),
        ];
        let grouped = grouped(&all, |folder| folder.starts_with("/work/shop"));
        let names = |of: &[super::Project]| of.iter().map(|project| project.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&grouped.own), names(&grouped.others)), (vec!["shop".into()], vec!["blog".into()]));
        let shop = &grouped.own[0];
        assert_eq!(shop.containers.iter().map(|it| it.title()).collect::<Vec<_>>(), ["db", "web"]);
        assert_eq!(shop.up(), 1);
        assert_eq!(grouped.alone.iter().map(|it| it.name.as_str()).collect::<Vec<_>>(), ["ape", "zoo"]);
        assert_eq!(
            shop.up_again().unwrap().join(" "),
            "docker compose --project-name shop --project-directory /work/shop/infra --file \
             /work/shop/infra/compose.yaml --file /work/shop/infra/more.yaml up --detach"
        );
    }

    #[test]
    fn a_service_is_found_in_its_file() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let text =
            "x-web:\n  web: 1\nservices:\n  webmail:\n    image: web\n  web: # the shop\n    image: a\n  'db':\n";
        std::fs::write(file.path(), text).unwrap();
        let line = |service: &str| line_of(file.path(), service);
        assert_eq!([line("web"), line("webmail"), line("db"), line("queue")], [Some(6), Some(4), Some(8), None]);
    }
}
