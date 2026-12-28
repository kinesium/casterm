//! What language servers and the debugger tell, passed on to every window.

use std::time::Duration;

use casterm_lang::{Debugger, Languages};
use casterm_proto::debugger::Breakpoint;
use casterm_proto::{Event, paths};
use flume::Sender;
use tokio::sync::mpsc::unbounded_channel;

use crate::config::Config;
use crate::core::{Core, Message};

/// A program that writes a lot changes the debugger for every line, which are told together.
const TELL_AFTER: Duration = Duration::from_millis(50);

pub(crate) fn start(
    core: &Sender<Message>,
    runtime: &tokio::runtime::Handle,
    config: &Config,
) -> (Languages, Debugger) {
    let (news, mut heard) = unbounded_channel::<Event>();
    let telling = core.clone();
    runtime.spawn(async move {
        while let Some(event) = heard.recv().await {
            if Core::then(&telling, move |core| core.tell(&event)).await.is_err() {
                break;
            }
        }
    });
    let debugger = Debugger::default();
    let file = paths::home().join("breakpoints.json");
    let kept = std::fs::read(&file).ok().and_then(|kept| serde_json::from_slice::<Vec<Breakpoint>>(&kept).ok());
    debugger.remember(kept.unwrap_or_default());
    let (telling, mut changes) = (core.clone(), debugger.changes());
    runtime.spawn(async move {
        let mut kept = changes.borrow().breakpoints.clone();
        while changes.changed().await.is_ok() {
            tokio::time::sleep(TELL_AFTER).await;
            let state = changes.borrow_and_update().clone();
            let breakpoints = (state.breakpoints != kept).then(|| serde_json::to_vec(&state.breakpoints));
            kept.clone_from(&state.breakpoints);
            let (event, file) = (Event::Debugger(state), file.clone());
            let tell = move |core: &mut Core| {
                core.tell(&event);
                if let Some(Ok(breakpoints)) = breakpoints {
                    core.disk.run(move || drop(paths::write(&file, breakpoints)));
                }
            };
            if Core::then(&telling, tell).await.is_err() {
                break;
            }
        }
    });
    (Languages::new(config.servers.clone(), news), debugger)
}
