//! The list of pull requests: the branch's own first, then those that wait for the user, theirs, and all others.

use casterm_git::github::{self, List, Listed, PullState};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::*;

use super::fresh::KeepsUp;
use super::{Here, PullsPane, look};
use crate::ui::{Looks, bar, elapsed, icon_button, nothing, section, tab};
use crate::window::theme::ActiveTones;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Title(&'static str),
    Pull(Box<Listed>),
    /// The branch, with the checks of where it is at GitHub.
    Branch,
    /// Opens a pull request from the branch.
    New,
    /// That there are more than show, and how many.
    More(usize),
}

/// What a row is, however the list changes around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Pull(u64),
    Branch,
    New,
}

impl Row {
    fn key(&self) -> Option<Key> {
        match self {
            Self::Pull(pull) => Some(Key::Pull(pull.number)),
            Self::Branch => Some(Key::Branch),
            Self::New => Some(Key::New),
            Self::Title(_) | Self::More(_) => None,
        }
    }
}

/// Whether a pull request has all the words.
fn is_like(pull: &Listed, words: &str) -> bool {
    let text = format!("#{} {} {} {}", pull.number, pull.title, pull.author, pull.head).to_lowercase();
    words.split_whitespace().all(|word| text.contains(&word.to_lowercase()))
}

/// The rows for the pull requests that are open, as far as they have the words.
pub fn rows(list: &List, here: &Here, words: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut shown = Vec::new();
    let of_branch = list.of_branch.as_ref().filter(|pull| pull.state == PullState::Open);
    if words.trim().is_empty() {
        let own: Vec<Row> = match (of_branch, here.at_github.as_deref()) {
            (Some(pull), _) => vec![Row::Pull(Box::new(pull.clone()))],
            (None, Some(branch)) => {
                let may_open = list.rules.default_branch() != Some(branch);
                let tip = list.tip.as_ref().map(|_| Row::Branch);
                tip.into_iter().chain(may_open.then_some(Row::New)).collect()
            }
            (None, None) => Vec::new(),
        };
        shown.extend(of_branch.map(|pull| pull.number));
        if !own.is_empty() {
            rows.push(Row::Title("This branch"));
            rows.extend(own);
        }
    }
    let mut group = |title: &'static str, is_in: &dyn Fn(&Listed) -> bool| {
        let pulls = list.pulls.iter().filter(|pull| is_in(pull) && is_like(pull, words));
        let pulls: Vec<&Listed> = pulls.filter(|pull| !shown.contains(&pull.number)).collect();
        if !pulls.is_empty() {
            shown.extend(pulls.iter().map(|pull| pull.number));
            rows.push(Row::Title(title));
            rows.extend(pulls.into_iter().map(|pull| Row::Pull(Box::new(pull.clone()))));
        }
    };
    group("Waits for your review", &|pull| list.asked.contains(&pull.number));
    group("Yours", &|pull| pull.own);
    group("Others", &|_| true);
    if list.total > list.pulls.len() {
        rows.push(Row::More(list.total - list.pulls.len()));
    }
    rows
}

impl PullsPane {
    /// Brings the rows to what is known and looked for.
    pub fn lay_out(&mut self, cx: &mut Context<Self>) {
        let words = self.find.read(cx).value().to_string();
        let pulls = |pulls: &[Listed]| pulls.iter().map(|pull| Row::Pull(Box::new(pull.clone()))).collect::<Vec<_>>();
        self.rows = match (&self.found, &self.list) {
            (Some(found), _) => pulls(found),
            (None, Some(list)) if self.is_of_past => {
                let like = list.pulls.iter().filter(|pull| is_like(pull, &words)).cloned().collect::<Vec<_>>();
                let more = list.total - list.pulls.len();
                pulls(&like).into_iter().chain((more > 0).then_some(Row::More(more))).collect()
            }
            (None, Some(list)) => rows(list, &self.here, &words),
            (None, None) => Vec::new(),
        };
        if self.scroll.item_count() != self.rows.len() {
            let top = self.scroll.logical_scroll_top();
            self.scroll.reset(self.rows.len());
            if top.item_ix < self.rows.len() {
                self.scroll.scroll_to(top);
            }
        }
        if !self.rows.iter().any(|row| row.key().is_some() && row.key() == self.chosen) {
            self.chosen = self.rows.iter().find_map(Row::key);
        }
        cx.notify();
    }

    /// Chooses the next row in a direction that can be.
    pub fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let can_be: Vec<(usize, Key)> =
            self.rows.iter().enumerate().filter_map(|(at, row)| Some((at, row.key()?))).collect();
        let at = can_be.iter().position(|(_, key)| Some(*key) == self.chosen).unwrap_or(0);
        let next = at.saturating_add_signed(by).min(can_be.len().saturating_sub(1));
        if let Some((row, key)) = can_be.get(next) {
            self.chosen = Some(*key);
            self.scroll.scroll_to_reveal_item(*row);
            cx.notify();
        }
    }

    pub fn open_chosen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.chosen {
            Some(Key::Pull(number)) => self.show(number, cx),
            Some(Key::Branch) => self.show_branch(cx),
            Some(Key::New) => self.show_form(window, cx),
            None => {}
        }
    }

    pub fn render_waiting(&self, cx: &App) -> impl IntoElement + use<> {
        nothing("Asking GitHub…", cx)
    }

    pub fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let tab = |words: &'static str, is_of_past: bool| {
            tab(words, self.is_of_past == is_of_past, cx).on_click(cx.listener(move |this, _, _, cx| {
                if this.is_of_past != is_of_past {
                    this.show_past(is_of_past, cx);
                }
            }))
        };
        let stale = self.trouble.as_ref().map(|trouble| {
            icon_button("trouble", IconName::TriangleAlert, format!("Not up to date: {trouble}"))
                .color(tones.failed.ink)
                .on_click(cx.listener(|this, _, _, cx| this.load(cx)))
        });
        let find = Input::new(&self.find).text_color(cx.tones().ink.text).small().appearance(false).cleanable(true);
        let content = if self.list.is_none() && self.found.is_none() {
            match &self.trouble {
                Some(trouble) => nothing(trouble.to_string(), cx).into_any_element(),
                None => self.render_waiting(cx).into_any_element(),
            }
        } else if self.rows.is_empty() {
            let looks = !self.find.read(cx).value().trim().is_empty();
            let words = match (looks, &self.found) {
                (true, Some(_)) => "GitHub finds none with these words",
                (true, None) => "None here has these words; ⏎ searches GitHub, also what is merged and closed",
                (false, _) if self.is_of_past => "None was merged or closed yet",
                (false, _) => "No pull request is open",
            };
            nothing(words, cx).into_any_element()
        } else {
            let row = cx.processor(|this, index: usize, _, cx| this.render_row(index, cx));
            list(self.scroll.clone(), row).size_full().px(px(7.0)).pb(px(7.0)).into_any_element()
        };
        v_flex()
            .size_full()
            .child(
                bar()
                    .child(tab("Open", false))
                    .child(tab("Closed", true))
                    .child(div().flex_1().min_w(px(4.0)))
                    .children(stale)
                    .child(h_flex().min_w_0().w(px(250.0)).h(px(28.0)).rounded(px(8.0)).bg(tones.hollow).child(find))
                    .child(
                        icon_button("again", IconName::RefreshCw, "Ask GitHub again")
                            .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                    ),
            )
            .child(div().flex_1().min_h_0().child(content))
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index) else { return div().into_any_element() };
        let ink = cx.tones().ink;
        let (title, detail, sign, signs) = match row {
            Row::Title(title) => return section(title, cx).pt(px(6.0)).h(px(30.0)).into_any_element(),
            Row::More(count) => {
                let words = format!("{count} more changed longer ago; ⏎ in the box searches them too");
                return h_flex().h(px(34.0)).px_2().text_color(ink.faint).child(words).into_any_element();
            }
            Row::New => {
                let words = match self.here.ahead {
                    None => "This branch is not at GitHub yet, and goes there with it".to_owned(),
                    Some(0) => "Its commits, to be looked at before they go in".to_owned(),
                    Some(1) => "One commit is not at GitHub yet, and goes there with it".to_owned(),
                    Some(ahead) => format!("{ahead} commits are not at GitHub yet, and go there with it"),
                };
                let icon = Icon::new(IconName::GitPullRequestCreateArrow).size(px(14.0)).text_color(ink.soft);
                ("Open a pull request".to_owned(), words, icon, h_flex())
            }
            Row::Branch => {
                let tip = self.list.as_ref().and_then(|list| list.tip.as_ref());
                let checks = tip.map(|tip| tip.checks.as_slice()).unwrap_or_default();
                let sign = match github::worst(checks) {
                    Some(state) => look::of_check(state, cx),
                    None => Icon::new(IconName::GitBranch).size(px(14.0)).text_color(ink.faint),
                };
                let detail = tip.map(|tip| format!("{} · {}", github::words(checks), tip.headline));
                let since = tip.map(|tip| div().child(elapsed(tip.pushed)));
                let title = self.here.at_github.clone().unwrap_or_default();
                (title, detail.unwrap_or_default(), sign, h_flex().children(since))
            }
            Row::Pull(pull) => {
                let into = Some(pull.base.as_str());
                let is_usual = self.list.as_ref().is_none_or(|list| list.rules.default_branch() == into);
                let base = if is_usual { String::new() } else { format!(" → {}", pull.base) };
                let detail = format!("#{} · {} · {}{base}", pull.number, pull.author, pull.head);
                let comments = pull.comments.filter(|count| *count > 0).map(|count| {
                    let icon = Icon::new(IconName::MessageSquare).size(px(12.0));
                    h_flex().gap(px(3.0)).child(icon).child(count.to_string())
                });
                let signs = h_flex()
                    .children(comments)
                    .children(pull.opinion().and_then(|opinion| look::of_opinion(opinion, cx)))
                    .children(pull.checks.map(|state| look::of_check(state, cx)))
                    .child(div().w(px(30.0)).text_right().child(elapsed(pull.updated)));
                (pull.title.clone(), detail, look::of_pull(pull.state, pull.draft, cx), signs)
            }
        };
        let is_chosen = row.key() == self.chosen;
        h_flex()
            .id(index)
            .w_full()
            .h(px(46.0))
            .px(px(9.0))
            .gap(px(10.0))
            .rounded(px(8.0))
            .choice(is_chosen, cx)
            .child(sign)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(title))
                    .child(div().truncate().text_size(px(12.0)).text_color(ink.faint).child(detail)),
            )
            .child(signs.flex_none().gap(px(8.0)).text_size(px(12.0)).text_color(ink.faint))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.chosen = this.rows.get(index).and_then(Row::key);
                this.open_chosen(window, cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use casterm_git::github::{List, Listed};
    use serde_json::json;

    use super::{Row, rows};
    use crate::panes::pulls::Here;

    fn listed(number: u64, head: &str, own: bool) -> Listed {
        serde_json::from_value(json!({
            "number": number, "url": "", "title": format!("Title {number}"), "state": "OPEN", "draft": false,
            "author": { "login": if own { "me" } else { "ana" } }, "head": head, "commit": "a", "base": "main",
            "fork": false,
            "updated": "2026-12-27T10:00:00Z", "own": own, "comments": 0, "checks": null, "opinions": { "nodes": [] },
        }))
        .unwrap()
    }

    /// The rows as lines, those of pull requests by their numbers.
    fn drawn(list: &List, branch: &str, words: &str) -> Vec<String> {
        let here = Here { at_github: Some(branch.into()), ..Here::default() };
        let line = |row: &Row| match row {
            Row::Title(title) => (*title).to_owned(),
            Row::Pull(pull) => format!("#{}", pull.number),
            Row::Branch => "branch".into(),
            Row::New => "new".into(),
            Row::More(count) => format!("{count} more"),
        };
        rows(list, &here, words).iter().map(line).collect()
    }

    #[test]
    fn each_shows_once_where_it_matters_most() {
        let rules = json!({ "permission": "ADMIN", "merge": true, "squash": false, "rebase": false, "method": "MERGE",
                            "default_branch": { "name": "main" } });
        let tip = json!({ "commit": "c", "headline": "First", "pushed": "2026-12-27T10:00:00Z", "checks": null });
        let mut list = List {
            pulls: vec![listed(1, "carts", true), listed(2, "login", false), listed(3, "logo", true)],
            total: 5,
            asked: vec![2],
            tip: serde_json::from_value(tip).unwrap(),
            rules: serde_json::from_value(rules).unwrap(),
            ..List::default()
        };
        let others = ["Waits for your review", "#2", "Yours", "#1", "#3", "2 more"];
        assert_eq!(drawn(&list, "main", ""), [&["This branch", "branch"], &others[..]].concat());
        assert_eq!(drawn(&list, "fix", ""), [&["This branch", "branch", "new"], &others[..]].concat());
        list.of_branch = Some(listed(1, "carts", true));
        let own = ["This branch", "#1", "Waits for your review", "#2", "Yours", "#3", "2 more"];
        assert_eq!(drawn(&list, "carts", ""), own);
        assert_eq!(drawn(&list, "carts", "lo ana"), ["Waits for your review", "#2", "2 more"]);
        assert_eq!(drawn(&list, "carts", "#1"), ["Yours", "#1", "2 more"]);
    }
}
