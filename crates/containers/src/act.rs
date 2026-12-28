//! What is done with containers, one at a time or all of a Compose project.

use crate::engine::{Result, run};
use crate::kept::delete_volumes;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Start,
    Stop,
    Restart,
    /// Has one that is paused go on.
    Resume,
}

/// What something is done with, or read of.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    /// A container by its id.
    Container(String),
    /// A Compose project by its name.
    Project(String),
}

impl Act {
    fn word(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Resume => "unpause",
        }
    }

    /// Does it, which takes as long as the containers do.
    pub fn on(self, of: &Of) -> Result<()> {
        match of {
            Of::Container(id) => run(&["container", self.word(), id]),
            // It goes by what each container needs, as its files said when it was made.
            Of::Project(name) => compose(name, &[self.word()]),
        }
        .map(drop)
    }
}

/// Runs a command of Compose for a project, which is known by its containers, wherever its files are.
fn compose(project: &str, arguments: &[&str]) -> Result<String> {
    run(&[&["compose", "--progress", "quiet", "--project-name", project], arguments].concat())
}

/// Removes a container, which can finish what it does before. The volumes that only it knows go with it where they are to.
pub fn remove(id: &str, with_volumes: bool) -> Result<()> {
    run(&["container", "stop", id])?;
    let mut arguments = vec!["container", "rm", "--force"];
    if with_volumes {
        arguments.push("--volumes");
    }
    arguments.push(id);
    run(&arguments).map(drop)
}

/// Removes all containers of a project and its networks, and then the volumes that are named, and no others.
pub fn take_down(project: &str, volumes: &[String]) -> Result<()> {
    compose(project, &["down"])?;
    delete_volumes(volumes)
}
