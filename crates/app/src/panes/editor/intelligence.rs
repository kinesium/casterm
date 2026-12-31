//! What the editor asks language servers, through the daemon that runs them.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Result, anyhow, bail};
use casterm_lang::uri;
use casterm_proto::Request;
use gpui_kit::component::input::{
    CodeActionProvider, DefinitionProvider, DocumentHighlightProvider, EditorState, HoverProvider, RenameProvider,
    SignatureHelpProvider,
};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CodeActionOrCommand, DocumentHighlight, Documentation, GotoDefinitionResponse, Hover, LocationLink,
    Range, SignatureHelp, SignatureHelpContext, TextEdit, WorkspaceEdit,
};
use ropey::Rope;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::completions::Completions;
use super::{edits, places};
use crate::window::hub::{ask, request};

/// The language servers of one file.
#[derive(Clone)]
pub struct Intelligence {
    pub path: PathBuf,
    pub completions: Completions,
}

impl Intelligence {
    pub fn of(path: &Path) -> Self {
        Self { path: path.to_owned(), completions: Completions::default() }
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
        lsp.set_completion_highlighter(Rc::new(super::completions::letters_of));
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
        let asked = self.ask::<SignatureHelp>("textDocument/signatureHelp", params, cx);
        cx.spawn(async move |_| {
            let mut help = asked.await?;
            for signature in help.iter_mut().flat_map(|help| &mut help.signatures) {
                let parameters = signature.parameters.iter_mut().flatten().map(|it| &mut it.documentation);
                parameters.chain([&mut signature.documentation]).flatten().for_each(shorten);
            }
            Ok(help)
        })
    }

    fn is_signature_help_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.ends_with(['(', ',', '<'])
    }
}

/// Leaves the first paragraph of what is said about a call, as it lies over the code that is being written. The card over
/// its name says it all.
fn shorten(documentation: &mut Documentation) {
    let text = match documentation {
        Documentation::String(text) => text,
        Documentation::MarkupContent(markup) => &mut markup.value,
    };
    let start = text.len() - text.trim_start().len();
    if let Some(end) = text[start..].find("\n\n") {
        text.truncate(start + end);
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
        // The menu is where the user says which import they want, too.
        let imports = self.completions.imports.take();
        if !imports.is_empty() {
            return Task::ready(Ok(imports));
        }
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
