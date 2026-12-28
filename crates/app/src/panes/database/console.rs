//! The user's own SQL: a file of the project's for each database, in which the statement at the cursor is run.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use casterm_data::{Suggestion, complete, sql};
use casterm_paper::Folder;
use casterm_proto::database::Table;
use casterm_proto::paths;
use gpui_kit::component::input::{CompletionProvider, EditorState, InputEvent, Position, Rope, RopeExt};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Range, TextEdit,
};

use super::DatabasePane;
use crate::search;
use crate::window::hub::fail;

pub struct Console {
    /// The database it is for, by its name.
    pub on: String,
    pub editor: Entity<EditorState>,
    file: PathBuf,
    /// The text on disk as this pane last wrote or read it.
    saved: String,
    pub knows: Knows,
    _typed: Subscription,
    _save: Task<()>,
    _watch: Task<()>,
}

/// The tables there are, for what is offered while the user types.
pub type Knows = Rc<RefCell<Rc<Vec<Table>>>>;

const SAVE_AFTER: Duration = Duration::from_millis(500);
const SETTLES: Duration = Duration::from_millis(150);
/// More than anyone looks through.
const MOST_OFFERED: usize = 80;

impl Console {
    pub fn new(on: &str, root: &std::path::Path, window: &mut Window, cx: &mut Context<DatabasePane>) -> Self {
        let name: String = on.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
        let file = Folder::of(root).path().join("queries").join(format!("{name}.sql"));
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let knows = Knows::default();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).language("sql").default_value(text.clone());
            editor.set_placeholder("select …   ⌘↩ runs the statement at the cursor", window, cx);
            let lsp = editor.lsp_mut();
            lsp.completion_provider = Some(Rc::new(Offers { knows: knows.clone() }));
            lsp.set_completion_highlighter(Rc::new(|typed, item| {
                search::letters_of(&typed[typed.trim_end_matches(sql::is_of_word).len()..], &item.label)
            }));
            editor
        });
        let typed = cx.subscribe(&editor, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_console_soon(cx);
            }
        });
        // Watched from the start, so its folder must be there.
        let _ = file.parent().map(std::fs::create_dir_all);
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let watch = crate::watch::file(&file, SETTLES, cx, move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| this.console.as_mut().map(|console| console.follow(window, cx)))
            });
        });
        Self {
            on: on.to_owned(),
            editor,
            file,
            saved: text,
            knows,
            _typed: typed,
            _save: Task::ready(()),
            _watch: watch,
        }
    }

    /// Takes in what somebody else wrote, unless the user has written something meanwhile.
    fn follow(&mut self, window: &mut Window, cx: &mut App) {
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        if text != self.saved && *self.editor.read(cx).text() == self.saved.as_str() {
            self.saved.clone_from(&text);
            self.editor.update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
    }

    pub fn save(&mut self, cx: &mut App) {
        let text = self.editor.read(cx).text().to_string();
        if text == self.saved {
            return;
        }
        match paths::write(&self.file, &text) {
            Ok(()) => self.saved = text,
            Err(error) => fail(format!("The SQL is not saved: {error}"), cx),
        }
    }

    /// What is run: every selected statement, or the one the cursor is in.
    pub fn meant(&self, cx: &App) -> Vec<String> {
        let editor = self.editor.read(cx);
        let (text, selected) = (editor.text().to_string(), editor.selected_range());
        let statements = if selected.is_empty() {
            sql::statement_at(&text, editor.cursor()).into_iter().collect()
        } else {
            let of_selected = sql::statements(&text[selected.clone()]).into_iter();
            of_selected.map(|at| at.start + selected.start..at.end + selected.start).collect::<Vec<_>>()
        };
        statements.into_iter().map(|at| text[at].to_owned()).collect()
    }

    /// Puts a statement behind the others, with the cursor in it.
    pub fn add(&self, statement: &str, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().to_string();
            let before = text.trim_end();
            let end = if before.is_empty() || before.ends_with(';') { "" } else { ";" };
            let between = if before.is_empty() { "" } else { "\n\n" };
            let whole = format!("{before}{end}{between}{statement};\n");
            let line = whole.trim_end().lines().count().saturating_sub(1) as u32;
            editor.set_value(whole, window, cx);
            editor.set_cursor_position(Position::new(line, 0), window, cx);
            editor.focus(window, cx);
        });
    }
}

impl DatabasePane {
    fn save_console_soon(&mut self, cx: &mut Context<Self>) {
        let save = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |this, cx| this.save_console(cx));
        });
        if let Some(console) = &mut self.console {
            console._save = save;
        }
    }

    pub fn save_console(&mut self, cx: &mut App) {
        if let Some(console) = &mut self.console {
            console.save(cx);
        }
    }
}

struct Offers {
    knows: Knows,
}

impl CompletionProvider for Offers {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        _: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let whole = text.to_string();
        let (place, offers) = complete(&whole, offset, &self.knows.borrow());
        let word = &whole[place.clone()];
        let range = Range::new(text.offset_to_position(place.start), text.offset_to_position(place.end));
        let order = search::completing(word, offers.iter().map(|offer| offer.label.as_str()));
        let items = order.into_iter().take(MOST_OFFERED).enumerate().map(|(at, index)| item(&offers[index], at, range));
        Task::ready(Ok(CompletionResponse::Array(items.collect())))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().next_back().is_some_and(|last| sql::is_of_word(last) || ". ".contains(last))
    }
}

fn item(offer: &Suggestion, at: usize, range: Range) -> CompletionItem {
    use casterm_data::Is;
    let new_text = offer.insert.clone().unwrap_or_else(|| offer.label.clone());
    CompletionItem {
        label: offer.label.clone(),
        detail: (!offer.detail.is_empty()).then(|| offer.detail.clone()),
        kind: Some(match offer.is {
            Is::Condition => CompletionItemKind::REFERENCE,
            Is::Column => CompletionItemKind::FIELD,
            Is::Table => CompletionItemKind::STRUCT,
            Is::Schema => CompletionItemKind::MODULE,
            Is::Function => CompletionItemKind::FUNCTION,
            Is::Keyword => CompletionItemKind::KEYWORD,
        }),
        sort_text: Some(format!("{at:05}")),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
        ..CompletionItem::default()
    }
}
