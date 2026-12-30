//! Casterm's daemon: it owns the sessions and runs the terminals, so they outlive every window, and answers the
//! windows, the command line, agents and remote devices alike.

mod agents;
mod asks;
mod boards;
mod code;
mod config;
mod conversation;
mod core;
mod databases;
mod debugging;
mod disk;
mod growing;
mod http;
pub mod kalfa;
mod locations;
mod network;
mod overview;
mod papers;
mod persist;
mod programs;
mod pty;
mod remote;
mod requests;
mod reviews;
mod runs;
mod socket;
mod targets;
mod teaching;
mod terminals;
mod testing;
mod waits;
mod web;
mod workspace;

use std::os::unix::net::UnixListener;
use std::path::PathBuf;

use anyhow::Result;
use casterm_proto::{environment, paths};

use crate::config::Config;
use crate::core::{Core, Message};
use crate::persist::Handover;

/// Messages that may wait for the core; past this, terminals' readers wait and their programs with them.
const QUEUE: usize = 256;

/// Runs the daemon until it is asked to end. `handover` holds the programs of the daemon this one replaces.
pub fn serve(handover: Option<PathBuf>) -> Result<()> {
    // SAFETY: a daemon keeps running when a client goes away or the terminal it was started from closes.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    let handover = handover.as_deref().and_then(Handover::take);
    let listener = match &handover {
        Some(handover) => UnixListener::from(pty::inherited(handover.listener)?),
        None => {
            for (name, value) in environment::of_user() {
                // SAFETY: there is one thread so far, and a variable must not change only while another one may read it.
                unsafe { std::env::set_var(name, value) };
            }
            socket::listen(&paths::socket())?
        }
    };
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let (messages, received) = flume::bounded::<Message>(QUEUE);
    let zshenv = paths::write(&paths::home().join("shell/zsh/.zshenv"), include_str!("../shell/zsh/.zshenv"));
    // Neither file is worth the programs that were handed over, which would end with this daemon.
    for error in [zshenv, teaching::prepare()].into_iter().filter_map(Result::err) {
        eprintln!("what new panes start with is not written: {error}");
    }
    let mut core = Core::new(messages.clone(), runtime.handle().clone(), Config::load(), listener.try_clone()?)?;
    core.restore(handover);
    let changed = messages.clone();
    let watching = network::watch(move || changed.send(Message::Then(Box::new(Core::follow_network))).is_ok());
    if let Err(error) = watching {
        eprintln!("remote control does not hear when this computer changes its network: {error}");
    }
    let listener = {
        let _in_runtime = runtime.enter();
        tokio::net::UnixListener::from_std(listener)?
    };
    runtime.spawn(socket::accept(listener, messages));
    core.run(&received);
    let _ = std::fs::remove_file(paths::socket());
    Ok(())
}
