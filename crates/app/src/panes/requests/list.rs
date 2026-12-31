//! The list of requests: those of each file, with what became of them last, and those that agents wrote themselves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use casterm_http::File;
use casterm_proto::http::{Exchange, Exchanges, Of, Outcome, Which};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::RequestsPane;
use super::look::{Sign, method_color, path_of};
use crate::ui::{Looks, icon_button, nothing, rows, section};
use crate::window::theme::ActiveTones;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// A file, with the folder it is in.
    File {
        path: PathBuf,
        name: SharedString,
        folder: SharedString,
    },
    Title(&'static str),
    Request(Entry),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub of: Of,
    pub method: String,
    pub title: SharedString,
    /// Its line in its file.
    pub line: u32,
    pub last: Option<Outcome>,
}

const WIDTH: Pixels = px(270.0);
const ROW: Pixels = px(28.0);
/// How many of those that agents wrote are offered.
const MOST_WRITTEN: usize = 10;

/// The rows for the requests that have what is looked for.
pub fn lay_out(files: &BTreeMap<PathBuf, File>, exchanges: &Exchanges, root: &Path, query: &str) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let last = |of: &Of| exchanges.sent.iter().rev().find(|it| it.of == *of).map(|it| it.outcome.clone());
    let mut rows = Vec::new();
    for (path, file) in files {
        let within = path.strip_prefix(root).unwrap_or(path);
        let is_file_like = within.to_string_lossy().to_lowercase().contains(&query);
        let entries = file.requests.iter().map(|request| {
            let of = Of::File { path: path.clone(), key: request.key.clone() };
            let title = request.name.clone().unwrap_or_else(|| path_of(&request.url).to_owned());
            let text = format!("{} {} {title}", request.method, request.url).to_lowercase();
            let entry =
                Entry { last: last(&of), of, method: request.method.clone(), title: title.into(), line: request.line };
            (text, entry)
        });
        let entries = entries.filter(|(text, _)| is_file_like || text.contains(&query)).map(|(_, entry)| entry);
        let entries: Vec<Row> = entries.map(Row::Request).collect();
        if !entries.is_empty() {
            let folder = within.parent().map(|folder| folder.display().to_string()).unwrap_or_default();
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            rows.push(Row::File { path: path.clone(), name: name.into(), folder: folder.into() });
            rows.extend(entries);
        }
    }
    let mut written: Vec<&Exchange> = Vec::new();
    for exchange in exchanges.sent.iter().rev().filter(|it| matches!(it.of, Of::Text { .. })) {
        let is_like = format!("{} {}", exchange.method, exchange.url).to_lowercase().contains(&query);
        if is_like && written.len() < MOST_WRITTEN && !written.iter().any(|known| known.of == exchange.of) {
            written.push(exchange);
        }
    }
    if !written.is_empty() {
        rows.push(Row::Title("Written by agents"));
        rows.extend(written.into_iter().map(|exchange| {
            Row::Request(Entry {
                of: exchange.of.clone(),
                method: exchange.method.clone(),
                title: path_of(&exchange.url).to_owned().into(),
                line: 1,
                last: Some(exchange.outcome.clone()),
            })
        }));
    }
    rows
}

impl Entry {
    /// What sends it.
    pub fn which(&self) -> Which {
        match &self.of {
            Of::File { path, key } => Which::One { path: path.clone(), key: key.clone() },
            Of::Text { text } => Which::Text { text: text.clone() },
        }
    }
}

impl RequestsPane {
    pub fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let content = if self.rows.is_empty() {
            nothing("No request has that in it", cx).into_any_element()
        } else {
            let list = rows("requests", self.rows.len(), cx, |this, index, cx| this.render_row(index, cx));
            list.size_full().track_scroll(&self.scroll).into_any_element()
        };
        v_flex()
            .when(self.is_narrow, |list| list.flex_1())
            .when(!self.is_narrow, |list| list.flex_none().w(WIDTH))
            .h_full()
            .child(
                h_flex()
                    .flex_none()
                    .mx(px(8.0))
                    .mb(px(6.0))
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .bg(cx.tones().hollow)
                    .child(Input::new(&self.find).small().appearance(false).cleanable(true)),
            )
            .child(div().flex_1().min_h_0().px(px(6.0)).pb(px(6.0)).child(content))
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else { return div().into_any_element() };
        let ink = cx.tones().ink;
        let group = SharedString::from(format!("request-{index}"));
        let entry = match row {
            Row::Title(title) => return section(title, cx).h(ROW).pt(px(4.0)).into_any_element(),
            Row::File { path, name, folder } => {
                let all = path.clone();
                let send = icon_button(("all", index), IconName::Play, "Send all of them, one after the other");
                let send = send.size(px(21.0)).on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.send_all(&all, window, cx);
                }));
                return h_flex()
                    .id(index)
                    .group(group.clone())
                    .w_full()
                    .h(ROW)
                    .px(px(8.0))
                    .gap(px(7.0))
                    .rounded(px(7.0))
                    .child(div().flex_none().max_w(relative(0.75)).truncate().text_color(ink.soft).child(name))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.0)).text_color(ink.faint).child(folder))
                    .child(div().flex_none().invisible().group_hover(group, |it| it.visible()).child(send))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_file(&path, 1, cx)))
                    .into_any_element();
            }
            Row::Request(entry) => entry,
        };
        let is_chosen = self.chosen.as_ref() == Some(&entry.of);
        let runs = entry.last.as_ref().is_some_and(|last| matches!(last, Outcome::Runs { .. }));
        let sign = entry.last.as_ref().map(|last| {
            let sign = Sign::of(last);
            match last {
                Outcome::Answered { status, .. } => {
                    div().text_size(px(12.0)).text_color(sign.color(cx)).child(status.to_string()).into_any_element()
                }
                _ => Icon::new(sign.icon()).size(px(13.0)).text_color(sign.color(cx)).into_any_element(),
            }
        });
        let sends = entry.clone();
        let send = icon_button(("send", index), IconName::Send, "Send it").size(px(21.0)).disabled(runs);
        let send = send.on_click(cx.listener(move |this, _, window, cx| {
            cx.stop_propagation();
            this.choose(sends.of.clone(), cx);
            this.send(&sends, window, cx);
        }));
        let (chosen, opened) = (entry.of.clone(), entry.clone());
        h_flex()
            .id(index)
            .group(group.clone())
            .w_full()
            .h(ROW)
            .px(px(8.0))
            .gap(px(8.0))
            .rounded(px(7.0))
            .choice(is_chosen, cx)
            .child(
                div()
                    .flex_none()
                    .w(px(44.0))
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(method_color(&entry.method, cx))
                    .child(short(&entry.method)),
            )
            .child(div().flex_1().min_w_0().truncate().child(entry.title.clone()))
            .child(div().flex_none().invisible().group_hover(group, |it| it.visible()).child(send))
            .children(sign.map(|sign| div().flex_none().child(sign)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.shows_list = false;
                this.choose(chosen.clone(), cx);
                if event.click_count() == 2 {
                    this.open(&opened, cx);
                }
            }))
            .into_any_element()
    }
}

/// A method in as many letters as there is room for.
fn short(method: &str) -> SharedString {
    match method {
        "DELETE" => "DEL".into(),
        "OPTIONS" => "OPT".into(),
        "GRAPHQL" => "GQL".into(),
        _ => method.to_owned().into(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use casterm_http::parse;
    use casterm_proto::http::{Exchange, Exchanges, Of, Outcome};

    use super::{Row, lay_out};

    fn exchange(id: u64, of: Of, status: u16) -> Exchange {
        Exchange {
            id,
            of,
            method: "GET".into(),
            url: format!("http://a.io/{id}"),
            environment: None,
            by_agent: false,
            agent: None,
            since: 0,
            outcome: Outcome::Answered { status, took: 1, size: 1 },
        }
    }

    /// The rows as lines.
    fn drawn(query: &str) -> Vec<String> {
        let files = [
            ("/p/api/a.http", "### Sign in\nPOST {{host}}/login\n###\nGET {{host}}/orders"),
            ("/p/b.http", "GET https://b.io/x"),
        ];
        let files = files.map(|(path, text)| (path.into(), parse(text))).into_iter().collect();
        let login = || Of::File { path: "/p/api/a.http".into(), key: "Sign in".into() };
        let text = |text: &str| Of::Text { text: text.into() };
        let sent = vec![
            exchange(1, login(), 200),
            exchange(2, text("one"), 200),
            exchange(3, login(), 401),
            exchange(4, text("two"), 500),
            exchange(5, text("one"), 404),
        ];
        let exchanges = Exchanges { sent, ..Exchanges::default() };
        let line = |row: Row| match row {
            Row::File { name, folder, .. } => format!("{name} in {folder:?}"),
            Row::Title(title) => title.to_owned(),
            Row::Request(entry) => {
                let last = entry.last.map(|last| casterm_http::answers::words(&last)).unwrap_or_default();
                format!(" {} {} {last}", entry.method, entry.title)
            }
        };
        lay_out(&files, &exchanges, Path::new("/p"), query).into_iter().map(line).collect()
    }

    #[test]
    fn requests_are_listed_by_file_with_what_became_of_them_last() {
        let all = [
            "a.http in \"api\"",
            " POST Sign in 401, 1 ms, 1 B",
            " GET /orders ",
            "b.http in \"\"",
            " GET /x ",
            "Written by agents",
            " GET /5 404, 1 ms, 1 B",
            " GET /4 500, 1 ms, 1 B",
        ];
        assert_eq!(drawn(""), all);
        assert_eq!(drawn("orders"), ["a.http in \"api\"", " GET /orders "]);
        assert_eq!(drawn("api/a")[..2], all[..2]);
        assert_eq!(drawn("nothing"), [""; 0]);
    }
}
