//! What a pull request changes, with the conversations about its lines below them.

use casterm_git::github::{Lines, Pull, Side, Thread};
use casterm_git::parse_diff;
use casterm_proto::Request;
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::diff::{DiffAnnotation, DiffFile, DiffLinePosition, DiffLineRange, DiffSide};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::page::{PullPage, View};
use super::talk::About;
use crate::ui::{icon_button, nothing};
use crate::window::windows;

/// Room for the files beside their diff.
const WITH_FILES: Pixels = px(820.0);

fn side(side: DiffSide) -> Side {
    if side == DiffSide::Original { Side::Left } else { Side::Right }
}

/// Lines of the diff, as GitHub knows them.
fn lines(range: &DiffLineRange) -> Lines {
    let (first, last) = ((side(range.side()), range.start()), (side(range.end_side()), range.end()));
    Lines { path: range.path().to_string(), last, first: (first != last).then_some(first) }
}

fn position(path: &str, (side, line): (Side, usize)) -> DiffLinePosition {
    let side = if side == Side::Left { DiffSide::Original } else { DiffSide::Modified };
    DiffLinePosition::new(path.to_owned(), side, line)
}

fn position_of(thread: &Thread) -> Option<DiffLinePosition> {
    Some(position(&thread.path, (thread.side, thread.line?)))
}

impl PullPage {
    /// Reads the changes of the commit the pull request is at, unless they are read already.
    pub fn read_changes(&mut self, cx: &mut Context<Self>) {
        let Some(pull) = self.page.as_ref().map(|page| page.pull.clone()) else { return };
        if self.read_for.as_ref() == Some(&pull.commit) {
            return;
        }
        self.read_for = Some(pull.commit.clone());
        if self.patch.files.is_empty() {
            self.unread = Some("Reading what it changes…".into());
        }
        let github = self.github.clone();
        let reading = cx.background_spawn(async move {
            let diff = github.diff(&pull)?;
            let (shown, files) = (DiffFile::parse(&diff)?, parse_diff(&diff));
            anyhow::ensure!(shown.len() == files.len(), "the diff is not to be understood");
            anyhow::Ok((shown, files, diff))
        });
        self._diff = cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((shown, files, diff)) => {
                        this.unread = files.is_empty().then(|| "It changes nothing".into());
                        this.patch.show(diff, files, shown, cx);
                        this.go_to_wanted(cx);
                    }
                    Err(error) => {
                        // Tried again when the user comes back to it.
                        this.read_for = None;
                        this.unread = Some(format!("{error:#}").into());
                    }
                }
                cx.notify();
            });
        });
    }

    /// Goes to the lines a conversation is about, among the changes.
    pub fn show_lines(&mut self, thread: &Thread, cx: &mut Context<Self>) {
        self.wanted = position_of(thread);
        self.show(View::Changes, cx);
        self.go_to_wanted(cx);
    }

    /// Goes to the lines the user wants to see, once they are read.
    fn go_to_wanted(&mut self, cx: &mut Context<Self>) {
        if !self.patch.files.is_empty()
            && let Some(position) = self.wanted.take()
        {
            self.patch.go_to(&position, cx);
        }
    }

    pub fn render_changes(&self, pull: &Pull, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        if let Some(why) = self.unread.clone() {
            return nothing(why, cx).into_any_element();
        }
        let threads = pull.threads.iter().enumerate();
        let threads =
            threads.filter_map(|(at, thread)| Some(DiffAnnotation::line(("thread", at), position_of(thread)?)));
        let writings = self.writings.iter().enumerate().filter_map(|(at, writing)| {
            let About::Lines(lines) = &writing.about else { return None };
            Some(DiffAnnotation::line(("writing", at), position(&lines.path, lines.last)))
        });
        let (rendered, writes, opens) = (cx.entity(), cx.entity(), cx.entity());
        let checkout = self.checkout.is_some();
        let diff = self
            .patch
            .draw(cx)
            .annotations(threads.chain(writings).collect::<Vec<_>>())
            .render_annotation(move |annotation, _, cx| {
                let ElementId::NamedInteger(kind, at) = annotation.id().clone() else {
                    return div().into_any_element();
                };
                rendered.update(cx, |this, cx| this.render_annotation(&kind, at as usize, cx))
            })
            .on_add_annotation(move |range, window, cx| {
                let about = About::Lines(lines(range));
                writes.update(cx, |this, cx| this.write(about, window, cx));
            })
            .render_header_suffix(move |file, _, _| {
                let (this, path) = (opens.clone(), file.path().clone());
                let open = icon_button("open", IconName::Pencil, "Open in the editor");
                let open = open.on_click(move |_, _, cx| this.update(cx, |this, cx| this.open_file(&path, cx)));
                h_flex().children(checkout.then_some(open))
            });
        let several = self.patch.files.len() > 1 && self.patch.width() >= WITH_FILES;
        let files = several.then(|| {
            v_flex()
                .id("files")
                .flex_none()
                .w(px(240.0))
                .h_full()
                .py_1()
                .overflow_y_scroll()
                .children(self.patch.file_rows(cx))
        });
        let this = cx.weak_entity();
        h_flex()
            .size_full()
            .items_start()
            .children(files)
            .child(div().flex_1().min_w_0().h_full().child(diff))
            .on_prepaint(move |bounds, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.patch.fit(bounds.size.width, cx) {
                        window.request_animation_frame();
                    }
                });
            })
            .into_any_element()
    }

    fn render_annotation(&mut self, kind: &str, at: usize, cx: &mut Context<Self>) -> AnyElement {
        if kind == "writing" {
            let Some(writing) = self.writings.get(at) else { return div().into_any_element() };
            let content = self.render_writing(writing, cx);
            return div().px(px(13.0)).py(px(8.0)).max_w(px(760.0)).child(content).into_any_element();
        }
        let thread = self.page.as_ref().and_then(|page| page.pull.threads.get(at)).cloned();
        match thread {
            Some(thread) => div().max_w(px(780.0)).child(self.render_thread(&thread, true, cx)).into_any_element(),
            None => div().into_any_element(),
        }
    }

    /// Opens a file in the editor, from the checkout that is on the branch.
    fn open_file(&self, path: &str, cx: &mut Context<Self>) {
        let Some(checkout) = &self.checkout else { return };
        let selected = self.patch.selected(cx).filter(|(_, range)| range.path() == path);
        let line =
            selected.filter(|(_, range)| range.side() == DiffSide::Modified).map(|(_, range)| range.start() as u32);
        windows::open(Request::open(&checkout.join(path), line, Some(self.pane)), cx);
    }
}

#[cfg(test)]
mod tests {
    use casterm_git::github::{Lines, Side};
    use gpui_kit::component::diff::{DiffLineRange, DiffSide};

    use super::lines;

    #[test]
    fn a_comment_on_one_line_names_no_first_one() {
        let one = DiffLineRange::new("a.rs", DiffSide::Modified, 4, 4);
        assert_eq!(lines(&one), Lines { path: "a.rs".into(), last: (Side::Right, 4), first: None });
        let across = DiffLineRange::new("a.rs", DiffSide::Original, 4, 6).with_end_side(DiffSide::Modified);
        let expected = Lines { path: "a.rs".into(), last: (Side::Right, 6), first: Some((Side::Left, 4)) };
        assert_eq!(lines(&across), expected);
    }
}
