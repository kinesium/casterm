//! The tests in a text: their signs beside its lines, running them from there, and what went wrong at the lines where it
//! did.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, UNIX_EPOCH};

use casterm_lang::testing::{self, Test};
use casterm_proto::Request;
use casterm_proto::testing::{Outcome, Tested, Tests};
use gpui_kit::component::input::RopeExt;
use gpui_kit::*;
use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};

use super::EditorPane;
use super::file::TextFile;
use super::marks::Start;
use crate::panes::testing::Sign;
use crate::window::commands::*;
use crate::window::hub::{request, state, tell, tests_of};
use crate::window::island::Note;

/// Tests are looked for once the user pauses this long, and not with every letter.
const PAUSES: Duration = Duration::from_millis(250);
/// As much of what went wrong as is said at its line.
const SAID: usize = 6;

impl EditorPane {
    /// Finds the tests in a text, once it stays as it is for a moment.
    pub fn look_for_tests(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(at) = self.position(path).filter(|_| testing::may_be_in(path)) else { return };
        let root = self.root_of(path, cx);
        let Some(text) = self.files[at].text_mut() else { return };
        text.root = root;
        let (own, rope) = (path.to_owned(), text.rope(cx));
        self.files[at].looking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSES).await;
            let looked_at = own.clone();
            let found = cx.background_spawn(async move { testing::find(&looked_at, &rope.to_string()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.with_text(&own, cx, |text, cx| {
                    text.tests = Rc::new(found);
                    text.show_tests(cx);
                });
            });
        });
    }

    /// Where the project of a file starts, as the daemon tells projects apart: at its checkout, or else at its session.
    pub fn root_of(&self, path: &Path, cx: &App) -> PathBuf {
        let of_session = || {
            let state = state(cx);
            let root = state.session(state.place(self.pane)?.0)?.root.clone();
            path.starts_with(&root).then_some(root)
        };
        let beside = || path.parent().unwrap_or(path).to_owned();
        casterm_git::checkout(path).or_else(of_session).unwrap_or_else(beside)
    }

    pub fn run_test(&mut self, _: &RunTest, window: &mut Window, cx: &mut Context<Self>) {
        self.run_at_cursor(false, window, cx);
    }

    pub fn debug_test(&mut self, _: &DebugTest, window: &mut Window, cx: &mut Context<Self>) {
        self.run_at_cursor(true, window, cx);
    }

    /// Runs the test or the group the cursor is in, or all of the file outside of them.
    fn run_at_cursor(&mut self, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text() else { return };
        if text.requests.is_some() {
            return self.send_request(&SendRequest, window, cx);
        }
        if text.tests.is_empty() {
            return tell(Note::new("There is no test in this file"), cx);
        }
        let names = testing::at_line(&text.tests, text.place(cx).0).map(|test| test.names.clone());
        self.run_tests(names.unwrap_or_default(), debug, window, cx);
    }

    /// Runs what has some names in the shown file, with what the user has written so far in any.
    pub fn run_tests(&mut self, names: Vec<String>, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all(window, cx);
        let Some(text) = self.text() else { return };
        let tests = Tests { path: text.intelligence.path.clone(), names };
        request(Request::test(text.root.clone(), vec![tests], debug), cx);
    }
}

impl TextFile {
    /// The test whose name is on a line, where its sign is there too.
    pub fn test_at_sign(&self, line: u32, cx: &App) -> Option<&Test> {
        self.tests.iter().find(|test| test.line == line).filter(|_| self.breakpoint(line, cx).is_none())
    }

    /// Shows what became of the tests in the text, and what went wrong.
    pub fn show_tests(&mut self, cx: &mut App) {
        if self.requests.is_some() {
            return;
        }
        let known = if self.tests.is_empty() { None } else { tests_of(&self.root, cx) };
        let known = known.unwrap_or_default();
        let path = &self.intelligence.path;
        let own: Vec<&Tested> = known.results.iter().filter(|result| result.path == *path).collect();
        let signs = self.tests.iter().map(|test| {
            let sign = Sign::of(path, &test.names, &known, own.iter().copied());
            (test.line.saturating_sub(1) as usize, Start::Test(sign))
        });
        self.marks.starts = signs.collect();
        self.show_marks(cx);

        // They are at the lines of the text that ran.
        let written = std::fs::metadata(path).and_then(|file| file.modified()).ok();
        let written = written.and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |at| at.as_secs());
        let is_of_text = |result: &&&Tested| !self.dirty && result.at >= written;
        let text = self.rope(cx);
        let failed = own.iter().filter(|result| result.outcome == Outcome::Failed).filter(is_of_text);
        self.failures = failed.filter_map(|result| failure(result, &text)).collect();
        self.show_all_problems(cx);
    }

    /// Lets go of what went wrong in a text that is another one now.
    pub fn forget_failures(&mut self, cx: &mut App) {
        if !std::mem::take(&mut self.failures).is_empty() {
            self.show_all_problems(cx);
        }
    }
}

/// What went wrong with a test, as a problem at its line.
fn failure(result: &Tested, text: &ropey::Rope) -> Option<Diagnostic> {
    let row = result.line?.checked_sub(1).filter(|row| (*row as usize) < text.lines_len())?;
    let line = text.slice_line(row as usize).to_string();
    let (from, to) = (line.len() - line.trim_start().len(), line.trim_end().len());
    let at = |byte: usize| Position::new(row, line[..byte].encode_utf16().count() as u32);
    let name = result.case.as_ref().or(result.names.last())?;
    let said = result.message.as_deref().unwrap_or_default().lines().take(SAID).collect::<Vec<_>>().join("\n");
    Some(Diagnostic {
        range: Range::new(at(from.min(to)), at(to)),
        severity: Some(DiagnosticSeverity::ERROR),
        source: Some("test".into()),
        message: format!("{name}: {said}"),
        ..Diagnostic::default()
    })
}
