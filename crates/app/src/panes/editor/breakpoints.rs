//! Breakpoints as the user sets them: where a program stops, what has to hold for that, and what it writes instead.

use casterm_proto::Request;
use casterm_proto::debugger::Breakpoint;
use casterm_proto::request::Debugging;
use gpui_kit::*;

use super::EditorPane;
use super::file::TextFile;
use crate::window::commands::*;
use crate::window::hub::{Hub, ask_for_text, request};

/// What a breakpoint may have besides its line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum More {
    /// What has to hold for it to stop.
    Condition,
    /// What it writes instead of stopping.
    Log,
}

impl More {
    fn of(self, breakpoint: &mut Breakpoint) -> &mut Option<String> {
        match self {
            Self::Condition => &mut breakpoint.condition,
            Self::Log => &mut breakpoint.log,
        }
    }
}

impl TextFile {
    pub fn breakpoint(&self, line: u32, cx: &App) -> Option<Breakpoint> {
        let hub = Hub::of(cx).read(cx);
        hub.debugger.breakpoints.iter().find(|it| it.path == self.intelligence.path && it.line == line).cloned()
    }

    pub fn toggle_breakpoint(&self, line: u32, cx: &mut App) {
        let path = self.intelligence.path.clone();
        let action = match self.breakpoint(line, cx) {
            Some(_) => Debugging::Clear { path, line },
            None => Debugging::Break { path, line, condition: None, log: None },
        };
        request(Request::Debug { cwd: None, pane: None, action }, cx);
    }
}

impl EditorPane {
    pub fn breakpoint_at_cursor(&mut self, _: &ToggleBreakpoint, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.text() {
            text.toggle_breakpoint(text.place(cx).0, cx);
        }
    }

    pub fn breakpoint_condition(&mut self, _: &BreakpointCondition, _: &mut Window, cx: &mut Context<Self>) {
        self.ask_for_more(More::Condition, cx);
    }

    pub fn breakpoint_log(&mut self, _: &BreakpointLog, _: &mut Window, cx: &mut Context<Self>) {
        self.ask_for_more(More::Log, cx);
    }

    /// Asks what the breakpoint at the cursor is to have, which sets one where there is none. Nothing takes it away again.
    fn ask_for_more(&mut self, more: More, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        let (path, line) = (text.intelligence.path.clone(), text.place(cx).0);
        let known = text.breakpoint(line, cx);
        let words = String::new();
        let breakpoint = known.unwrap_or(Breakpoint { path, line, words, condition: None, log: None, verified: true });
        let title = match more {
            More::Condition => format!("Stop at line {line} only where this holds, such as total > 5"),
            More::Log => format!("Write this at line {line} instead of stopping, such as total is {{total}}"),
        };
        let before = more.of(&mut breakpoint.clone()).clone().unwrap_or_default();
        ask_for_text(title, before, cx, move |words, _, cx| {
            let mut changed = breakpoint.clone();
            *more.of(&mut changed) = Some(words).filter(|words| !words.is_empty());
            let Breakpoint { path, line, condition, log, .. } = changed;
            let action = Debugging::Break { path, line, condition, log };
            request(Request::Debug { cwd: None, pane: None, action }, cx);
        });
    }
}
