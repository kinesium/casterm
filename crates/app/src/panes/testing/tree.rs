//! The list of tests: files, the groups in them and their tests, those of several cases with each of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use casterm_lang::testing::{Test, may_be_in};
use casterm_proto::testing::{Outcome, TestState, Tested, Tests};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{ROW, Sign, TestsPane};
use crate::ui::{Looks, icon_button};
use crate::window::theme::ActiveTones;

#[derive(Clone)]
pub struct Row {
    /// What running it runs.
    pub tests: Tests,
    /// Which of a test's cases it is.
    pub case: Option<String>,
    pub depth: usize,
    pub title: SharedString,
    /// Where a file is.
    pub detail: SharedString,
    pub line: Option<u32>,
    pub sign: Option<Sign>,
    /// Whether there are rows in it, and whether they show.
    pub holds: bool,
    pub is_open: bool,
    /// What became of it, of a test or a case.
    results: Rc<[Tested]>,
}

impl Row {
    /// The first of its results that says what went wrong.
    pub fn wrong(&self) -> Option<&Tested> {
        self.results.iter().find(|result| result.outcome == Outcome::Failed)
    }

    /// How long it took, if that is worth to be known.
    fn took(&self) -> Option<String> {
        let took: u64 = self.results.iter().filter_map(|result| result.took).sum();
        match took {
            0 => None,
            took @ 1..1000 => Some(format!("{took} ms")),
            took => Some(format!("{:.1} s", took as f64 / 1000.0)),
        }
    }
}

/// What of the tests is to show. Files and groups with something that failed are open, and others are not, unless they
/// were `turned`. While something is looked for, all that has it shows.
pub struct Shown<'a> {
    pub turned: &'a HashSet<Tests>,
    pub query: &'a str,
    pub only_failed: bool,
}

/// Whether what became of a test that is not in its file's text is about that text, or about an earlier one.
fn is_of_text(result: &Tested) -> bool {
    let written = std::fs::metadata(&result.path).and_then(|file| file.modified());
    written.is_ok_and(|at| at.duration_since(UNIX_EPOCH).is_ok_and(|at| at.as_secs() <= result.at))
}

/// The rows for the tests of a project.
pub fn rows(files: &BTreeMap<PathBuf, Vec<Test>>, state: &TestState, root: &Path, shown: &Shown) -> Vec<Row> {
    let Shown { turned, query, only_failed } = *shown;
    let mut results: HashMap<&Path, Vec<&Tested>> = HashMap::new();
    for result in &state.results {
        results.entry(&result.path).or_default().push(result);
    }
    // Of what is in no text, such as what a macro made, the package or the project is told in place of a file.
    let others = results.keys().copied().filter(|path| !may_be_in(path));
    let mut paths: Vec<&Path> = files.keys().map(PathBuf::as_path).chain(others).collect();
    paths.sort_unstable();
    paths.dedup();
    let mut rows = Vec::new();
    for path in paths {
        let own = results.get(path).map(Vec::as_slice).unwrap_or_default();
        let mut tests = files.get(path).cloned().unwrap_or_default();
        let is_unknown = |result: &&&Tested| {
            let is_written = || tests.iter().any(|test| test.names == result.names);
            !result.names.is_empty() && !is_written() && (!may_be_in(path) || is_of_text(result))
        };
        let unknown = own.iter().filter(is_unknown);
        let unknown: Vec<Vec<String>> = unknown.map(|result| result.names.clone()).collect();
        for names in unknown {
            if !tests.iter().any(|test| test.names == names) {
                let (space, line) = (String::new(), 1);
                tests.push(Test { names, space, line, lines: line..=line, is_group: false, takes_arguments: false });
            }
        }
        let shown = path.strip_prefix(root).unwrap_or(path);
        let file = shown.to_string_lossy().to_lowercase();
        let is_shown = |test: &Test| {
            let failed =
                || Sign::of(path, &test.names, state, own.iter().copied()) == Some(Sign::Became(Outcome::Failed));
            let is_like =
                query.is_empty() || file.contains(query) || test.names.join(" ").to_lowercase().contains(query);
            is_like && (!only_failed || failed())
        };
        let kept: Vec<&Test> = tests.iter().filter(|test| !test.is_group && is_shown(test)).collect();
        if kept.is_empty() {
            continue;
        }
        let is_open = |tests: &Tests, sign: Option<Sign>| {
            let by_itself = sign == Some(Sign::Became(Outcome::Failed)) || !query.is_empty() || only_failed;
            by_itself != turned.contains(tests)
        };
        let of_file = Tests::in_path(path);
        let sign = Sign::of(path, &[], state, own.iter().copied());
        let open = is_open(&of_file, sign);
        rows.push(Row {
            case: None,
            depth: 0,
            title: path.file_name().unwrap_or_default().to_string_lossy().into_owned().into(),
            detail: shown.parent().map(|folder| folder.display().to_string()).unwrap_or_default().into(),
            line: None,
            sign,
            holds: true,
            is_open: open,
            results: own.iter().copied().cloned().collect(),
            tests: of_file,
        });
        if !open {
            continue;
        }
        // The groups that are closed, whose tests do not show.
        let mut closed: Vec<&[String]> = Vec::new();
        for test in &tests {
            let is_kept = |it: &&Test| it.names.starts_with(&test.names);
            if !kept.iter().any(is_kept) || closed.iter().any(|group| test.names.starts_with(group)) {
                continue;
            }
            let of_test: Vec<Tested> = own.iter().filter(|it| it.names == test.names).copied().cloned().collect();
            let cases = of_test.iter().filter(|result| result.case.is_some()).count();
            let sign = Sign::of(path, &test.names, state, own.iter().copied());
            let tests = Tests { path: path.to_owned(), names: test.names.clone() };
            let holds = test.is_group || cases > 0;
            let open = holds && is_open(&tests, sign);
            let title = test.names.last().cloned().unwrap_or_default();
            let depth = test.names.len();
            if test.is_group && !open {
                closed.push(&test.names);
            }
            rows.push(Row {
                tests: tests.clone(),
                case: None,
                depth,
                title: one_line(&title),
                detail: SharedString::default(),
                line: Some(test.line),
                sign,
                holds,
                is_open: open,
                results: of_test.iter().cloned().collect(),
            });
            for result in of_test.into_iter().filter(|_| open && !test.is_group) {
                let Some(case) = result.case.clone().filter(|_| !only_failed || result.outcome == Outcome::Failed)
                else {
                    continue;
                };
                let sign = if sign == Some(Sign::Runs) { Sign::Runs } else { Sign::Became(result.outcome) };
                rows.push(Row {
                    tests: tests.clone(),
                    title: one_line(&case),
                    case: Some(case),
                    depth: depth + 1,
                    detail: SharedString::default(),
                    line: Some(test.line),
                    sign: Some(sign),
                    holds: false,
                    is_open: false,
                    results: Rc::new([result]),
                });
            }
        }
    }
    rows
}

fn one_line(title: &str) -> SharedString {
    title.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

impl TestsPane {
    pub fn render_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let row = &self.rows[index];
        let ink = cx.tones().ink;
        let group = SharedString::from(format!("test-{index}"));
        let is_chosen = self.at() == Some(index);
        let fold = if row.is_open { IconName::ChevronDown } else { IconName::ChevronRight };
        let sign = match row.sign {
            Some(sign) => Icon::new(sign.icon()).text_color(sign.color(cx)),
            None => Icon::new(IconName::Circle).text_color(ink.faint.opacity(0.5)),
        };
        let act = |id: &'static str, icon: IconName, tip: &'static str, debug: bool| {
            let tests = row.tests.clone();
            icon_button((id, index), icon, tip).size(px(21.0)).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.run(vec![tests.clone()], debug, cx);
            }))
        };
        // A file is no single thing to stop in.
        let debug = (row.depth > 0).then(|| act("debug", IconName::Bug, "Debug", true));
        let (tests, opened, holds) = (row.tests.clone(), row.clone(), row.holds);
        h_flex()
            .id(index)
            .group(group.clone())
            .w_full()
            .h(ROW)
            .pl(px(6.0 + 15.0 * row.depth as f32))
            .pr(px(6.0))
            .gap(px(7.0))
            .rounded(px(7.0))
            .choice(is_chosen, cx)
            .child(
                div()
                    .flex_none()
                    .w(px(11.0))
                    .children(holds.then(|| Icon::new(fold).size(px(11.0)).text_color(ink.faint))),
            )
            .child(sign.flex_none().size(px(14.0)))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.75))
                    .truncate()
                    .when(row.case.is_some(), |title| title.text_color(ink.soft))
                    .child(row.title.clone()),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).child(row.detail.clone()))
            .child(
                h_flex()
                    .flex_none()
                    .invisible()
                    .group_hover(group, |it| it.visible())
                    .child(act("run", IconName::Play, "Run", false))
                    .children(debug),
            )
            .children(row.took().map(|took| div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(took)))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.choose(index, cx);
                match event.click_count() {
                    1 if holds => this.turn(&tests, cx),
                    2 if !holds => this.open(&opened, cx),
                    _ => {}
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use casterm_lang::testing::find;
    use casterm_proto::testing::{Outcome, TestState, Tested, Tests};

    use super::{Row, Shown, Sign, rows};

    fn names(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    /// The rows as lines, each with a space for how deep it is and a mark for what became of it.
    fn drawn(state: &TestState, turned: &[Tests], query: &str, only_failed: bool) -> Vec<String> {
        let texts = [
            ("/p/a.test.ts", "describe('A', () => { it('one', () => {}); it('two %i', () => {}) })"),
            ("/p/src/b.test.ts", "it('three', () => {})"),
        ];
        let files = texts.map(|(path, text)| (PathBuf::from(path), find(Path::new(path), text))).into_iter().collect();
        let turned = turned.iter().cloned().collect();
        let rows = rows(&files, state, Path::new("/p"), &Shown { turned: &turned, query, only_failed });
        let line = |row: &Row| {
            let mark = match row.sign {
                Some(Sign::Became(Outcome::Failed)) => "!",
                Some(Sign::Runs) => "~",
                Some(_) => "+",
                None => "",
            };
            format!("{}{}{mark}", " ".repeat(row.depth), row.title)
        };
        rows.iter().map(line).collect()
    }

    #[test]
    fn what_failed_is_open_and_what_is_looked_for_too() {
        let tested = |path: &str, own: &[&str], case: Option<&str>, outcome| Tested {
            path: path.into(),
            names: names(own),
            case: case.map(str::to_owned),
            outcome,
            took: None,
            message: None,
            line: None,
            at: 0,
        };
        let mut state = TestState::default();
        assert_eq!(drawn(&state, &[], "", false), ["a.test.ts", "b.test.ts"]);
        assert_eq!(
            drawn(&state, &[Tests::in_path("/p/src/b.test.ts")], "", false),
            ["a.test.ts", "b.test.ts", " three"]
        );
        assert_eq!(drawn(&state, &[], "one", false), ["a.test.ts", " A", "  one"]);
        assert_eq!(drawn(&state, &[], "", true), [""; 0]);
        state.results = vec![
            tested("/p/a.test.ts", &["A", "one"], None, Outcome::Passed),
            tested("/p/a.test.ts", &["A", "two %i"], Some("two 1"), Outcome::Passed),
            tested("/p/a.test.ts", &["A", "two %i"], Some("two 2"), Outcome::Failed),
            tested("/p/src/b.test.ts", &["three"], None, Outcome::Passed),
            tested("/p/src/b.test.ts", &["gone"], None, Outcome::Passed),
            tested("/p/Shop.csproj", &["Shop.Base", "made"], None, Outcome::Passed),
        ];
        let all = ["Shop.csproj+", "a.test.ts!", " A!", "  one+", "  two %i!", "   two 1+", "   two 2!", "b.test.ts+"];
        assert_eq!(drawn(&state, &[], "", false), all);
        assert_eq!(drawn(&state, &[], "", true), ["a.test.ts!", " A!", "  two %i!", "   two 2!"]);
        let group = Tests { path: "/p/a.test.ts".into(), names: names(&["A"]) };
        assert_eq!(drawn(&state, &[group], "", false), ["Shop.csproj+", "a.test.ts!", " A!", "b.test.ts+"]);
        let b = drawn(&state, &[Tests::in_path("/p/src/b.test.ts")], "", false);
        assert_eq!(b[b.len() - 2..], ["b.test.ts+", " three+"], "one that is gone from the text shows no more");
    }
}
