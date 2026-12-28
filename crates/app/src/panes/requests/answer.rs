//! What a request was answered: the body as its kind is read best, the headers, and what was sent.

use std::path::PathBuf;
use std::rc::Rc;

use casterm_http::{answers, laid_out};
use casterm_proto::Request;
use casterm_proto::http::{Details, Exchange, Of, Outcome, Times};
use casterm_proto::request::Exchanging;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Editor, EditorState, RopeExt};
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::RequestsPane;
use super::look::{Sign, colors, language_of, method_color};
use crate::ui::{Pill, elapsed, icon_button, nothing, pill, tab};
use crate::window::commands::{SendRequest, chord_of};
use crate::window::config::Config;
use crate::window::hub::{ask, fail, tell, tell_agent_near};
use crate::window::island::Note;
use crate::window::text_scale::TextScale;
use crate::window::theme::ActiveTones;

/// What of an exchange shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Body,
    Headers,
    Sent,
}

/// An answer that is there to be read.
pub struct Answer {
    /// The exchange it is of.
    id: u64,
    details: Rc<Details>,
    body: Body,
    headers: Entity<EditorState>,
    sent: Entity<EditorState>,
}

enum Body {
    Text(Entity<EditorState>),
    Picture(PathBuf),
    /// What it is instead, in words.
    Other(SharedString),
}

/// What the file of a body has in it.
enum Read {
    Text { text: String, language: &'static str },
    Picture(PathBuf),
    Other(String),
}

/// As much of a body as is shown, and how much of a longer one.
const LARGEST: u64 = 3 << 20;
const START: usize = 1 << 20;
/// A longer one has no colors.
const COLORED: usize = 2 << 20;
/// What still comes after as many seconds comes bit by bit, and its end is what is new.
const STREAMS_AFTER: f32 = 2.0;
/// As much of an answer as an agent is sent.
const TOLD: usize = 4000;

fn read(details: &Details) -> Read {
    let kind = details.header("Content-Type").unwrap_or_default();
    let file = details.body.as_ref().and_then(|path| Some((path, std::fs::metadata(path).ok()?.len())));
    let Some((path, size)) = file.filter(|(_, size)| *size > 0) else {
        return Read::Other("It has no body".into());
    };
    if kind.starts_with("image/") && !kind.contains("svg") {
        return Read::Picture(path.clone());
    }
    let whole =
        || format!("{} of {}", answers::size(size), if kind.is_empty() { "something that is no text" } else { kind });
    let Ok(mut bytes) = std::fs::read(path) else { return Read::Other("It is not kept any more".into()) };
    let is_cut = size > LARGEST;
    if is_cut {
        bytes.truncate(START);
        // The last letter may be cut in the middle.
        if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
    }
    let Some(mut text) = answers::text_of(&bytes, Some(kind)) else { return Read::Other(whole()) };
    let may_be_json = language_of(kind) == Some("json") || kind.is_empty() && text.trim_start().starts_with(['{', '[']);
    let json = may_be_json.then(|| laid_out(&text)).flatten();
    let language = if json.is_some() { "json" } else { language_of(kind).unwrap_or("text") };
    text = json.unwrap_or(text).replace("\r\n", "\n");
    if is_cut {
        text.push_str(&format!(
            "…\n\nThe first {} of {}. Save it to a file for the rest.",
            answers::size(START as u64),
            whole()
        ));
    }
    Read::Text { language: if text.len() > COLORED { "text" } else { language }, text }
}

/// An editor that shows a text, which is only read.
fn shown(text: String, language: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    let editor = cx.new(|cx| {
        let editor = EditorState::new(window, cx).language(language.to_owned()).line_number(false);
        editor.folding(language == "json").default_value(text)
    });
    editor.update(cx, |editor, cx| editor.set_soft_wrap(true, window, cx));
    editor
}

/// Whether a text is what an editor shows, or that with more behind it.
fn goes_on(editor: &Entity<EditorState>, text: &str, cx: &App) -> bool {
    text.starts_with(&editor.read(cx).text().to_string())
}

/// Shows what came since, and stays at the end for whoever is there, or goes there with one that `streams`.
fn go_on(editor: &Entity<EditorState>, text: String, streams: bool, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| {
        let (at, before) = (editor.cursor(), editor.text().len());
        let to = if at == before || at == 0 && streams { text.len() } else { at };
        editor.set_value(text, window, cx);
        editor.set_cursor_position(editor.text().offset_to_position(to), window, cx);
    });
}

/// Headers and a body, or either, with the colors they have in a file.
fn message(
    first: String,
    headers: &[(String, String)],
    body: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<EditorState> {
    let lines = headers.iter().map(|(name, value)| format!("{name}: {value}"));
    let head = std::iter::once(first).chain(lines).collect::<Vec<_>>().join("\n");
    let text = if body.is_empty() { head } else { format!("{head}\n\n{body}") };
    let file = casterm_http::parse(&text);
    let (colors, editor) = (colors(&text, &file, cx), shown(text, "text", window, cx));
    editor.update(cx, |editor, cx| {
        // They stay for as long as the editor does.
        editor.create_decorations_collection(colors, cx);
    });
    editor
}

impl RequestsPane {
    /// Has the exchange that is looked at shown as it is by now.
    pub fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(exchange) = self.shown().cloned() else { return self.answer = None };
        let as_it_is = (exchange.id, exchange.outcome.clone());
        if self.loaded.as_ref() == Some(&as_it_is) {
            return;
        }
        // Until something of it comes, the answer before it stays.
        let is_first = self.answer.is_none();
        match exchange.outcome {
            Outcome::Runs { size: 0, .. } if !is_first && self.view != View::Sent => return,
            // What is long is not read again and again.
            Outcome::Runs { size, .. } if size > START as u64 => return,
            _ => {}
        }
        self.loaded = Some(as_it_is);
        let action = Exchanging::Details { id: exchange.id };
        let asked = ask(Request::Exchange { root: self.root.clone(), action }, cx);
        self._load = cx.spawn_in(window, async move |this, cx| {
            let Ok(details) = asked.await else { return };
            let Ok(details) = serde_json::from_value::<Details>(details) else { return };
            let (read, details) = cx.background_spawn(async move { (read(&details), details) }).await;
            let _ = this.update_in(cx, |this, window, cx| this.show(&exchange, read, details, window, cx));
        });
    }

    fn show(&mut self, exchange: &Exchange, read: Read, details: Details, window: &mut Window, cx: &mut Context<Self>) {
        let known = self.answer.take().filter(|known| known.id == exchange.id);
        let (known_body, known) = known.map(|known| (known.body, (known.details, known.headers, known.sent))).unzip();
        let body = match (read, known_body) {
            (Read::Text { text, .. }, Some(Body::Text(editor))) if goes_on(&editor, &text, cx) => {
                let streams = !exchange.outcome.is_over() && self.runs_for(exchange) > STREAMS_AFTER;
                go_on(&editor, text, streams, window, cx);
                Body::Text(editor)
            }
            (Read::Text { text, language }, _) => Body::Text(shown(text, language, window, cx)),
            (Read::Picture(path), _) => Body::Picture(path),
            (Read::Other(words), _) => {
                Body::Other(if exchange.outcome.is_over() { words.into() } else { SharedString::default() })
            }
        };
        let (details, headers, sent) = known.filter(|(known, ..)| **known == details).unwrap_or_else(|| {
            let status = if let Outcome::Answered { status, .. } = exchange.outcome { status } else { 0 };
            let first = format!("HTTP/{} {status} {}", details.version, details.reason);
            let headers = message(first, &details.headers, "", window, cx);
            let first = format!("{} {}", exchange.method, exchange.url);
            let sent_body = details.sent_body.as_deref().unwrap_or_default();
            let sent = message(first, &details.sent, sent_body, window, cx);
            (Rc::new(details), headers, sent)
        });
        self.answer = Some(Answer { id: exchange.id, details, body, headers, sent });
        cx.notify();
    }

    /// Goes to the exchange before or after the one that is looked at.
    fn go_back(&mut self, by: isize, cx: &mut Context<Self>) {
        let all: Vec<u64> = self.of_chosen().iter().map(|it| it.id).collect();
        let Some(at) = self.shown().and_then(|shown| all.iter().position(|id| *id == shown.id)) else { return };
        if let Some(to) = at.checked_add_signed(by).filter(|to| *to < all.len()) {
            self.earlier = (to + 1 < all.len()).then_some(all[to]);
            cx.notify();
        }
    }

    /// Copies the body to a file the user names.
    fn save_body(&self, cx: &mut Context<Self>) {
        let (Some(answer), Some(shown)) = (&self.answer, self.shown()) else { return };
        let Some(body) = answer.details.body.clone() else { return };
        let kind = answer.details.header("Content-Type").unwrap_or_default();
        let last = shown.url.split(['?', '#']).next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
        let last = if last.is_empty() || last.contains(['{', ':']) { "answer" } else { last };
        let name = if last.contains('.') { last.to_owned() } else { format!("{last}.{}", ending_of(kind)) };
        let asked = cx.prompt_for_new_path(&self.root, Some(&name));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = asked.await else { return };
            let saved = std::fs::copy(&body, &path);
            cx.update(|cx| match saved {
                Ok(_) => tell(Note::done(format!("Saved to {}", casterm_proto::paths::short(&path))), cx),
                Err(error) => fail(format!("It is not saved: {error}"), cx),
            });
        })
        .detach();
    }

    /// Puts a request that went wrong into the prompt of the agent beside, with what came back.
    fn tell_agent(&self, exchange: &Exchange, cx: &mut Context<Self>) {
        let place = match (&exchange.of, self.entry()) {
            (Of::File { path, .. }, Some(entry)) => {
                format!(" ({}:{})", path.strip_prefix(&self.root).unwrap_or(path).display(), entry.line)
            }
            _ => String::new(),
        };
        let mut words = format!("{} {}{place}: {}", exchange.method, exchange.url, answers::words(&exchange.outcome));
        let body = self.answer.as_ref().filter(|answer| answer.id == exchange.id);
        if let Some(Body::Text(editor)) = body.map(|answer| &answer.body) {
            let text = editor.read(cx).text().to_string();
            words += &format!("\n```\n{}\n```\n", text[..text.floor_char_boundary(TOLD)].trim_end());
        } else {
            words.push('\n');
        }
        tell_agent_near(self.pane, words, cx);
    }

    fn render_head(&self, exchange: Option<&Exchange>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entry = self.entry().cloned();
        let written = exchange.map(|it| (it.method.clone(), it.url.clone()));
        let written = written.or_else(|| Some((entry.as_ref()?.method.clone(), entry.as_ref()?.title.to_string())));
        let (method, url) = written.unwrap_or_default();
        let runs = exchange.filter(|it| matches!(it.outcome, Outcome::Runs { .. })).map(|it| it.id);
        // One that waits for the user is sent by their word.
        let waits = exchange.is_some_and(|it| it.outcome == Outcome::Waits);
        let act = (!waits).then(|| match runs {
            Some(id) => pill("stop", "Stop", Pill::Soft).on_click(cx.listener(move |this, _, _, cx| this.stop(id, cx))),
            None => pill("send", if exchange.is_some() { "Send again" } else { "Send" }, Pill::Soft)
                .keys(chord_of(&SendRequest, cx))
                .on_click(cx.listener(|this, _, window, cx| this.send_chosen(window, cx))),
        });
        let tell = exchange.filter(|it| Sign::of(&it.outcome) == Sign::Bad).cloned().map(|exchange| {
            pill("tell", "Send to the agent", Pill::Soft)
                .on_click(cx.listener(move |this, _, _, cx| this.tell_agent(&exchange, cx)))
        });
        let (this, has_body) = (cx.entity(), self.answer.as_ref().is_some_and(|answer| answer.details.body.is_some()));
        let more = Button::new("more").ghost().small().icon(IconName::Ellipsis).tooltip("What else can be done");
        let more = more.dropdown_menu(move |mut menu, _, _| {
            if let Some(entry) = &entry {
                let (this, own) = (this.clone(), entry.clone());
                menu = menu.item(PopupMenuItem::new("Copy as a curl command").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.copy_as_curl(&own, cx));
                }));
            }
            if let Some(entry) = entry.clone().filter(|entry| matches!(entry.of, Of::File { .. })) {
                let this = this.clone();
                menu = menu.item(PopupMenuItem::new("Go to it in its file").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.open(&entry, cx));
                }));
            }
            if has_body {
                let this = this.clone();
                menu = menu.item(PopupMenuItem::new("Save the answer as…").on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.save_body(cx));
                }));
            }
            menu
        });
        h_flex()
            .flex_none()
            .px(px(12.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(method_color(&method, cx))
                    .child(method),
            )
            .child(div().flex_1().min_w_0().truncate().child(url))
            .children(tell)
            .children(act)
            .child(more)
    }

    /// How it went, and which part of it shows.
    fn render_facts(&self, exchange: &Exchange, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (ink, sign) = (cx.tones().ink, Sign::of(&exchange.outcome));
        let reason = self.answer.as_ref().filter(|it| it.id == exchange.id).map(|it| it.details.reason.clone());
        let (words, facts) = match &exchange.outcome {
            Outcome::Answered { status, took, size } => {
                let words = format!("{status} {}", reason.unwrap_or_default());
                (words.trim_end().to_owned(), format!("{} · {}", answers::time(*took), answers::size(*size)))
            }
            Outcome::Runs { status, size } => {
                let since = self.runs_for(exchange);
                let words = status.map_or("On its way".to_owned(), |status| status.to_string());
                let size = if *size > 0 { format!(" · {}", answers::size(*size)) } else { String::new() };
                (words, format!("{since:.1} s{size}"))
            }
            Outcome::Waits => ("Waits for you".into(), String::new()),
            Outcome::Failed { .. } => ("No answer".into(), String::new()),
            Outcome::Stopped => ("You stopped it".into(), String::new()),
            Outcome::Refused { by_user: true } => ("You refused it".into(), String::new()),
            Outcome::Refused { .. } => ("The agent waited no more".into(), String::new()),
        };
        let whose = if exchange.by_agent { " · by an agent" } else { "" };
        let within = exchange.environment.as_ref().map(|name| format!(" · {name}")).unwrap_or_default();
        let ago = match elapsed(exchange.since).as_str() {
            "now" => String::new(),
            time => format!(" · {time} ago"),
        };
        let facts = format!("{facts}{within}{whose}{ago}");
        let all = self.of_chosen();
        let at = all.iter().position(|it| it.id == exchange.id).unwrap_or(0);
        let step = |id: &'static str, icon, tip: &'static str, by: isize, can: bool| {
            let button = icon_button(id, icon, tip).size(px(22.0)).disabled(!can);
            button.on_click(cx.listener(move |this, _, _, cx| this.go_back(by, cx)))
        };
        let steps = (all.len() > 1).then(|| {
            h_flex()
                .flex_none()
                .child(step("earlier", IconName::ChevronLeft, "The answer before this one", -1, at > 0))
                .child(step("later", IconName::ChevronRight, "The answer after this one", 1, at + 1 < all.len()))
        });
        let view = |words: &'static str, view: View| {
            tab(words, self.view == view, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.view = view;
                cx.notify();
            }))
        };
        let views =
            h_flex().flex_none().gap(px(2.0)).child(view("Body", View::Body)).child(view("Headers", View::Headers));
        h_flex()
            .flex_none()
            .px(px(10.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .child(Icon::new(sign.icon()).flex_none().size(px(14.0)).text_color(sign.color(cx)))
            .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(sign.color(cx)).child(words))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.0))
                    .text_color(ink.faint)
                    .child(facts.trim_start_matches(" · ").to_owned()),
            )
            .children(steps)
            .child(views.child(view("Sent", View::Sent)))
    }

    /// For how many seconds an exchange is on its way.
    fn runs_for(&self, exchange: &Exchange) -> f32 {
        let began = std::time::UNIX_EPOCH + std::time::Duration::from_millis(exchange.id);
        began.elapsed().map(|time| time.as_secs_f32()).unwrap_or_default()
    }

    fn render_text(&self, editor: &Entity<EditorState>, cx: &App) -> AnyElement {
        let config = &cx.global::<Config>().window;
        Editor::new(editor)
            .h_full()
            .appearance(false)
            .bordered(false)
            .readonly(true)
            .font_family(config.font.clone())
            .text_size(cx.global::<TextScale>().code(config) * 0.94)
            .into_any_element()
    }

    pub fn render_answer(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.chosen.is_none() {
            return nothing("Choose a request", cx).into_any_element();
        }
        let exchange = self.shown().cloned();
        let page = v_flex().size_full().child(self.render_head(exchange.as_ref(), cx));
        let Some(exchange) = exchange else {
            return page.child(nothing("It was not sent yet", cx)).into_any_element();
        };
        let tones = *cx.tones();
        let own = self.answer.as_ref().filter(|answer| answer.id == exchange.id);
        let failed = match &exchange.outcome {
            Outcome::Failed { why } => Some(why.clone()),
            _ => None,
        };
        // Until something else comes, what came before it stays, out of the light.
        let waits = matches!(exchange.outcome, Outcome::Runs { size: 0, .. });
        let answer = own.or(self.answer.as_ref().filter(|_| waits));
        let is_old = own.is_none() || waits;
        let content = match (self.view, answer, failed) {
            (View::Sent, Some(answer), _) => self.render_text(&answer.sent, cx),
            (_, _, Some(why)) => {
                let words = div().id("why").size_full().overflow_y_scroll().p(px(14.0)).text_color(tones.failed.ink);
                words.child(why).into_any_element()
            }
            (View::Headers, Some(answer), _) if answer.details.headers.is_empty() => {
                nothing("There is no answer yet", cx).into_any_element()
            }
            (View::Headers, Some(answer), _) => v_flex()
                .size_full()
                .child(div().flex_1().min_h_0().child(self.render_text(&answer.headers, cx)))
                .children(render_times(&answer.details, cx))
                .into_any_element(),
            (View::Body, Some(answer), _) => match &answer.body {
                Body::Text(editor) => self.render_text(editor, cx),
                Body::Picture(path) => div()
                    .size_full()
                    .p(px(14.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(path.clone()).max_w_full().max_h_full().object_fit(ObjectFit::ScaleDown))
                    .into_any_element(),
                Body::Other(words) => nothing(words.clone(), cx).into_any_element(),
            },
            (_, None, _) => div().into_any_element(),
        };
        let notes = own.map(|answer| answer.details.notes.clone()).unwrap_or_default();
        let redirects = own.map(|answer| answer.details.redirects.clone()).unwrap_or_default();
        let redirects = redirects.into_iter().map(|(status, to)| format!("{status}, sent on to {to}"));
        let said: Vec<String> = redirects.chain(notes).collect();
        let said = (!said.is_empty()).then(|| {
            v_flex()
                .flex_none()
                .px(px(12.0))
                .pb(px(8.0))
                .text_size(px(12.0))
                .text_color(tones.ink.faint)
                .children(said.into_iter().map(|line| div().child(line)))
        });
        page.child(self.render_facts(&exchange, cx))
            .children(said)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(8.0))
                    .mb(px(8.0))
                    .rounded(px(10.0))
                    .bg(tones.well)
                    .overflow_hidden()
                    .when(is_old, |it| it.opacity(0.5))
                    .child(content),
            )
            .into_any_element()
    }
}

/// Where the time went: each part as wide as it was long, with its name.
fn render_times(details: &Details, cx: &App) -> Option<impl IntoElement + use<>> {
    let Times { found, connected, secured, answered, done } = details.times;
    if done <= 0.0 {
        return None;
    }
    let (tones, theme) = (cx.tones(), gpui_kit::component::ActiveTheme::theme(cx));
    let ready = connected.max(secured);
    let parts = [
        ("Name", found, theme.cyan),
        ("Connection", (connected - found).max(0.0), theme.blue),
        ("Encryption", (secured - connected).max(0.0), theme.magenta),
        ("Server", (answered - ready).max(0.0), theme.green),
        ("Answer", (done - answered).max(0.0), theme.yellow),
    ];
    let words =
        |millis: f32| if millis < 10.0 { format!("{millis:.1} ms") } else { answers::time(millis.round() as u64) };
    let bar = h_flex().w_full().h(px(5.0)).gap(px(1.0)).rounded(px(3.0)).overflow_hidden();
    let bar = bar.children(
        parts
            .iter()
            .filter(|(_, took, _)| *took > 0.0)
            .map(|(_, took, color)| div().h_full().min_w(px(2.0)).w(relative(took / done)).bg(color.opacity(0.75))),
    );
    let named = parts.into_iter().filter(|(_, took, _)| *took > 0.0).map(|(name, took, color)| {
        h_flex()
            .gap(px(5.0))
            .child(div().size(px(7.0)).rounded_full().bg(color.opacity(0.75)))
            .child(name)
            .child(div().text_color(tones.ink.faint).child(words(took)))
    });
    let address = (!details.address.is_empty())
        .then(|| div().text_color(tones.ink.faint).child(format!("from {}", details.address)));
    Some(
        v_flex()
            .flex_none()
            .p(px(12.0))
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(tones.ink.soft)
            .child(bar)
            .child(h_flex().flex_wrap().gap(px(14.0)).children(named).children(address)),
    )
}

/// The ending of a file with a kind of content.
fn ending_of(kind: &str) -> &'static str {
    let kind = kind.split(';').next().unwrap_or_default().trim();
    match kind {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/svg+xml" => "svg",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "text/csv" => "csv",
        "text/plain" => "txt",
        _ => match language_of(kind) {
            Some("json") => "json",
            Some("html") if kind.ends_with("xml") => "xml",
            Some("html") => "html",
            Some("css") => "css",
            Some("javascript") => "js",
            _ => "bin",
        },
    }
}

#[cfg(test)]
mod tests {
    use casterm_proto::http::Details;

    use super::{Read, ending_of, read};

    #[test]
    fn a_body_is_shown_as_what_it_is() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("body");
        let read = |bytes: &[u8], kind: &str| {
            std::fs::write(&path, bytes).unwrap();
            let headers = vec![("Content-Type".to_owned(), kind.to_owned())];
            match read(&Details { headers, body: Some(path.clone()), ..Details::default() }) {
                Read::Text { text, language } => format!("{language}: {text}"),
                Read::Picture(_) => "picture".into(),
                Read::Other(words) => words,
            }
        };
        assert_eq!(read(b"{\"a\":1}", "application/json"), "json: {\n  \"a\": 1\n}");
        assert_eq!(read(b"[1]", ""), "json: [\n  1\n]");
        assert_eq!(read(b"{broken", "application/json"), "json: {broken");
        assert_eq!(read(b"a\r\nb", "text/plain"), "text: a\nb");
        assert_eq!(read(&[137, 80, 78, 71, 0], "image/png"), "picture");
        assert_eq!(read(&[0, 1], "application/zip"), "2 B of application/zip");
        assert_eq!(read(b"", "text/plain"), "It has no body");
        assert_eq!((ending_of("application/problem+json"), ending_of("text/xml; charset=utf-8")), ("json", "xml"));
    }
}
