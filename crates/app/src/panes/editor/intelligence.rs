//! What the editor asks language servers, through the daemon that runs them.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Result, anyhow, bail};
use casterm_lang::uri;
use casterm_proto::Request;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, DocumentHighlightProvider, EditorState, HoverProvider,
    RenameProvider, RopeExt, SignatureHelpProvider,
};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CodeActionOrCommand, CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    DocumentHighlight, GotoDefinitionResponse, Hover, InsertTextFormat, LocationLink, Position, Range, SignatureHelp,
    SignatureHelpContext, TextEdit, WorkspaceEdit,
};
use ropey::Rope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{edits, places};
use crate::search;
use crate::window::hub::{ask, request};

/// The language servers of one file.
#[derive(Clone)]
pub struct Intelligence {
    pub path: PathBuf,
    /// The completions the user may choose from.
    offered: Rc<RefCell<Vec<CompletionItem>>>,
    /// Whether the last change of the text was typed. What the user chooses is put in without being asked about.
    is_typed: Rc<Cell<bool>>,
}

impl Intelligence {
    pub fn of(path: &Path) -> Self {
        Self { path: path.to_owned(), offered: Rc::default(), is_typed: Rc::default() }
    }

    /// The completion that made one text of another, if it is what changed it.
    pub fn chosen(&self, before: &Rope, after: &Rope) -> Option<CompletionItem> {
        if self.is_typed.take() {
            return None;
        }
        let mut offered = self.offered.borrow_mut();
        let chosen = offered.iter().position(|item| puts_in(item, before, after))?;
        Some(std::mem::take(&mut *offered).swap_remove(chosen))
    }

    /// Gives an editor everything the file's servers can do.
    pub fn install(&self, editor: &mut EditorState) {
        let provider = Rc::new(self.clone());
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(provider.clone());
        lsp.hover_provider = Some(provider.clone());
        lsp.definition_provider = Some(provider.clone());
        lsp.signature_help_provider = Some(provider.clone());
        lsp.document_highlight_provider = Some(provider.clone());
        lsp.rename_provider = Some(provider.clone());
        lsp.code_action_providers = vec![provider];
        lsp.set_completion_highlighter(Rc::new(|typed, item| match search::letters_of(typed, &item.label) {
            letters if letters.is_empty() => search::letters_of(&typed[start_of_word(typed)..], &item.label),
            letters => letters,
        }));
    }

    /// Hands the daemon the text the next questions are about.
    pub fn tell(&self, text: &Rope, saved: bool, cx: &mut App) {
        request(Request::LspText { path: self.path.clone(), text: Some(text.to_string()), saved }, cx);
    }

    pub fn ask<T: DeserializeOwned + 'static>(
        &self,
        method: &str,
        mut params: Value,
        cx: &mut App,
    ) -> Task<Result<Option<T>>> {
        params["textDocument"] = json!({ "uri": uri(&self.path) });
        let answer = ask(Request::Lsp { path: self.path.clone(), lsp: method.to_owned(), params }, cx);
        cx.spawn(async move |_| {
            let answer = answer.await.map_err(|error| anyhow!(error))?;
            Ok(serde_json::from_value(answer)?)
        })
    }

    pub fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({ "position": places::for_server(text, offset) })
    }
}

impl CompletionProvider for Intelligence {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        self.tell(text, false, cx);
        self.offered.take();
        let start = text.line_start_offset(text.offset_to_point(offset).row);
        let line = text.slice(start..offset).to_string();
        let word = start + start_of_word(&line)..offset;
        let mut params = self.at(text, offset);
        // What the editor calls the trigger is all that was typed since the menu opened.
        params["context"] = match line.chars().next_back().filter(|_| word.is_empty()) {
            Some(typed) => json!({ "triggerKind": 2, "triggerCharacter": typed }),
            None => json!({ "triggerKind": 1 }),
        };
        let answer = self.ask::<CompletionResponse>("textDocument/completion", params, cx);
        let (text, offered) = (text.clone(), self.offered.clone());
        cx.spawn(async move |_| {
            let items = match answer.await? {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            let items = fitting(items, &text, word);
            offered.replace(items.clone());
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        self.is_typed.set(true);
        new_text.chars().next_back().is_some_and(|last| last.is_alphanumeric() || "_.:>\"'/@<".contains(last))
    }
}

/// Where the word starts that a text ends with.
fn start_of_word(text: &str) -> usize {
    text.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$').len()
}

/// The completions that what is typed may become, of all that a server says are possible behind a word, the best first.
fn fitting(mut items: Vec<CompletionItem>, text: &Rope, word: std::ops::Range<usize>) -> Vec<CompletionItem> {
    let place = Range::new(text.offset_to_position(word.start), text.offset_to_position(word.end));
    let shown = |range: &mut Range| *range = places::for_editor(text, *range);
    for item in &mut items {
        match &mut item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => shown(&mut edit.range),
            Some(CompletionTextEdit::InsertAndReplace(edit)) => {
                shown(&mut edit.insert);
                shown(&mut edit.replace);
            }
            // One that does not say what it replaces is for the word.
            None => {
                let new_text = item.insert_text.as_ref().unwrap_or(&item.label).clone();
                item.text_edit = Some(CompletionTextEdit::Edit(TextEdit { range: place, new_text }));
            }
        }
        item.additional_text_edits.iter_mut().flatten().for_each(|edit| shown(&mut edit.range));
    }
    items.sort_by(|a, b| a.sort_text.as_ref().unwrap_or(&a.label).cmp(b.sort_text.as_ref().unwrap_or(&b.label)));
    // One is found by all that it replaces, which may be more than the word, as in `background-co`.
    let start = |item: &CompletionItem| {
        replaced(item).map_or(word.start, |(start, _)| text.position_to_offset(&start).min(word.end))
    };
    let first = items.iter().map(start).min().unwrap_or(word.start);
    let name = |item: &CompletionItem| {
        format!("{}{}", text.slice(first..start(item)), item.filter_text.as_ref().unwrap_or(&item.label))
    };
    let names: Vec<String> = items.iter().map(name).collect();
    let found = search::completing(&text.slice(first..word.end).to_string(), names.iter().map(String::as_str));
    found.into_iter().map(|index| items[index].clone()).collect()
}

/// Where the text starts that a completion replaces, and what it puts there.
fn replaced(item: &CompletionItem) -> Option<(Position, &str)> {
    Some(match item.text_edit.as_ref()? {
        CompletionTextEdit::Edit(edit) => (edit.range.start, &edit.new_text),
        CompletionTextEdit::InsertAndReplace(edit) => (edit.replace.start, &edit.new_text),
    })
}

/// Whether a completion is what made one text of another.
fn puts_in(item: &CompletionItem, before: &Rope, after: &Rope) -> bool {
    let Some((start, new)) = replaced(item) else { return false };
    // Of a snippet, all that is before its first place to fill in is there as it is written.
    let is_snippet = item.insert_text_format == Some(InsertTextFormat::SNIPPET);
    let new = if is_snippet { new.split(['$', '\\']).next().unwrap_or_default() } else { new };
    let start = before.position_to_offset(&start);
    let has = |text: &Rope| start <= text.len() && text.bytes_at(start).take(new.len()).eq(new.bytes());
    !new.is_empty() && has(after) && !has(before)
}

impl HoverProvider for Intelligence {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let (asked, text) = (self.ask::<Hover>("textDocument/hover", self.at(text, offset), cx), text.clone());
        cx.spawn(async move |_| {
            let shown = |hover: Hover| Hover { range: hover.range.map(|it| places::for_editor(&text, it)), ..hover };
            Ok(asked.await?.map(shown))
        })
    }
}

impl DefinitionProvider for Intelligence {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
        let answer = self.ask("textDocument/definition", self.at(text, offset), cx);
        cx.spawn(async move |_| Ok(answer.await?.map(links).unwrap_or_default()))
    }
}

fn links(answer: GotoDefinitionResponse) -> Vec<LocationLink> {
    let link = |place: lsp_types::Location| LocationLink {
        origin_selection_range: None,
        target_uri: place.uri,
        target_range: place.range,
        target_selection_range: place.range,
    };
    match answer {
        GotoDefinitionResponse::Scalar(place) => vec![link(place)],
        GotoDefinitionResponse::Array(places) => places.into_iter().map(link).collect(),
        GotoDefinitionResponse::Link(links) => links,
    }
}

impl SignatureHelpProvider for Intelligence {
    fn signature_help(
        &self,
        text: &Rope,
        offset: usize,
        context: SignatureHelpContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<SignatureHelp>>> {
        // It is asked for as a bracket is typed, which the servers have not heard of yet.
        self.tell(text, false, cx);
        let mut params = self.at(text, offset);
        params["context"] = json!(context);
        self.ask("textDocument/signatureHelp", params, cx)
    }

    fn is_signature_help_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.ends_with(['(', ',', '<'])
    }
}

impl DocumentHighlightProvider for Intelligence {
    fn document_highlights(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<DocumentHighlight>>> {
        let asked = self.ask::<Vec<_>>("textDocument/documentHighlight", self.at(text, offset), cx);
        let text = text.clone();
        cx.spawn(async move |_| {
            let shown = |it: DocumentHighlight| DocumentHighlight { range: places::for_editor(&text, it.range), ..it };
            Ok(asked.await?.unwrap_or_default().into_iter().map(shown).collect())
        })
    }
}

impl RenameProvider for Intelligence {
    fn rename(
        &self,
        text: &Rope,
        offset: usize,
        new_name: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<TextEdit>>> {
        let mut params = self.at(text, offset);
        params["newName"] = json!(new_name);
        let asked = self.ask::<WorkspaceEdit>("textDocument/rename", params, cx);
        let (own, text) = (self.path.clone(), text.clone());
        window.spawn(cx, async move |cx| {
            let Some(edit) = asked.await? else { bail!("The language server knows no name here") };
            let mut files = edits::by_file(&edit);
            let here = files.remove(&own).unwrap_or_default();
            cx.update(|window, cx| edits::apply(files, window, cx))??;
            Ok(here.into_iter().map(|it| TextEdit { range: places::for_editor(&text, it.range), ..it }).collect())
        })
    }
}

impl CodeActionProvider for Intelligence {
    fn id(&self) -> SharedString {
        "language-server".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<CodeAction>>> {
        let text = state.read(cx).text().clone();
        let place = Range::new(places::for_server(&text, range.start), places::for_server(&text, range.end));
        let params = json!({ "range": place, "context": { "diagnostics": [] } });
        let answer = self.ask::<Vec<CodeActionOrCommand>>("textDocument/codeAction", params, cx);
        cx.spawn(async move |_| {
            let actions = answer.await?.unwrap_or_default().into_iter().filter_map(|action| match action {
                CodeActionOrCommand::CodeAction(action) => Some(action),
                CodeActionOrCommand::Command(_) => None,
            });
            Ok(actions.collect())
        })
    }

    fn perform_code_action(
        &self,
        _: Entity<EditorState>,
        action: CodeAction,
        _: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let this = self.clone();
        window.spawn(cx, async move |cx| {
            // A server may leave the edit out until the action is chosen.
            let action = if action.edit.is_some() {
                action
            } else {
                let asked = cx.update(|_, cx| this.ask::<CodeAction>("codeAction/resolve", json!(action), cx))?;
                asked.await?.unwrap_or(action)
            };
            if let Some(edit) = action.edit {
                cx.update(|window, cx| edits::apply(edits::by_file(&edit), window, cx))??;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use lsp_types::{CompletionItem, CompletionTextEdit, InsertTextFormat, Position, Range, TextEdit};
    use ropey::Rope;

    use super::{Intelligence, fitting, start_of_word};

    /// A completion as a server gives it, which replaces what is between two columns of the first line.
    fn completion(label: &str, new_text: &str, columns: Option<(u32, u32)>) -> CompletionItem {
        let place = |column| Position::new(0, column);
        let edit = columns.map(|(start, end)| {
            let new_text = new_text.to_owned();
            CompletionTextEdit::Edit(TextEdit { range: Range::new(place(start), place(end)), new_text })
        });
        CompletionItem { label: label.to_owned(), text_edit: edit, ..CompletionItem::default() }
    }

    #[test]
    fn completions_are_found_by_all_that_they_replace() {
        let found = |text: &str, items: Vec<CompletionItem>| {
            let word = start_of_word(text)..text.len();
            fitting(items, &Rope::from(text), word).into_iter().map(|item| item.label).collect::<Vec<_>>()
        };
        let css = ["color", "background-color", "background-clip"].map(|name| completion(name, name, Some((0, 13))));
        assert_eq!(found("background-co", css.to_vec()), ["background-color"]);
        let plain = ["console", "count", "clear"].map(|name| completion(name, name, None));
        assert_eq!(found("a.co", plain.to_vec()), ["console", "count"]);
        let mixed = vec![completion(".name", "?.name", Some((1, 4))), completion("nave", "nave", None)];
        assert_eq!(found("a.na", mixed), [".name", "nave"]);
    }

    #[test]
    fn a_completion_is_chosen_when_the_text_has_it_without_being_typed() {
        let item = |new_text: &str, is_snippet: bool| {
            let format = is_snippet.then_some(InsertTextFormat::SNIPPET);
            CompletionItem { insert_text_format: format, ..completion("print", new_text, Some((2, 4))) }
        };
        let is_chosen = |item: &CompletionItem, before: &str, after: &str| {
            let servers = Intelligence::of(Path::new("a.py"));
            servers.offered.replace(vec![item.clone()]);
            let chosen = servers.chosen(&before.into(), &after.into()).is_some();
            assert_eq!(servers.offered.borrow().is_empty(), chosen, "what was chosen is not chosen again");
            chosen
        };
        let (plain, call) = (item("print", false), item("print(${1:value})$0", true));
        assert!(is_chosen(&plain, "x pr", "x print"));
        assert!(is_chosen(&call, "x pr", "x print(value)"));
        assert!(!is_chosen(&plain, "x pr", "x pr!"));
        assert!(!is_chosen(&plain, "x print", "x print\nmore"), "it was there already");
        assert!(!is_chosen(&plain, "x pr", "x"), "the text may be shorter than it was");

        let servers = Intelligence::of(Path::new("a.py"));
        servers.offered.replace(vec![plain]);
        servers.is_typed.set(true);
        assert!(servers.chosen(&"x prin".into(), &"x print".into()).is_none(), "its last letter was typed");
    }
}
