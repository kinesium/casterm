//! What the editor offers to complete a word with, and what comes with the completion the user chose, as the import of a
//! name from another module.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use anyhow::Result;
use casterm_lang::uri;
use gpui_kit::component::input::{CompletionProvider, RopeExt};
use gpui_kit::*;
use lsp_types::{
    CodeAction, CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit, InsertTextFormat, TextEdit,
};
use ropey::Rope;
use serde_json::json;

use super::intelligence::Intelligence;
use super::{edits, places};
use crate::search;

/// Ranges of a text and what takes their place.
type Changes = Vec<(Range<usize>, String)>;

/// The completions of one file.
#[derive(Clone, Default)]
pub struct Completions {
    /// What the user may choose from. Those that write the same are together, as a name that several modules have.
    offered: Rc<RefCell<Vec<Vec<CompletionItem>>>>,
    /// Whether the last change of the text was typed. What the user chooses is put in without being asked about.
    is_typed: Rc<Cell<bool>>,
    /// The imports to choose from for the last one that was chosen.
    pub imports: Rc<RefCell<Vec<CodeAction>>>,
}

/// What a name needs in the text besides itself, and where the name is from.
pub struct Import {
    from: String,
    changes: Changes,
}

impl Completions {
    /// The completions that made one text of another, if one of them is what changed it: more than one where several
    /// write the same.
    pub fn chosen(&self, before: &Rope, after: &Rope) -> Option<Vec<CompletionItem>> {
        self.imports.take();
        if self.is_typed.take() {
            return None;
        }
        let mut offered = self.offered.borrow_mut();
        let chosen = offered.iter().position(|same| puts_in(same, before, after))?;
        Some(std::mem::take(&mut *offered).swap_remove(chosen))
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
        self.completions.offered.take();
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
        let (text, offered) = (text.clone(), self.completions.offered.clone());
        cx.spawn(async move |_| {
            let items = match answer.await? {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => Vec::new(),
            };
            let fitting = fitting(items, &text, word);
            let shown = fitting.iter().map(|same| shown(same, &text)).collect();
            offered.replace(fitting);
            Ok(CompletionResponse::Array(shown))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        self.completions.is_typed.set(true);
        new_text.chars().next_back().is_some_and(|last| last.is_alphanumeric() || "_.:>\"'/@<".contains(last))
    }
}

impl Intelligence {
    /// The imports that chosen completions need, of which the user wants one, for the text they were offered for. There are
    /// none when the best of them needs none, as a name that is known already.
    pub fn imports_of(&self, chosen: Vec<CompletionItem>, before: &Rope, cx: &mut App) -> Task<Vec<Import>> {
        // The editor has put in what comes with the only one.
        if matches!(chosen.as_slice(), [only] if only.additional_text_edits.is_some()) {
            return Task::ready(Vec::new());
        }
        let known = chosen.into_iter().map(|item| {
            // Most servers find out about it only once they are asked.
            let is_whole = item.additional_text_edits.is_some() || item.data.is_none();
            let asked = (!is_whole).then(|| self.ask::<CompletionItem>("completionItem/resolve", json!(item), cx));
            (item, asked)
        });
        let (known, before) = (known.collect::<Vec<_>>(), before.clone());
        cx.spawn(async move |_| {
            let mut imports: Vec<Import> = Vec::new();
            for (item, asked) in known {
                let from = source_of(&item);
                let whole = match asked {
                    Some(asked) => asked.await.ok().flatten(),
                    None => Some(item),
                };
                let changes = edits::ranges(&before, whole.and_then(|it| it.additional_text_edits).unwrap_or_default());
                if changes.is_empty() && imports.is_empty() {
                    return imports;
                }
                if !changes.is_empty() && imports.iter().all(|import| import.changes != changes) {
                    imports.push(Import { from, changes });
                }
            }
            imports
        })
    }
}

impl Import {
    /// Has its changes be for what the text has become since the server was asked. Each is before or behind what was written
    /// meanwhile, or nobody knows where it belongs.
    pub fn carried(self, before: &Rope, now: &Rope) -> Option<Self> {
        let same_start = before.bytes().zip(now.bytes()).take_while(|(a, b)| a == b).count();
        let ends = before.bytes_at(before.len()).reversed().zip(now.bytes_at(now.len()).reversed());
        let same_end = ends.take_while(|(a, b)| a == b).count().min(before.len().min(now.len()) - same_start);
        let place = |(range, new): (Range<usize>, String)| {
            if range.end <= same_start {
                Some((range, new))
            } else if range.start >= before.len() - same_end {
                let from_end = |offset: usize| now.len() - (before.len() - offset);
                Some((from_end(range.start)..from_end(range.end), new))
            } else {
                None
            }
        };
        let changes = self.changes.into_iter().map(place).collect::<Option<_>>()?;
        Some(Self { changes, ..self })
    }

    pub fn into_changes(self) -> Changes {
        self.changes
    }

    /// It as something the menu offers to do with a text.
    pub fn into_action(self, path: &Path, text: &Rope) -> CodeAction {
        let place = |offset| places::for_server(text, offset);
        let edits = self.changes.into_iter().map(|(range, new_text)| {
            json!({ "range": { "start": place(range.start), "end": place(range.end) }, "newText": new_text })
        });
        let edit = json!({ "changes": { uri(path): edits.collect::<Vec<_>>() } });
        let edit = serde_json::from_value(edit).ok();
        CodeAction { title: format!("Import from {}", self.from), edit, ..CodeAction::default() }
    }
}

/// Where the word starts that a text ends with.
fn start_of_word(text: &str) -> usize {
    text.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_' || c == '$').len()
}

/// The letters of a completion's name by which what is typed found it.
pub fn letters_of(typed: &str, item: &CompletionItem) -> Vec<Range<usize>> {
    match search::letters_of(typed, &item.label) {
        letters if letters.is_empty() => search::letters_of(&typed[start_of_word(typed)..], &item.label),
        letters => letters,
    }
}

/// The completions that what is typed may become, of all that a server says are possible behind a word, the best first
/// and those that write the same together.
fn fitting(mut items: Vec<CompletionItem>, text: &Rope, word: Range<usize>) -> Vec<Vec<CompletionItem>> {
    let place = lsp_types::Range::new(text.offset_to_position(word.start), text.offset_to_position(word.end));
    let shown = |range: &mut lsp_types::Range| *range = places::for_editor(text, *range);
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
    }
    items.sort_by(|a, b| a.sort_text.as_ref().unwrap_or(&a.label).cmp(b.sort_text.as_ref().unwrap_or(&b.label)));
    // One is found by all that it replaces, which may be more than the word, as in `background-co`.
    let start = |item: &CompletionItem| {
        replaced(item).map_or(word.start, |(range, _)| text.position_to_offset(&range.start).min(word.end))
    };
    let first = items.iter().map(start).min().unwrap_or(word.start);
    let name = |item: &CompletionItem| {
        format!("{}{}", text.slice(first..start(item)), item.filter_text.as_ref().unwrap_or(&item.label))
    };
    let names: Vec<String> = items.iter().map(name).collect();
    let found = search::completing(&text.slice(first..word.end).to_string(), names.iter().map(String::as_str));

    let mut fitting: Vec<Vec<CompletionItem>> = Vec::new();
    let mut known = HashMap::new();
    for item in found.into_iter().map(|index| &items[index]) {
        let writes = replaced(item).map(|(range, new)| (range.start, new.to_owned()));
        let at = *known.entry(writes).or_insert(fitting.len());
        if at == fitting.len() {
            fitting.push(Vec::new());
        }
        fitting[at].push(item.clone());
    }
    fitting
}

/// Completions that write the same as the menu shows them: as one, with where each of them is from.
fn shown(same: &[CompletionItem], text: &Rope) -> CompletionItem {
    let [only] = same else {
        let mut from: Vec<String> = same.iter().map(source_of).collect();
        from.dedup();
        // Which import comes with it is to be asked first.
        return CompletionItem { detail: Some(from.join(", ")), additional_text_edits: None, ..same[0].clone() };
    };
    let details = only.label_details.as_ref();
    let said = [details.and_then(|it| it.detail.as_deref()), details.and_then(|it| it.description.as_deref())];
    let mut said: Vec<&str> = said.into_iter().chain([only.detail.as_deref()]).flatten().map(str::trim).collect();
    said.retain(|it| !it.is_empty());
    said.dedup();
    let mut item = CompletionItem { detail: (!said.is_empty()).then(|| said.join("  ")), ..only.clone() };
    for edit in item.additional_text_edits.iter_mut().flatten() {
        edit.range = places::for_editor(text, edit.range);
    }
    item
}

/// Where a completion is from, as its server says it.
fn source_of(item: &CompletionItem) -> String {
    let details = item.label_details.as_ref();
    let said = [details.and_then(|it| it.detail.as_deref()), details.and_then(|it| it.description.as_deref())];
    said.into_iter().chain([item.detail.as_deref()]).flatten().next().unwrap_or(&item.label).trim().to_owned()
}

/// The place in the text that a completion replaces, and what it puts there.
fn replaced(item: &CompletionItem) -> Option<(lsp_types::Range, &str)> {
    Some(match item.text_edit.as_ref()? {
        CompletionTextEdit::Edit(edit) => (edit.range, &edit.new_text),
        CompletionTextEdit::InsertAndReplace(edit) => (edit.replace, &edit.new_text),
    })
}

/// Whether completions that write the same are what made one text of another.
fn puts_in(same: &[CompletionItem], before: &Rope, after: &Rope) -> bool {
    let Some((range, new)) = replaced(&same[0]) else { return false };
    let is_snippet = same[0].insert_text_format == Some(InsertTextFormat::SNIPPET);
    let (new, is_whole) = if is_snippet { filled_in(new) } else { (new.to_owned(), true) };
    let (start, end) = (before.position_to_offset(&range.start), before.position_to_offset(&range.end));
    // What the editor puts in with the only one moves it, where that is above.
    let alone = if let [only] = same { only.additional_text_edits.clone() } else { None };
    let (mut above, mut grown) = (0, new.len() as isize - end.saturating_sub(start) as isize);
    for (range, new) in edits::ranges(before, alone.unwrap_or_default()) {
        let more = new.len() as isize - range.len() as isize;
        grown += more;
        above += if range.start <= start { more } else { 0 };
    }
    let has = |text: &Rope, start: usize| start <= text.len() && text.bytes_at(start).take(new.len()).eq(new.bytes());
    // A name that was typed to its end may be chosen too, which changes nothing.
    let was_there = has(before, start) && before != after;
    !new.is_empty()
        && has(after, start.saturating_add_signed(above))
        && !was_there
        && (!is_whole || after.len() == before.len().saturating_add_signed(grown))
}

/// What a snippet writes, with its places filled in as they are at first, and whether that is all of it: only the editor
/// knows how it indents further lines and what is in the snippet's variables.
fn filled_in(snippet: &str) -> (String, bool) {
    let (line, more) = snippet.split_once('\n').map_or((snippet, false), |(line, _)| (line, true));
    let (mut written, mut rest) = (String::new(), line.chars().peekable());
    let mut open = 0;
    while let Some(next) = rest.next() {
        match next {
            '\\' => written.extend(rest.next()),
            '}' if open > 0 => open -= 1,
            '$' => {
                let is_long = rest.next_if_eq(&'{').is_some();
                let has_number = rest.next_if(char::is_ascii_digit).is_some();
                while rest.next_if(char::is_ascii_digit).is_some() {}
                match rest.peek() {
                    _ if has_number && !is_long => {}
                    Some(':') if has_number => {
                        rest.next();
                        open += 1;
                    }
                    Some('}') if has_number => drop(rest.next()),
                    _ => return (written, false),
                }
            }
            next => written.push(next),
        }
    }
    (written, !more)
}

#[cfg(test)]
mod tests {
    use lsp_types::{CompletionItem, CompletionTextEdit, InsertTextFormat, Position, Range, TextEdit};
    use ropey::Rope;

    use super::{Completions, Import, filled_in, fitting, shown, start_of_word};

    fn edit(start: u32, end: u32, new_text: &str) -> TextEdit {
        let place = |column| Position::new(0, column);
        TextEdit { range: Range::new(place(start), place(end)), new_text: new_text.to_owned() }
    }

    /// A completion as a server gives it, which replaces what is between two columns of the first line.
    fn completion(label: &str, new_text: &str, columns: Option<(u32, u32)>) -> CompletionItem {
        let edit = columns.map(|(start, end)| CompletionTextEdit::Edit(edit(start, end, new_text)));
        CompletionItem { label: label.to_owned(), text_edit: edit, ..CompletionItem::default() }
    }

    #[test]
    fn completions_are_found_by_all_that_they_replace() {
        let found = |text: &str, items: Vec<CompletionItem>| {
            let word = start_of_word(text)..text.len();
            fitting(items, &Rope::from(text), word).into_iter().map(|same| same[0].label.clone()).collect::<Vec<_>>()
        };
        let css = ["color", "background-color", "background-clip"].map(|name| completion(name, name, Some((0, 13))));
        assert_eq!(found("background-co", css.to_vec()), ["background-color"]);
        let plain = ["console", "count", "clear"].map(|name| completion(name, name, None));
        assert_eq!(found("a.co", plain.to_vec()), ["console", "count"]);
        let mixed = vec![completion(".name", "?.name", Some((1, 4))), completion("nave", "nave", None)];
        assert_eq!(found("a.na", mixed), [".name", "nave"]);
    }

    #[test]
    fn a_name_that_several_modules_have_shows_once_and_says_where_it_is_from() {
        let from = |module: &str| CompletionItem {
            detail: Some(module.to_owned()),
            additional_text_edits: Some(vec![edit(0, 0, "import")]),
            ..completion("price", "price", None)
        };
        let text = Rope::from("pri");
        let found = fitting(vec![from("./a.ts"), from("./b.ts"), completion("prime", "prime", None)], &text, 0..3);
        let shown: Vec<_> = found.iter().map(|same| shown(same, &text)).collect();
        let rows: Vec<_> = shown.iter().map(|it| (it.label.as_str(), it.detail.as_deref())).collect();
        assert_eq!(rows, [("price", Some("./a.ts, ./b.ts")), ("prime", None)]);
        assert_eq!(shown[0].additional_text_edits, None, "the user has not said which one yet");
    }

    #[test]
    fn a_completion_is_chosen_when_the_text_has_it_without_being_typed() {
        let snippet = |new_text: &str| CompletionItem {
            insert_text_format: Some(InsertTextFormat::SNIPPET),
            ..completion("print", new_text, Some((2, 4)))
        };
        let plain = |name: &str| completion(name, name, Some((2, 4)));
        let chosen = |items: &[&CompletionItem], before: &str, after: &str| {
            let completions = Completions::default();
            completions.offered.replace(items.iter().map(|item| vec![(*item).clone()]).collect());
            let chosen = completions.chosen(&before.into(), &after.into());
            assert_eq!(completions.offered.borrow().is_empty(), chosen.is_some(), "it is not chosen again");
            chosen.map(|same| same[0].clone())
        };
        let (list, list_box) = (plain("List"), plain("ListBox"));
        assert_eq!(chosen(&[&list, &list_box], "x Li", "x ListBox").as_ref(), Some(&list_box));
        assert_eq!(chosen(&[&list, &list_box], "x LiBox", "x ListBox").as_ref(), Some(&list), "in front of a word");
        let (path, reader) = (snippet("read(${1:path})$0"), snippet("read(${1:reader})$0"));
        assert_eq!(chosen(&[&path, &reader], "x re", "x read(reader)").as_ref(), Some(&reader));
        let block = snippet("read {\n\t$0\n}");
        assert_eq!(chosen(&[&block], "x re", "x read {\n      \n  }").as_ref(), Some(&block));

        // What the editor puts in above with it moves it.
        let imported = CompletionItem { additional_text_edits: Some(vec![edit(0, 0, "use a; ")]), ..plain("List") };
        assert_eq!(chosen(&[&imported], "x Li", "use a; x List").as_ref(), Some(&imported));

        assert!(chosen(&[&list], "x Li", "x Li!").is_none());
        let whole = completion("List", "List", Some((2, 6)));
        assert_eq!(chosen(&[&whole], "x List", "x List").as_ref(), Some(&whole), "it was typed to its end");
        assert!(chosen(&[&whole], "x List", "x List\nmore").is_none(), "it was there already");
        assert!(chosen(&[&list], "x Li", "x").is_none(), "the text may be shorter than it was");

        let completions = Completions::default();
        completions.offered.replace(vec![vec![list]]);
        completions.is_typed.set(true);
        assert!(completions.chosen(&"x Lis".into(), &"x List".into()).is_none(), "its last letter was typed");
    }

    #[test]
    fn a_snippet_is_filled_in_as_far_as_it_says_with_what() {
        let known = |snippet, written: &str| assert_eq!(filled_in(snippet), (written.to_owned(), true), "{snippet}");
        known("map(${1:each}, ${2:|${3:it}|})$0", "map(each, |it|)");
        known("cost \\$$1", "cost $");
        known("{ a: $1 }", "{ a:  }");
        assert_eq!(filled_in("in $TM_FILENAME now"), ("in ".to_owned(), false));
        assert_eq!(filled_in("if {\n\t$0\n}"), ("if {".to_owned(), false));
        assert_eq!(filled_in("a ${1|one,two|}"), ("a ".to_owned(), false));
    }

    #[test]
    fn an_import_goes_where_it_belongs_though_the_user_went_on() {
        let before = Rope::from("use a;\n\nre\n// end\n");
        let changes = |place: usize| vec![(place..place, "use b;\n".to_owned())];
        let carried = |place: usize, now: &str| {
            let import = Import { from: "b".into(), changes: changes(place) };
            import.carried(&before, &now.into()).map(|it| it.changes)
        };
        assert_eq!(carried(7, "use a;\n\nread(1)\n// end\n"), Some(changes(7)));
        assert_eq!(carried(11, "use a;\n\nread(1)\n// end\n"), Some(changes(16)));
        assert_eq!(carried(4, "use c;\n\nread(1)\n// end\n"), Some(changes(4)));
        assert_eq!(carried(5, "use c;\n\nread(1)\n// end\n"), None, "what it is about is another text now");
    }
}
