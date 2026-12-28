//! Sending requests for the user, once they have said what those want to know first.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use casterm_http::Request as Written;
use casterm_proto::http::Which;
use casterm_proto::request::Exchanging;
use casterm_proto::{PaneId, Request};
use gpui_kit::*;

use crate::window::hub::{ask, ask_for_text, fail, request, tell};
use crate::window::island::{Note, ask_which};

/// Some requests that are to be sent.
struct Order {
    root: PathBuf,
    which: Which,
    /// What the user is asked for, each with what it is.
    prompts: Vec<(String, String)>,
    beside: PaneId,
}

/// Sends some requests of the project at a root, whose answers show beside a pane.
pub fn send(root: &Path, which: Which, written: &[&Written], beside: PaneId, window: &mut Window, cx: &mut App) {
    let mut prompts: Vec<(String, String)> = Vec::new();
    for prompt in written.iter().flat_map(|request| &request.prompts) {
        if !prompts.iter().any(|(name, _)| *name == prompt.0) {
            prompts.push(prompt.clone());
        }
    }
    let order = Rc::new(Order { root: root.to_owned(), which, prompts, beside });
    let Some(asked_about) = written.iter().find(|request| request.options.is_asked_about) else {
        return ask_next(order, BTreeMap::new(), 0, cx);
    };
    let question = format!("Send {}?", asked_about.key);
    let answer = ask_which(question, "Its file wants you to be asked first.", &["Send it"], window, cx);
    cx.spawn(async move |cx| {
        if answer.await.is_some() {
            cx.update(|cx| ask_next(order, BTreeMap::new(), 0, cx));
        }
    })
    .detach();
}

/// Asks for what is still to be known, and sends the requests after the last of it.
fn ask_next(order: Rc<Order>, given: BTreeMap<String, String>, at: usize, cx: &mut App) {
    let Some((name, what)) = order.prompts.get(at).cloned() else {
        let action = Exchanging::Send { which: order.which.clone(), given, beside: Some(order.beside) };
        return request(Request::Exchange { root: order.root.clone(), action }, cx);
    };
    let title = if what.is_empty() { name.clone() } else { format!("{name}: {what}") };
    ask_for_text(title, "", cx, move |text, _, cx| {
        let (order, mut given) = (order.clone(), given.clone());
        given.insert(name.clone(), text);
        // The box that was asked in closes first.
        cx.defer(move |cx| ask_next(order, given, at + 1, cx));
    });
}

/// Copies the command that sends a request from a shell. What the user would be asked for has its name there.
pub fn copy_as_curl(root: &Path, which: Which, written: &Written, cx: &mut App) {
    let given = written.prompts.iter().map(|(name, _)| (name.clone(), format!("<{name}>"))).collect();
    let action = Exchanging::Curl { which, given };
    let asked = ask(Request::Exchange { root: root.to_owned(), action }, cx);
    cx.spawn(async move |cx| {
        let command = asked.await;
        cx.update(|cx| match command {
            Ok(command) => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    command["text"].as_str().unwrap_or_default().to_owned(),
                ));
                tell(Note::done("The command is copied, with any secrets in it"), cx);
            }
            Err(error) => fail(error, cx),
        });
    })
    .detach();
}
