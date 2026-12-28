//! The requests in an `.http` text: their colors, their signs beside its lines, sending them from there, what may come
//! next as one is written, and what its variables stand for.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use anyhow::Result;
use casterm_http::{File, Is, Sources, Suggestion, environment};
use casterm_proto::http::{Exchanges, Of, Which};
use gpui_kit::component::input::{
    CompletionProvider, EditorState, HoverProvider, Rope, RopeExt, TextDecorationCollection,
};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, Diagnostic,
    DiagnosticSeverity, Hover, HoverContents, MarkupContent, MarkupKind, Range, TextEdit,
};

use super::EditorPane;
use super::file::TextFile;
use super::marks::Start;
use crate::panes::requests::{self, Sign, colors};
use crate::search::{self, Place};
use crate::window::commands::*;
use crate::window::hub::{exchanges_of, fail, tell};
use crate::window::island::Note;

/// What is known of a text with requests.
pub struct Requests {
    colors: TextDecorationCollection,
    /// The requests as they were read last, and what their variables stand for.
    pub knows: Knows,
}

/// Shared with the editor, which asks it what may come next.
pub type Knows = Rc<RefCell<Rc<Sources>>>;

/// Variables are looked up once the user pauses this long, and not with every letter.
const PAUSES: Duration = Duration::from_millis(250);
/// More than anyone looks through.
const MOST_OFFERED: usize = 60;

impl Requests {
    pub fn new(editor: &mut EditorState, cx: &mut Context<EditorState>) -> Self {
        let knows = Knows::default();
        let offers = Rc::new(Offers { knows: knows.clone() });
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(offers.clone());
        lsp.hover_provider = Some(offers);
        lsp.set_completion_highlighter(Rc::new(|typed, item| {
            search::letters_of(&typed[typed.trim_end_matches(is_of_word).len()..], &item.label)
        }));
        Self { colors: editor.create_decorations_collection(Vec::new(), cx), knows }
    }
}

impl TextFile {
    /// What was sent in the project of a text with requests.
    pub fn exchanges(&self, cx: &mut App) -> Rc<Exchanges> {
        // Where its project starts is not known at first.
        let known = if self.root.as_os_str().is_empty() { None } else { exchanges_of(&self.root, cx) };
        known.unwrap_or_else(|| Rc::new(Exchanges { root: self.root.clone(), ..Exchanges::default() }))
    }

    /// Reads the requests in a text that changed.
    pub fn read_requests(&mut self, cx: &mut App) {
        let Some(requests) = &self.requests else { return };
        let text = self.value(cx);
        let file = casterm_http::parse(&text);
        requests.colors.set(colors(&text, &file, cx), cx);
        let before = requests.knows.borrow().clone();
        requests.knows.replace(Rc::new(Sources {
            file,
            line: u32::MAX,
            environment: before.environment.clone(),
            chosen: before.chosen.clone(),
            environments: before.environments.clone(),
            kept: before.kept.clone(),
            folder: before.folder.clone(),
            root: before.root.clone(),
            ..Sources::default()
        }));
        self.show_requests(cx);
    }

    /// Shows what became of the requests in the text.
    pub fn show_requests(&mut self, cx: &mut App) {
        let Some(requests) = &self.requests else { return };
        let (exchanges, knows) = (self.exchanges(cx), requests.knows.borrow().clone());
        let path = &self.intelligence.path;
        let sign = |request: &casterm_http::Request| {
            let is_its = |of: &Of| matches!(of, Of::File { path: own, key } if own == path && *key == request.key);
            let last = exchanges.sent.iter().rev().find(|exchange| is_its(&exchange.of));
            let row = request.line.saturating_sub(1) as usize;
            (row, Start::Request(last.map(|exchange| Sign::of(&exchange.outcome))))
        };
        self.marks.starts = knows.file.requests.iter().map(sign).collect();
        self.show_marks(cx);
    }

    /// The request whose address is on a line, where its sign is there too.
    pub fn request_at_sign(&self, line: u32) -> Option<String> {
        let knows = self.requests.as_ref()?.knows.borrow().clone();
        knows.file.requests.iter().find(|request| request.line == line).map(|request| request.key.clone())
    }

    /// Whether the values its variables have are still those of the project.
    pub fn knows_values(&self, exchanges: &Exchanges) -> bool {
        let Some(requests) = &self.requests else { return true };
        let knows = requests.knows.borrow();
        let chosen = exchanges.environment.as_ref().filter(|chosen| knows.environments.contains(chosen));
        knows.chosen.as_ref() == chosen && knows.kept.keys().eq(&exchanges.kept)
    }

    /// The names of the environments a text with requests can have.
    pub fn environments(&self) -> Vec<String> {
        self.requests.as_ref().map(|requests| requests.knows.borrow().environments.clone()).unwrap_or_default()
    }
}

impl EditorPane {
    /// Looks up what the variables of a text with requests stand for, once it stays as it is for a moment.
    pub fn look_for_values(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(at) = self.position(path).filter(|_| casterm_http::has_requests(path)) else { return };
        let root = self.root_of(path, cx);
        let Some(text) = self.files[at].text_mut() else { return };
        text.root = root.clone();
        let (own, whole, exchanges) = (path.to_owned(), text.value(cx), text.exchanges(cx));
        let (chosen, kept) = (exchanges.environment.clone(), exchanges.kept.clone());
        self.files[at].looking = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSES).await;
            let folder = own.parent().unwrap_or(&own).to_owned();
            let found = cx.background_spawn(async move { look_up(&whole, folder, root, chosen, kept) }).await;
            let _ = this.update(cx, |this, cx| {
                this.with_text(&own, cx, |text, cx| {
                    let (sources, problems) = found;
                    if let Some(requests) = &text.requests {
                        requests.knows.replace(Rc::new(sources));
                    }
                    text.take_problems(problems, cx);
                    text.show_requests(cx);
                });
            });
        });
    }

    /// Sends the request the cursor is in.
    pub fn send_request(&mut self, _: &SendRequest, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text().filter(|text| text.requests.is_some()) else { return };
        let line = text.place(cx).0;
        let file = casterm_http::parse(&text.value(cx));
        match file.at_line(line).or(if let [only] = &file.requests[..] { Some(only) } else { None }) {
            Some(request) => self.send_named(&request.key, window, cx),
            None => tell(Note::new("There is no request at the cursor"), cx),
        }
    }

    /// Sends a request of the shown file.
    pub fn send_named(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, path, file)) = self.saved_requests(window, cx) else { return };
        if let Some(request) = file.by_key(key) {
            let which = Which::One { path, key: key.to_owned() };
            requests::send(&root, which, &[request], self.pane, window, cx);
        }
    }

    pub fn send_requests(&mut self, _: &SendRequests, window: &mut Window, cx: &mut Context<Self>) {
        let Some((root, path, file)) = self.saved_requests(window, cx) else { return };
        let all: Vec<_> = file.requests.iter().collect();
        requests::send(&root, Which::All { path }, &all, self.pane, window, cx);
    }

    pub fn copy_as_curl(&mut self, _: &CopyAsCurl, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.text().map(|text| text.place(cx).0) else { return };
        let Some((root, path, file)) = self.saved_requests(window, cx) else { return };
        if let Some(request) = file.at_line(line) {
            requests::copy_as_curl(&root, Which::One { path, key: request.key.clone() }, request, cx);
        }
    }

    /// The requests of the shown file as they are on the disk now, which is what the daemon goes by, with the project's
    /// root and the file's path.
    fn saved_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<(PathBuf, PathBuf, File)> {
        let unsaved = self.save_all(window, cx);
        let text = self.text().filter(|text| text.requests.is_some())?;
        if text.dirty {
            fail(format!("{} cannot be saved, and is not sent for that", unsaved.join(", ")), cx);
            return None;
        }
        let file = casterm_http::parse(&text.value(cx));
        Some((text.root.clone(), text.intelligence.path.clone(), file))
    }

    /// Where the variable or the request at the cursor is set: in the file, or in one with environments.
    pub fn place_of_name(&self, cx: &App) -> Option<(PathBuf, u32)> {
        let text = self.text()?;
        let knows = text.requests.as_ref()?.knows.borrow().clone();
        let (whole, cursor) = (text.value(cx), text.editor.read(cx).cursor());
        let is_there =
            |(at, is): &&(std::ops::Range<usize>, Is)| *is == Is::Reference && (at.start..=at.end).contains(&cursor);
        let (at, _) = knows.file.parts.iter().find(is_there)?;
        let (_, name) = casterm_http::named(&whole[at.clone()]).next()?;
        let name = name.trim_start_matches('%');
        let first = name.split('.').next()?;
        let own =
            knows.file.variables.iter().rev().find(|variable| variable.name == name).map(|variable| variable.line);
        let request = || knows.file.requests.iter().find(|request| request.name.as_deref() == Some(first));
        if let Some(line) = own.or_else(|| request().map(|request| request.line)) {
            return Some((text.intelligence.path.clone(), line));
        }
        let from = &knows.environment.get(name).or_else(|| knows.environment.get(first))?.from;
        let lines = std::fs::read_to_string(from).unwrap_or_default();
        let line = lines.lines().position(|line| line.contains(&format!("\"{first}\"")));
        Some((from.clone(), line.map_or(1, |row| row as u32 + 1)))
    }

    /// The requests of the shown file, to go to one.
    pub fn places_of_requests(&self) -> Option<Vec<Place>> {
        let text = self.text()?;
        let knows = text.requests.as_ref()?.knows.borrow().clone();
        let path = &text.intelligence.path;
        let place = |request: &casterm_http::Request| {
            let name = request.name.as_ref().map(|name| format!("{name}   ")).unwrap_or_default();
            Place { path: path.clone(), line: request.line, text: format!("{name}{} {}", request.method, request.url) }
        };
        Some(knows.file.requests.iter().map(place).collect())
    }
}

/// What the variables of a text stand for, and what is wrong with it.
fn look_up(
    text: &str,
    folder: PathBuf,
    root: PathBuf,
    chosen: Option<String>,
    kept: Vec<String>,
) -> (Sources, Vec<Diagnostic>) {
    let mut wrong = None;
    let environments = environment::names(&folder, &root).unwrap_or_else(|error| {
        wrong = Some(format!("{error:#}"));
        Vec::new()
    });
    let chosen = chosen.filter(|chosen| environments.contains(chosen));
    let environment = environment::of(&folder, &root, chosen.as_deref()).unwrap_or_default();
    let file = casterm_http::parse(text);
    let kept = kept.into_iter().map(|name| (name, "kept from an answer".into())).collect();
    let sources =
        Sources { file, line: u32::MAX, environment, chosen, environments, kept, folder, root, ..Sources::default() };
    let rope = Rope::from(text);
    let problem = |at: &std::ops::Range<usize>, message: String, severity| Diagnostic {
        range: Range::new(rope.offset_to_position(at.start), rope.offset_to_position(at.end)),
        severity: Some(severity),
        source: Some("http".into()),
        message,
        ..Diagnostic::default()
    };
    let lines = sources.file.problems.iter().map(|(at, why)| problem(at, (*why).to_owned(), DiagnosticSeverity::ERROR));
    // Where a file with environments cannot be read, that is what is wrong, and not each variable in it.
    let unknown = casterm_http::unknown(text, &sources)
        .into_iter()
        .map(|(at, why)| problem(&at, wrong.clone().unwrap_or(why), DiagnosticSeverity::WARNING));
    let problems = lines.chain(unknown).collect();
    (sources, problems)
}

struct Offers {
    knows: Knows,
}

fn is_of_word(c: char) -> bool {
    c.is_alphanumeric() || "_-$.@".contains(c)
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
        let (place, offers) = casterm_http::complete(&whole, offset, &self.knows.borrow());
        let word = &whole[place.clone()];
        let range = Range::new(text.offset_to_position(place.start), text.offset_to_position(place.end));
        let order = search::completing(word, offers.iter().map(|offer| offer.label.as_str()));
        let is_whole = |offer: &Suggestion| offer.insert.is_none() && offer.label == word;
        let order = order.into_iter().filter(|index| !is_whole(&offers[*index])).take(MOST_OFFERED);
        let items = order.enumerate().map(|(at, index)| item(&offers[index], at, range));
        Task::ready(Ok(CompletionResponse::Array(items.collect())))
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().next_back().is_some_and(|last| is_of_word(last) || last == '{')
    }
}

fn item(offer: &Suggestion, at: usize, range: Range) -> CompletionItem {
    let new_text = offer.insert.clone().unwrap_or_else(|| offer.label.clone());
    CompletionItem {
        label: offer.label.clone(),
        detail: (!offer.detail.is_empty()).then(|| offer.detail.clone()),
        kind: Some(match offer.is {
            Is::Method | Is::Tag => CompletionItemKind::KEYWORD,
            Is::HeaderName => CompletionItemKind::FIELD,
            Is::Reference => CompletionItemKind::VARIABLE,
            _ => CompletionItemKind::VALUE,
        }),
        sort_text: Some(format!("{at:05}")),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
        ..CompletionItem::default()
    }
}

impl HoverProvider for Offers {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, _: &mut App) -> Task<Result<Option<Hover>>> {
        let (whole, knows) = (text.to_string(), self.knows.borrow().clone());
        let mut names = casterm_http::named(&whole);
        let hovered = names.find(|(at, _)| at.contains(&offset)).and_then(|(at, name)| {
            let about = casterm_http::about(name.trim_start_matches('%'), &knows)?;
            let value = format!("`{}`", about.replace('`', "'"));
            Some(Hover {
                contents: HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value }),
                range: Some(Range::new(text.offset_to_position(at.start), text.offset_to_position(at.end))),
            })
        });
        Task::ready(Ok(hovered))
    }
}
