//! One open file: its text and its marks, kept in step with the disk.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_lang::Language;
use casterm_lang::testing::Test;
use casterm_lang::text::{self, Form};
use casterm_proto::debugger::DebuggerState;
use casterm_proto::location::Selection;
use casterm_proto::{Location, paths};
use gpui_kit::component::input::{
    EditorState, GutterColumn, GutterDecoration, GutterDecorationCollection, InputEvent, LineDecorationCollection,
    RopeExt, TabSize, ToggleCodeActions,
};
use gpui_kit::*;
use lsp_types::CompletionItem;

use super::EditorPane;
use super::http::Requests;
use super::intelligence::Intelligence;
use super::marks::{Change, DebugMarks, Marks, changes};
use super::{edits, places};
use crate::window::hub::Hub;
use crate::window::theme::ActiveTones;

pub struct OpenFile {
    pub path: PathBuf,
    /// Where it is, as people read it.
    pub folder: SharedString,
    pub content: Content,
    /// Saves it once the user pauses, and looks for the tests in it.
    pub saving: Task<()>,
    pub looking: Task<()>,
    _watch: Task<()>,
    _followed: Option<[Subscription; 2]>,
}

pub enum Content {
    Text(Box<TextFile>),
    Picture,
    /// Why it cannot be shown.
    Unreadable(SharedString),
}

pub struct TextFile {
    pub editor: Entity<EditorState>,
    pub intelligence: Intelligence,
    /// The text on disk when it was last read or written, and its form there.
    saved: String,
    form: Form,
    pub dirty: bool,
    /// Whether the file is on disk, as a new one is not until it is saved.
    on_disk: bool,
    /// Whether nobody may write it, as what a language server wrote of a package.
    pub is_only_read: bool,
    pub trouble: Option<Trouble>,
    /// Whether a Markdown file shows as a document.
    pub preview: bool,
    pub problems: (usize, usize),
    /// What the language servers found, and what went wrong with tests at their lines.
    found: Vec<lsp_types::Diagnostic>,
    pub failures: Vec<lsp_types::Diagnostic>,
    /// The requests in it, if it is a file of those.
    pub requests: Option<Requests>,
    /// The tests in the text as it was a moment ago, and where their project starts.
    pub tests: Rc<Vec<Test>>,
    pub root: PathBuf,
    pub marks: Marks,
    shown_marks: LineDecorationCollection,
    /// The text as it was when it changed last.
    last: ropey::Rope,
    changes: GutterDecorationCollection,
    _changes: Task<()>,
}

/// A file as one editor leaves it to the next.
pub struct Left {
    path: PathBuf,
    /// The row the cursor is on, from 1.
    line: u32,
    preview: bool,
    unsaved: Option<Unsaved>,
}

/// Text that is not in its file yet, with what the file held before it.
struct Unsaved {
    text: String,
    saved: String,
    on_disk: bool,
}

/// Why a file's text and the disk do not come together on their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// Both changed the same lines.
    Conflict,
    /// The file was removed.
    Gone,
    /// It could not be written.
    Unwritten(String),
}

/// Larger files are not for reading.
const LARGEST: u64 = 24 << 20;

/// What servers have a completion do that is followed by another, as the name of a property by its value. The command is
/// VS Code's, and other editors know it too.
const ASKS_FOR_MORE: &str = "editor.action.triggerSuggest";

const DISK_SETTLES: Duration = Duration::from_millis(60);
/// How much of a selection agents are told.
const QUOTED: usize = 80;

impl OpenFile {
    pub fn open(path: &Path, window: &mut Window, cx: &mut Context<EditorPane>) -> Self {
        let content = match read(path) {
            _ if is_picture(path) => Content::Picture,
            Ok(read) => Content::Text(Box::new(TextFile::new(path, read, window, cx))),
            Err(why) => Content::Unreadable(why.into()),
        };
        let (saving, looking, watch) = (Task::ready(()), Task::ready(()), Self::watch(path, window, cx));
        let folder = path.parent().map(place_of).unwrap_or_default().into();
        let mut file = Self { path: path.to_owned(), folder, content, saving, looking, _watch: watch, _followed: None };
        let own = path.to_owned();
        file._followed = file.text().map(|text| {
            let typed = cx.subscribe_in(&text.editor, window, move |pane, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    pane.with_text(&own, cx, |text, cx| text.written(window, cx));
                    pane.save_soon(&own, window, cx);
                    pane.look_into(&own, cx);
                }
            });
            [typed, cx.observe(&text.editor, |pane, _, cx| pane.tell_location(cx))]
        });
        file
    }

    pub fn leave(&self, cx: &App) -> Left {
        let text = self.text();
        let unsaved = text.filter(|text| text.dirty).map(|text| Unsaved {
            text: text.value(cx),
            saved: text.saved.clone(),
            on_disk: text.on_disk,
        });
        Left {
            path: self.path.clone(),
            line: text.map_or(1, |text| text.place(cx).0),
            preview: text.is_some_and(|text| text.preview),
            unsaved,
        }
    }

    /// Opens a file as another editor left it.
    pub fn take_over(left: Left, window: &mut Window, cx: &mut Context<EditorPane>) -> Self {
        let mut file = Self::open(&left.path, window, cx);
        let Some(text) = file.text_mut() else { return file };
        text.preview = left.preview;
        if let Some(unsaved) = left.unsaved {
            text.replace(&unsaved.text, window, cx);
            // As if it had been read here then, so that what the disk has since is told from what the user wrote.
            (text.saved, text.on_disk) = (unsaved.saved, unsaved.on_disk);
            text.changed(cx);
            text.follow_disk(window, cx);
        }
        text.reveal(left.line, window, cx);
        file
    }

    fn watch(path: &Path, window: &Window, cx: &mut Context<EditorPane>) -> Task<()> {
        let (pane, window, own) = (cx.weak_entity(), window.window_handle(), path.to_owned());
        crate::watch::file(path, DISK_SETTLES, cx, move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                pane.update(cx, |pane, cx| pane.with_text(&own, cx, |text, cx| text.follow_disk(window, cx)))
            });
        })
    }

    pub fn text(&self) -> Option<&TextFile> {
        match &self.content {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn text_mut(&mut self) -> Option<&mut TextFile> {
        match &mut self.content {
            Content::Text(text) => Some(text),
            _ => None,
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.text().is_some_and(|text| text.dirty)
    }

    pub fn is_markdown(&self) -> bool {
        self.path.extension().is_some_and(|ending| ending == "md" || ending == "markdown")
    }
}

/// The way to a folder from the project it is in, or else from the user's home.
fn place_of(folder: &Path) -> String {
    let above = casterm_git::checkout(folder).and_then(|root| root.parent().map(Path::to_owned));
    match above.and_then(|above| folder.strip_prefix(above).ok()) {
        Some(way) => way.iter().map(|part| part.to_string_lossy()).collect::<Vec<_>>().join(" / "),
        None => paths::short(folder),
    }
}

fn is_picture(path: &Path) -> bool {
    let ending = path.extension().map(|ending| ending.to_string_lossy().to_lowercase()).unwrap_or_default();
    ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"].contains(&ending.as_str())
}

/// A file's text, with its form on disk.
pub fn read(path: &Path) -> Result<(String, Form), String> {
    match std::fs::metadata(path) {
        Ok(data) if data.len() > LARGEST => return Err("This file is too large to edit.".into()),
        Ok(data) if data.is_dir() => return Err("This is a folder.".into()),
        // A new file starts empty and is made as it is saved.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error.to_string()),
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    text::read(&bytes).ok_or_else(|| "This is no text file.".into())
}

/// The indentation a text uses: that of its first indented line.
fn indentation(text: &str) -> TabSize {
    let indented = text.lines().take(2000).find(|line| line.starts_with([' ', '\t']) && !line.trim().is_empty());
    match indented {
        Some(line) if line.starts_with('\t') => TabSize { tab_size: 4, hard_tabs: true },
        Some(line) => {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            TabSize { tab_size: if spaces == 2 { 2 } else { 4 }, hard_tabs: false }
        }
        None => TabSize { tab_size: 4, hard_tabs: false },
    }
}

/// The name of a file's language as the highlighter knows it.
pub fn highlight_of(path: &Path) -> &'static str {
    Language::of(path).map_or("text", |(name, language)| language.highlight(name))
}

/// Whether a file's long lines wrap, as those of prose do.
pub fn wraps(path: &Path) -> bool {
    highlight_of(path) == "markdown"
}

/// An editor for a file's text.
pub fn editor_for(path: &Path, text: &str, window: &mut Window, cx: &mut Context<EditorState>) -> EditorState {
    let mut editor = EditorState::new(window, cx)
        .language(highlight_of(path))
        .line_number(true)
        .folding(true)
        .indent_guides(true)
        .auto_close(true)
        .smart_indent(true)
        .tab_size(indentation(text))
        .scroll_beyond_last_line(Some(8))
        .gutter_order([GutterColumn::Decorations, GutterColumn::FoldIcons])
        .default_value(text.to_owned());
    editor.set_soft_wrap(wraps(path), window, cx);
    editor
}

impl TextFile {
    fn new(path: &Path, (text, form): (String, Form), window: &mut Window, cx: &mut App) -> Self {
        let intelligence = Intelligence::of(path);
        let editor = cx.new(|cx| {
            let mut editor = editor_for(path, &text, window, cx);
            intelligence.install(&mut editor);
            editor
        });
        let (requests, shown_marks, changes) = editor.update(cx, |editor, cx| {
            (
                casterm_http::has_requests(path).then(|| Requests::new(editor, cx)),
                editor.create_line_decorations_collection(Rc::new(Marks::default()), cx),
                editor.create_gutter_decorations_collection(Vec::new(), cx),
            )
        });
        let mut file = Self {
            editor,
            intelligence,
            saved: text,
            form,
            dirty: false,
            on_disk: path.exists(),
            is_only_read: false,
            trouble: None,
            preview: false,
            problems: (0, 0),
            found: Vec::new(),
            failures: Vec::new(),
            requests,
            tests: Rc::default(),
            root: PathBuf::new(),
            marks: Marks::default(),
            shown_marks,
            last: ropey::Rope::new(),
            changes,
            _changes: Task::ready(()),
        };
        file.last = file.rope(cx);
        file.follow_rights();
        file.intelligence.tell(&file.last, false, cx);
        file.refresh_changes(cx);
        file.read_requests(cx);
        file.show_debugger(&Hub::of(cx).read(cx).debugger.clone(), cx);
        file
    }

    /// Lets the user change the text only if the file can be written.
    fn follow_rights(&mut self) {
        let file = std::fs::metadata(&self.intelligence.path);
        self.is_only_read = file.is_ok_and(|file| file.permissions().readonly());
    }

    pub fn rope(&self, cx: &App) -> ropey::Rope {
        self.editor.read(cx).text().clone()
    }

    pub fn value(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    /// Takes note of the text the file has on disk now.
    fn settled(&mut self, saved: String, cx: &mut App) {
        let text = self.rope(cx);
        self.dirty = text != saved.as_str();
        (self.saved, self.on_disk, self.trouble) = (saved, true, None);
        self.intelligence.tell(&text, !self.dirty, cx);
        self.refresh_changes(cx);
    }

    /// Takes note of what the user wrote, with their keys or from the completions, and shows what a completion leaves them
    /// to fill in: values, or the parameters of a call, which the editor shows by itself only for a bracket that is typed.
    fn written(&mut self, window: &mut Window, cx: &mut App) {
        let before = self.last.clone();
        let Some(chosen) = self.intelligence.completions.chosen(&before, &self.rope(cx)) else {
            return self.changed(cx);
        };
        // Before the servers hear of the new text, as it is about the one they offered it for.
        self.import(chosen.clone(), before, window, cx);
        self.changed(cx);
        let is_at_argument = self.is_at_first_argument(cx);
        self.editor.update(cx, |editor, cx| {
            if chosen[0].command.as_ref().is_some_and(|next| next.command == ASKS_FOR_MORE) {
                editor.show_completions(window, cx);
            } else if is_at_argument {
                editor.show_signature_help(window, cx);
            }
        });
    }

    /// Adds the import that a chosen completion needs, or asks which one where several modules have its name.
    fn import(&self, chosen: Vec<CompletionItem>, before: ropey::Rope, window: &mut Window, cx: &mut App) {
        let imports = self.intelligence.imports_of(chosen, &before, cx);
        let (editor, servers) = (self.editor.downgrade(), self.intelligence.clone());
        let import = window.spawn(cx, async move |cx| {
            let imports = imports.await;
            editor.update_in(cx, |editor, window, cx| {
                let now = editor.text().clone();
                let mut imports: Vec<_> = imports.into_iter().filter_map(|it| it.carried(&before, &now)).collect();
                if imports.len() < 2 {
                    imports.pop().into_iter().for_each(|it| edits::change(editor, it.into_changes(), window, cx));
                } else if editor.focus_handle(cx).is_focused(window) {
                    let actions = imports.into_iter().map(|it| it.into_action(&servers.path, &now));
                    servers.completions.imports.replace(actions.collect());
                    window.defer(cx, |window, cx| window.dispatch_action(ToggleCodeActions.boxed_clone(), cx));
                }
            })
        });
        import.detach();
    }

    fn is_at_first_argument(&self, cx: &App) -> bool {
        let editor = self.editor.read(cx);
        let next = editor.selected_range().start;
        next > 0 && editor.text().byte(next - 1) == b'('
    }

    /// Takes note that the text is another one.
    pub fn changed(&mut self, cx: &mut App) {
        let text = self.rope(cx);
        self.dirty = text.len() != self.saved.len() || text != self.saved.as_str();
        self.intelligence.tell(&text, false, cx);
        self.forget_failures(cx);
        self.read_requests(cx);
        let before = std::mem::replace(&mut self.last, text);
        if !self.marks.is_empty() {
            self.marks.moved(&before.to_string(), &self.last.to_string());
            self.show_marks(cx);
        }
    }

    /// Writes the text to the file, whatever the file holds.
    pub fn save(&mut self, cx: &mut App) {
        let text = self.value(cx);
        let write = |bytes| {
            if let Some(folder) = self.intelligence.path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&self.intelligence.path, bytes)
        };
        match self.form.write(&text).and_then(|bytes| write(bytes).map_err(|error| error.to_string())) {
            Ok(()) => self.settled(text, cx),
            Err(why) => self.trouble = Some(Trouble::Unwritten(why)),
        }
    }

    /// Whether the user is in the middle of putting a character together, which nothing should disturb.
    pub fn is_composing(&self, cx: &App) -> bool {
        self.editor.read(cx).is_composing()
    }

    /// Takes in what changed on disk, together with text that is not saved yet, unless both changed the same lines.
    pub fn follow_disk(&mut self, window: &mut Window, cx: &mut App) {
        if !self.intelligence.path.exists() {
            // The text stays, since what replaces a file may remove it first.
            self.trouble = self.on_disk.then_some(Trouble::Gone);
            return;
        }
        self.follow_rights();
        let Ok((text, form)) = read(&self.intelligence.path) else { return };
        if text == self.saved {
            self.form = form;
            self.trouble.take_if(|trouble| *trouble == Trouble::Gone);
            return;
        }
        if self.is_composing(cx) {
            return;
        }
        let own = if self.dirty { text::merge(&self.saved, &self.value(cx), &text) } else { Some(text.clone()) };
        match own {
            Some(own) => {
                self.form = form;
                self.replace(&own, window, cx);
                self.settled(text, cx);
            }
            None => self.trouble = Some(Trouble::Conflict),
        }
    }

    pub fn take_disk(&mut self, window: &mut Window, cx: &mut App) {
        let Ok((text, form)) = read(&self.intelligence.path) else { return };
        self.form = form;
        self.replace(&text, window, cx);
        self.settled(text, cx);
    }

    /// Puts another text in, changing only what differs.
    pub fn replace(&self, new: &str, window: &mut Window, cx: &mut App) {
        let changes = text::changes(&self.value(cx), &self.form.lines(new.to_owned()));
        self.editor.update(cx, |editor, cx| {
            // It is only the user who may not change it, as the editor is told again when it is drawn.
            editor.set_readonly(false, cx);
            edits::change(editor, changes, window, cx);
        });
    }

    pub fn reveal(&self, line: u32, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| {
            let position = lsp_types::Position { line: line.saturating_sub(1), character: 0 };
            editor.set_cursor_position(position, window, cx);
        });
    }

    pub fn show_problems(&mut self, problems: &serde_json::Value, cx: &mut App) {
        let mut problems: Vec<lsp_types::Diagnostic> = serde_json::from_value(problems.clone()).unwrap_or_default();
        let text = self.rope(cx);
        for range in problems.iter_mut().map(|problem| &mut problem.range) {
            *range = places::for_editor(&text, *range);
            let lsp_types::Range { start, end } = range;
            // Something that is missing has no characters to mark, but one beside it.
            if start == end {
                start.character = start.character.saturating_sub(1);
                end.character = end.character.max(1);
            }
        }
        self.found = problems;
        self.show_all_problems(cx);
    }

    /// Takes what is wrong with a text that no language server knows.
    pub fn take_problems(&mut self, problems: Vec<lsp_types::Diagnostic>, cx: &mut App) {
        self.found = problems;
        self.show_all_problems(cx);
    }

    /// Marks what is wrong with the text, whoever says so.
    pub fn show_all_problems(&mut self, cx: &mut App) {
        let mut problems: Vec<_> = self.found.iter().chain(&self.failures).cloned().collect();
        // The editor finds them by where they are, and servers give them in any order.
        problems.sort_by_key(|problem| (problem.range.start, problem.range.end));
        let count = |severity| problems.iter().filter(|it| it.severity == Some(severity)).count();
        self.problems = (count(lsp_types::DiagnosticSeverity::ERROR), count(lsp_types::DiagnosticSeverity::WARNING));
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            // One that is settled does not stay over the text.
            let popover = editor.diagnostic_popover();
            if popover.is_some_and(|shown| !problems.iter().any(|problem| problem.message == *shown.message)) {
                editor.clear_diagnostic_popover(cx);
            }
            if let Some(shown) = editor.diagnostics_mut() {
                shown.reset(&text);
                shown.extend(problems);
            }
            cx.notify();
        });
    }

    pub fn show_debugger(&mut self, state: &DebuggerState, cx: &mut App) {
        self.marks.debugger = DebugMarks::of(&self.intelligence.path, state);
        self.show_marks(cx);
    }

    pub fn show_marks(&self, cx: &mut App) {
        self.shown_marks.set_provider(Rc::new(self.marks.clone()), cx);
    }

    /// Marks what changed since the last commit.
    pub fn refresh_changes(&mut self, cx: &mut App) {
        let path = self.intelligence.path.clone();
        let found = cx.background_spawn(async move { changes(&path) });
        let (editor, marks) = (self.editor.downgrade(), self.changes.clone());
        self._changes = cx.spawn(async move |cx| {
            let found = found.await;
            cx.update(|cx| {
                let Some(editor) = editor.upgrade() else { return };
                let text = editor.read(cx).text().clone();
                let rows = text.len_lines(ropey::LineType::LF_CR);
                let at = |row: usize| text.line_start_offset(row.min(rows.saturating_sub(1)));
                let tones = cx.tones();
                let marked = found
                    .into_iter()
                    .map(|(rows, change)| {
                        let color = match change {
                            Change::Added => tones.done.ink,
                            Change::Modified => tones.works.ink,
                            Change::Removed => tones.failed.ink,
                        };
                        GutterDecoration::new(at(rows.start)..at(rows.end)).with_color(color)
                    })
                    .collect();
                marks.set(marked, cx);
            });
        });
    }

    /// Where the user is in it, for agents.
    pub fn location(&self, cx: &App) -> Location {
        let editor = self.editor.read(cx);
        let (text, selected, cursor) = (editor.text(), editor.selected_range(), editor.cursor_position());
        let row = |offset| text.offset_to_position(offset).line + 1;
        let selection = (!selected.is_empty()).then(|| {
            let (from, to) = (row(selected.start), row(selected.end));
            // A selection that ends where a line starts has nothing of that line.
            let to = if to > from && text.line_start_offset(to as usize - 1) == selected.end { to - 1 } else { to };
            let within = (row(selected.end) == from).then(|| text.slice(selected.clone()));
            let text = within.map(|text| match text.chars().count() {
                ..=QUOTED => text.to_string(),
                _ => text.chars().take(QUOTED).chain(['…']).collect(),
            });
            Selection { from, to, text }
        });
        let word = selection.is_none().then(|| self.word_at_cursor(cx)).filter(|word| !word.is_empty());
        Location {
            path: self.intelligence.path.clone(),
            line: Some(cursor.line + 1),
            column: Some(cursor.character + 1),
            word,
            selection,
            errors: self.problems.0,
        }
    }

    /// The row the cursor is on, from 1, and what is selected.
    pub fn place(&self, cx: &App) -> (u32, String) {
        let editor = self.editor.read(cx);
        (editor.cursor_position().line + 1, editor.selected_value().to_string())
    }
}
