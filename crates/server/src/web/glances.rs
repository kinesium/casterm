//! What each agent said last and does now, for the list on a phone: the state has only an agent's own word about itself.

use std::collections::HashMap;
use std::path::PathBuf;

use casterm_proto::{PaneId, State};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::{JoinHandle, block_in_place};

use crate::conversation::{Followed, Glance, file_of};

pub(super) struct Glances {
    following: HashMap<PaneId, Following>,
    tell: UnboundedSender<(PaneId, Glance)>,
    told: UnboundedReceiver<(PaneId, Glance)>,
}

/// An agent whose conversation is followed, for as long as this is there.
struct Following {
    file: PathBuf,
    task: JoinHandle<()>,
}

impl Drop for Following {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Glances {
    pub fn new() -> Self {
        let (tell, told) = unbounded_channel();
        Self { following: HashMap::new(), tell, told }
    }

    /// Follows the agents there are now, each in the conversation it is in.
    pub fn follow(&mut self, state: &State) {
        let file = |pane: &PaneId| state.panes.get(pane).and_then(|pane| file_of(pane.agent.as_ref()?));
        self.following.retain(|pane, following| file(pane).as_ref() == Some(&following.file));
        for pane in state.panes.values() {
            if let Some(file) = file(&pane.id)
                && !self.following.contains_key(&pane.id)
            {
                let task = tokio::spawn(follow(pane.id, file.clone(), pane.cwd.clone(), self.tell.clone()));
                self.following.insert(pane.id, Following { file, task });
            }
        }
    }

    /// Waits until an agent says or does something else.
    pub async fn next(&mut self) -> (PaneId, Glance) {
        loop {
            match self.told.recv().await {
                // One that is no longer followed may still have said something.
                Some((pane, _)) if !self.following.contains_key(&pane) => {}
                Some(told) => return told,
                None => std::future::pending().await,
            }
        }
    }
}

async fn follow(pane: PaneId, file: PathBuf, cwd: PathBuf, tell: UnboundedSender<(PaneId, Glance)>) {
    let Ok(mut followed) = Followed::new(&file, cwd) else { return };
    let mut told = None;
    loop {
        if block_in_place(|| followed.read()).is_ok() {
            let glance = Some(followed.glance());
            if glance != told && tell.send((pane, glance.clone().unwrap_or_default())).is_err() {
                return;
            }
            told = glance;
        }
        followed.changed().await;
    }
}
