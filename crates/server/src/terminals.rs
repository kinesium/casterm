//! The daemon's terminals: their output, who watches them, and what their programs ask for.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use casterm_proto::request::SnapshotFormat;
use casterm_proto::stream::Frame;
use casterm_proto::terminal::Size;
use casterm_proto::{Event, PaneContent, PaneId};
use casterm_term::{Effect, Engine, KeyPress};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;

use crate::agents::plain_title;
use crate::core::{Core, now};
use crate::pty::{FromProgram, Pty};

/// How long a program has for a key before the next one comes.
const BETWEEN_KEYS: Duration = Duration::from_millis(40);

pub(crate) struct Terminal {
    pub engine: Engine,
    pub pty: Pty,
    /// Tells this run of the pane's program from the one before.
    pub run: u64,
    pub viewers: Vec<Viewer>,
    /// Where the user looks at it: in some of its viewers, or on a phone that shows its agent's conversation.
    pub looked_at: HashSet<u64>,
    /// The size it goes back to once no phone shows it.
    pub lent: Option<Size>,
    pub last_output: Instant,
    /// When to look at its processes and screen next; nothing looks while it is quiet.
    pub check_at: Option<Instant>,
    /// When to see whether viewers that fell behind have read what they had.
    catch_up_at: Option<Instant>,
    /// Since when its screen is not as it was saved.
    unsaved_since: Option<Instant>,
    /// When it has been quiet for long enough to squeeze its scrollback.
    rests_at: Option<Instant>,
    pub told: Told,
    /// Whether an agent that worked looked idle at the last check, which one more confirms.
    pub settling: bool,
    /// When its agent came to ask what it asks now.
    pub asked_at: Option<Instant>,
    /// Until when its agent may still begin to work on a prompt it was given.
    pub begins_by: Option<Instant>,
}

/// What a terminal's program told of itself. It does not say it again to a daemon that takes over, so it is handed over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Told {
    /// The title it gave the terminal.
    pub title: String,
    /// Whether it shows progress (OSC 9;4).
    pub progress: bool,
    /// Whether it is an agent that reports its state itself, so its screen is not read for it.
    pub reports: bool,
    /// When the shell's command started, in seconds since the epoch.
    command_started: Option<u64>,
}

pub(crate) struct Viewer {
    pub id: u64,
    frames: UnboundedSender<Vec<u8>>,
    /// Bytes sent to the viewer that it has not read yet.
    queued: Arc<AtomicUsize>,
    /// Bytes sent to it since its last screen.
    since_screen: usize,
    format: SnapshotFormat,
    /// Whether it waits for a screen, and gets no output until then.
    behind: bool,
}

/// A viewer with this much output still to read gets the screen as it is, once it has caught up, instead of everything
/// it missed.
const VIEWER_BYTES: usize = 8 << 20;
const VIEWER_RETRY: Duration = Duration::from_millis(50);
const CHECK_AFTER_OUTPUT: Duration = Duration::from_millis(200);
const RESTS_AFTER: Duration = Duration::from_secs(5);
/// The screen of a program that never rests is saved this often, for a restart that nobody announced.
const UNSAVED_AT_MOST: Duration = Duration::from_secs(60);
/// A command that ran this long says when it ends, if the user is elsewhere.
const LONG_COMMAND: Duration = Duration::from_secs(20);

/// How much of the past a phone gets, whose network may be slow.
const PHONE_SCROLLBACK: usize = 1000;

pub(crate) const DEFAULT_SIZE: Size = Size { cols: 120, rows: 36, cell: (16, 34) };

impl Terminal {
    pub fn new(engine: Engine, pty: Pty, run: u64) -> Self {
        let now = Instant::now();
        Self {
            engine,
            pty,
            run,
            viewers: Vec::new(),
            looked_at: HashSet::new(),
            lent: None,
            last_output: now,
            check_at: Some(now + CHECK_AFTER_OUTPUT),
            catch_up_at: None,
            unsaved_since: None,
            rests_at: None,
            told: Told::default(),
            settling: false,
            asked_at: None,
            begins_by: None,
        }
    }

    /// Has its agent looked at in a moment, once whatever it still writes is there.
    pub fn check_soon(&mut self, now: Instant) {
        self.check_at.get_or_insert(now + CHECK_AFTER_OUTPUT);
    }

    /// When it needs the core next, if nothing happens before.
    pub fn due(&self) -> Option<Instant> {
        let save_at = self.unsaved_since.map(|since| since + UNSAVED_AT_MOST);
        [self.check_at, self.catch_up_at, self.rests_at, self.begins_by, save_at].into_iter().flatten().min()
    }

    fn show(&mut self, frame: &Frame) {
        if self.viewers.is_empty() {
            return;
        }
        let bytes = frame.encode();
        self.viewers.retain_mut(|viewer| {
            if viewer.behind {
                return !viewer.frames.is_closed();
            }
            if viewer.unread_output() > VIEWER_BYTES {
                viewer.behind = true;
                self.catch_up_at = Some(Instant::now() + VIEWER_RETRY);
                return true;
            }
            viewer.send(bytes.clone())
        });
    }

    /// Brings viewers that wait for a screen and have read what they had up to date.
    fn catch_up(&mut self, now: Instant) {
        self.viewers.retain_mut(|viewer| {
            if viewer.behind && viewer.queued.load(Ordering::Relaxed) == 0 {
                return viewer.send_screen(&mut self.engine);
            }
            true
        });
        self.catch_up_at = self.viewers.iter().any(|viewer| viewer.behind).then_some(now + VIEWER_RETRY);
    }

    /// Shows it to a viewer, in the size that one wants if it says so.
    pub fn add_viewer(&mut self, viewer: Viewer, size: Option<Size>) {
        let id = viewer.id;
        self.viewers.push(viewer);
        if let Some(size) = size {
            self.resize(id, size);
        }
        let now = Instant::now();
        self.catch_up(now);
        // Reading the whole screen opened its scrollback.
        self.rests_at = Some(now + RESTS_AFTER);
    }

    pub fn remove_viewer(&mut self, id: u64) {
        self.viewers.retain(|viewer| viewer.id != id);
        self.looked_at.remove(&id);
        if !self.viewers.iter().any(Viewer::is_phone)
            && let Some(size) = self.lent.take()
        {
            self.set_size(size);
        }
    }

    /// Whether the user looks at it anywhere.
    pub fn focused(&self) -> bool {
        !self.looked_at.is_empty()
    }

    /// Gives it the size a viewer wants, which a phone has only for as long as it shows it. A window takes it back when the
    /// user is there, and not by arranging its panes anew while the phone has it.
    pub fn resize(&mut self, viewer: u64, wanted: Size) {
        let is_phone = self.viewers.iter().any(|it| it.id == viewer && it.is_phone());
        if !is_phone && self.lent.is_some() && !self.looked_at.contains(&viewer) {
            self.lent = Some(wanted);
            return;
        }
        self.lent = is_phone.then(|| self.lent.unwrap_or(self.engine.size()));
        self.set_size(wanted);
    }

    fn set_size(&mut self, wanted: Size) {
        let old = self.engine.size();
        let cell = if wanted.cell.0 == 0 { old.cell } else { wanted.cell };
        let size = Size { cols: wanted.cols.max(2), rows: wanted.rows.max(1), cell };
        if size == old || self.engine.resize(size).is_err() {
            return;
        }
        self.pty.resize(size);
        // A phone has another engine, which would wrap the lines of the past in its own way, so it gets them as they are
        // here, once the program had a moment to draw itself anew.
        for phone in self.viewers.iter_mut().filter(|viewer| viewer.is_phone()) {
            phone.behind = true;
            self.catch_up_at = Some(Instant::now() + VIEWER_RETRY);
        }
        self.show(&Frame::Size(size));
    }

    /// Clears it here and for its viewers, and has the shell draw its prompt again.
    pub fn clear(&mut self) {
        self.show(&Frame::Output(Engine::CLEAR.to_vec()));
        self.engine.write(Engine::CLEAR);
    }

    /// Clears it and has the shell write its prompt again.
    pub fn clear_to_prompt(&mut self) {
        self.clear();
        if !self.engine.full_screen() {
            self.pty.write(*b"\x0c");
        }
    }

    fn read(&mut self, output: Vec<u8>) -> Vec<Effect> {
        let effects = self.engine.write(&output);
        let now = Instant::now();
        self.last_output = now;
        self.unsaved_since.get_or_insert(now);
        self.rests_at = Some(now + RESTS_AFTER);
        // Output that never stops must not put the check off for ever.
        self.check_soon(now);
        self.show(&Frame::Output(output));
        effects
    }
}

impl Viewer {
    pub fn new(id: u64, frames: UnboundedSender<Vec<u8>>, queued: Arc<AtomicUsize>, format: SnapshotFormat) -> Self {
        Self { id, frames, queued, since_screen: 0, format, behind: true }
    }

    /// Whether it is on another device, which gets escape codes.
    fn is_phone(&self) -> bool {
        self.format == SnapshotFormat::Vt
    }

    /// Bytes it has not read yet but for its screen, which with images is large by itself. A viewer that another screen
    /// was sent to for not having read the last one would get nothing else from a program that goes on writing.
    fn unread_output(&self) -> usize {
        self.queued.load(Ordering::Relaxed).min(self.since_screen)
    }

    fn send(&mut self, bytes: Vec<u8>) -> bool {
        self.queued.fetch_add(bytes.len(), Ordering::Relaxed);
        self.since_screen += bytes.len();
        self.frames.send(bytes).is_ok()
    }

    /// Sends it the screen as it is, or lets it wait on, as there is none to take in the middle of a long sequence. Says
    /// whether it is still there.
    fn send_screen(&mut self, engine: &mut Engine) -> bool {
        let screen = match self.format {
            SnapshotFormat::Native => engine.snapshot(),
            SnapshotFormat::Vt => engine.escape_codes(PHONE_SCROLLBACK),
        };
        let Ok(screen) = screen else { return !self.frames.is_closed() };
        let sent = self.send(Frame::Size(engine.size()).encode()) && self.send(Frame::Snapshot(screen).encode());
        self.since_screen = 0;
        self.behind = false;
        sent
    }
}

impl Core {
    /// Presses keys in a terminal, one at a time as a person does, and says how long that takes.
    pub(crate) fn press_keys(&mut self, pane: PaneId, keys: &[KeyPress]) -> Result<Duration> {
        let terminal = self.terminal(pane)?;
        let keys = keys.iter().map(|key| terminal.engine.encode_key(key)).collect::<Result<Vec<_>, _>>()?;
        let (input, takes) = (terminal.pty.input(), BETWEEN_KEYS * keys.len() as u32);
        self.runtime.spawn(async move {
            for key in keys {
                let _ = input.send_async(key).await;
                tokio::time::sleep(BETWEEN_KEYS).await;
            }
        });
        Ok(takes)
    }

    /// Does what is due for a terminal: looking at its agent, keeping its screen, and squeezing what it keeps.
    pub(crate) fn attend(&mut self, id: PaneId, now: Instant) {
        let Some(terminal) = self.terminals.get_mut(&id) else { return };
        if terminal.catch_up_at.is_some_and(|at| at <= now) {
            terminal.catch_up(now);
        }
        let rests = terminal.rests_at.is_some_and(|at| at <= now);
        if terminal.unsaved_since.is_some_and(|since| rests || since + UNSAVED_AT_MOST <= now) {
            terminal.unsaved_since = None;
            self.disk.run(crate::persist::saving(id, &mut terminal.engine));
        }
        if rests {
            // A step at a time, with whatever else waits for the core in between.
            terminal.rests_at = terminal.engine.compress().then_some(now);
        }
        let begins_no_more = terminal.begins_by.is_some_and(|by| by <= now);
        let is_checked = terminal.check_at.take_if(|at| *at <= now).is_some();
        if begins_no_more {
            self.begun(id);
        }
        if is_checked || begins_no_more {
            self.check(id);
        }
    }

    pub(crate) fn program_said(&mut self, id: PaneId, run: u64, from: FromProgram) {
        let Some(terminal) = self.terminals.get_mut(&id).filter(|terminal| terminal.run == run) else { return };
        match from {
            FromProgram::Output(bytes) => {
                for effect in terminal.read(bytes) {
                    self.effect(id, effect);
                }
            }
            FromProgram::Exited(code) => self.exited(id, code),
        }
    }

    fn effect(&mut self, id: PaneId, effect: Effect) {
        let (Some(terminal), Some(pane)) = (self.terminals.get_mut(&id), self.state.panes.get_mut(&id)) else { return };
        match effect {
            Effect::Reply(reply) => terminal.pty.write(reply),
            Effect::Title(title) => {
                let plain = plain_title(&title);
                // A run keeps its own name.
                if !plain.is_empty() && pane.content.run().is_none() {
                    plain.clone_into(&mut pane.title);
                }
                terminal.told.title = title;
                self.changed();
            }
            Effect::Progress(progress) => {
                terminal.told.progress = progress.is_some();
                if let Some(agent) = &mut pane.agent {
                    agent.progress = progress;
                }
                self.changed();
            }
            Effect::Clipboard(text) => self.tell(&Event::Clipboard { text }),
            Effect::Notification { title, body } => {
                if !terminal.focused() {
                    self.notify(Some(id), title, body);
                }
            }
            Effect::Status(None) => terminal.told.reports = false,
            Effect::Status(Some(report)) => self.report(id, report),
            Effect::CommandStarted => terminal.told.command_started = Some(now()),
            Effect::CommandEnded(code) => {
                let took = terminal.told.command_started.take().map(|started| now().saturating_sub(started));
                if !terminal.focused() && took.is_some_and(|took| took > LONG_COMMAND.as_secs()) {
                    let body = match code {
                        Some(0) | None => "Finished".to_owned(),
                        Some(code) => format!("Failed with exit code {code}"),
                    };
                    let title = pane.title.clone();
                    self.notify(Some(id), title, body);
                }
            }
        }
    }

    /// What runs in a pane and would end with it; nothing in a shell at its prompt, nor where the program has ended. It is
    /// asked for as it matters, since a program may start without a word.
    pub(crate) fn runs_in(&self, id: PaneId) -> Option<String> {
        let (terminal, pane) = (self.terminals.get(&id)?, self.state.panes.get(&id)?);
        match pane.exited {
            Some(_) => None,
            None if pane.content.is_shell() => terminal.pty.job(),
            None => Some(pane.title.clone()),
        }
    }

    fn exited(&mut self, id: PaneId, code: i32) {
        self.settle_waits_on_exit(id, code);
        self.tests_ended(id, code);
        let Some(pane) = self.state.panes.get_mut(&id) else { return };
        let PaneContent::Terminal { command, run, .. } = &pane.content else { return };
        if command.is_empty() || code == 0 && run.is_none() {
            return self.close_pane(id);
        }
        // What a command that failed or a run wrote stays, to be read and restarted.
        pane.exited = Some(code);
        pane.agent = None;
        self.changed();
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use casterm_proto::terminal::Colors;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::pty::Program;

    /// A viewer that reads only when it is told to.
    struct Reader {
        frames: UnboundedReceiver<Vec<u8>>,
        queued: Arc<AtomicUsize>,
    }

    impl Reader {
        /// Reads what there is, and says what it was: a screen, or some output.
        fn read(&mut self) -> Vec<&'static str> {
            let mut read = Vec::new();
            while let Ok(bytes) = self.frames.try_recv() {
                self.queued.fetch_sub(bytes.len(), Ordering::Relaxed);
                match Frame::decode(bytes[0], bytes[5..].to_vec()).unwrap() {
                    Frame::Snapshot(screen) => {
                        Engine::restore(&screen, DEFAULT_SIZE.cell, &Colors::default()).expect("a whole screen");
                        read.push("screen");
                    }
                    Frame::Output(_) => read.push("output"),
                    _ => {}
                }
            }
            read
        }
    }

    fn terminal() -> Terminal {
        let mut command = Command::new("sleep");
        command.arg("60");
        let pty = Pty::start(Program { command, cwd: "/".into() }, DEFAULT_SIZE, |_| ()).unwrap();
        Terminal::new(Engine::new(DEFAULT_SIZE, 100, &Colors::default()).unwrap(), pty, 1)
    }

    fn view(terminal: &mut Terminal) -> Reader {
        view_as(terminal, 1, SnapshotFormat::Native, None)
    }

    fn view_as(terminal: &mut Terminal, id: u64, format: SnapshotFormat, size: Option<Size>) -> Reader {
        let (sender, frames) = unbounded_channel();
        let queued = Arc::new(AtomicUsize::new(0));
        terminal.add_viewer(Viewer::new(id, sender, queued.clone(), format), size);
        Reader { frames, queued }
    }

    fn size(cols: u16, rows: u16) -> Size {
        Size { cols, rows, cell: (0, 0) }
    }

    #[test]
    fn a_screen_larger_than_a_viewer_may_be_behind_with_is_sent_once() {
        let mut terminal = terminal();
        let side = 2000;
        let pixels = "/wAA".repeat(side * side);
        terminal.read(format!("\x1b_Ga=T,f=24,s={side},v={side},c=4,r=2;{pixels}\x1b\\").into_bytes());
        let mut reader = view(&mut terminal);
        assert!(reader.queued.load(Ordering::Relaxed) > VIEWER_BYTES);
        terminal.read(b"one".to_vec());
        terminal.read(b"two".to_vec());
        assert_eq!(terminal.catch_up_at, None);
        assert_eq!(reader.read(), ["screen", "output", "output"]);
    }

    #[test]
    fn a_viewer_too_far_behind_skips_to_the_screen_as_it_is() {
        let mut terminal = terminal();
        let mut reader = view(&mut terminal);
        for _ in 0..4 {
            terminal.read(vec![b'x'; VIEWER_BYTES / 2 + 1]);
        }
        terminal.catch_up(Instant::now());
        assert_eq!(reader.read(), ["screen", "output", "output"]);
        assert!(terminal.catch_up_at.is_some());
        terminal.catch_up(Instant::now());
        terminal.read(b"on".to_vec());
        assert_eq!(terminal.catch_up_at, None);
        assert_eq!(reader.read(), ["screen", "output"]);
    }

    #[test]
    fn a_viewer_that_comes_in_the_middle_of_a_long_sequence_gets_the_screen_after_it() {
        let mut terminal = terminal();
        terminal.read(format!("\x1b]1337;File=inline=1:{}", "A".repeat(1 << 20)).into_bytes());
        let mut reader = view(&mut terminal);
        assert!(reader.read().is_empty());
        terminal.read(b"AAAA\x07".to_vec());
        terminal.catch_up(terminal.catch_up_at.expect("another try"));
        assert_eq!(reader.read(), ["screen"]);
    }
    #[test]
    fn a_phone_has_a_size_of_its_own_only_while_it_shows_the_terminal() {
        let mut terminal = terminal();
        let mut window = view(&mut terminal);
        terminal.resize(1, size(160, 50));
        let cols = |terminal: &Terminal| terminal.engine.size().cols;

        let phone = |terminal: &mut Terminal, id| view_as(terminal, id, SnapshotFormat::Vt, Some(size(48, 40)));
        let _first = phone(&mut terminal, 2);
        assert_eq!(cols(&terminal), 48);
        // Turned to its side, and beside another one.
        terminal.resize(2, size(90, 20));
        let _second = phone(&mut terminal, 3);
        terminal.remove_viewer(2);
        assert_eq!(cols(&terminal), 48);
        terminal.remove_viewer(3);
        assert_eq!(cols(&terminal), 160);

        // The window has another arrangement meanwhile, for which nobody is there yet.
        let _third = phone(&mut terminal, 4);
        terminal.resize(1, size(120, 50));
        assert_eq!(cols(&terminal), 48);
        terminal.remove_viewer(4);
        assert_eq!(cols(&terminal), 120);

        // The user is at the window, and what they want there holds.
        let _fourth = phone(&mut terminal, 5);
        terminal.looked_at.insert(1);
        terminal.resize(1, size(130, 50));
        assert_eq!(cols(&terminal), 130);
        terminal.remove_viewer(5);
        assert_eq!(cols(&terminal), 130);
        assert_eq!(window.read(), ["screen"], "the window follows sizes with its own engine");
    }

    #[test]
    fn a_phone_gets_the_screen_anew_as_its_size_changes() {
        let mut terminal = terminal();
        terminal.read(b"a line of the past".to_vec());
        let mut phone = {
            let (sender, frames) = unbounded_channel();
            let queued = Arc::new(AtomicUsize::new(0));
            terminal.add_viewer(Viewer::new(2, sender, queued.clone(), SnapshotFormat::Vt), Some(size(48, 40)));
            (frames, queued)
        };
        let mut tags = || {
            std::iter::from_fn(|| phone.0.try_recv().ok())
                .map(|frame| (phone.1.fetch_sub(frame.len(), Ordering::Relaxed), frame[0]).1)
                .collect::<Vec<_>>()
        };
        assert_eq!(tags(), [2, 0], "its size, and the screen in it");
        terminal.resize(2, size(90, 20));
        terminal.catch_up(terminal.catch_up_at.expect("soon"));
        assert_eq!(tags(), [2, 0]);
    }
}
