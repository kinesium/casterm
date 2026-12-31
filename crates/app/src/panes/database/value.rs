//! A value with room for all of it, such as a text of many lines or JSON, below the rows it is from.

use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;

use super::DatabasePane;
use super::grid::Grid;
use crate::ui::{Pill, pill};
use crate::window::commands::{RunStatement, chord_of};
use crate::window::theme::ActiveTones;

pub struct Whole {
    at: (usize, usize),
    editor: Entity<EditorState>,
    /// The text as it was shown, by which one that nobody touched stays as it is in the database.
    shown: String,
    is_open: bool,
}

impl DatabasePane {
    /// Lets the user write into a cell: in its place, or below the rows where it needs more room.
    pub fn edit(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.grid.read(cx).delegate().needs_room(row, column) {
            return self.show_whole(row, column, window, cx);
        }
        self.whole = None;
        self.grid.update(cx, |grid, cx| Grid::edit(grid, row, column, window, cx));
    }

    pub fn show_whole(&mut self, row: usize, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx).delegate();
        let (text, is_open) = (grid.value(row, column).unwrap_or_default(), grid.is_open(row, column));
        let json = text.starts_with(['{', '[']).then(|| serde_json::from_str::<Value>(text).ok()).flatten();
        let (shown, language) = match json.and_then(|json| serde_json::to_string_pretty(&json).ok()) {
            Some(json) => (json, "json"),
            None => (text.to_owned(), "text"),
        };
        let editor = cx
            .new(|cx| EditorState::new(window, cx).language(language).line_number(false).default_value(shown.clone()));
        editor.update(cx, |editor, cx| {
            editor.set_soft_wrap(true, window, cx);
            editor.focus(window, cx);
        });
        self.whole = Some(Whole { at: (row, column), editor, shown, is_open });
        cx.notify();
    }

    /// Takes what was written into the cell, which changes nothing in the database yet.
    pub fn take_whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Whole { at: (row, column), editor, shown, is_open }) = self.whole.take() else { return };
        let text = editor.read(cx).text().to_string();
        if is_open && text != shown {
            self.grid.update(cx, |grid, cx| {
                grid.delegate_mut().set(row, column, Some(text));
                cx.notify();
            });
        }
        self.focus_grid(window, cx);
        cx.notify();
    }

    fn close_whole(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.whole = None;
        self.focus_grid(window, cx);
        cx.notify();
    }

    pub fn render_whole(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let whole = self.whole.as_ref()?;
        let take = whole.is_open.then(|| {
            pill("take-value", "Take it", Pill::Main)
                .keys(chord_of(&RunStatement, cx))
                .on_click(cx.listener(|this, _, window, cx| this.take_whole(window, cx)))
        });
        let close = pill("close-value", "Close", Pill::Soft)
            .on_click(cx.listener(|this, _, window, cx| this.close_whole(window, cx)));
        let editor = Editor::new(&whole.editor).h_full().appearance(false).bordered(false).readonly(!whole.is_open);
        Some(
            v_flex()
                .flex_none()
                .h(relative(0.42))
                .mx(px(10.0))
                .mb(px(10.0))
                .p(px(12.0))
                .gap(px(9.0))
                .rounded(px(10.0))
                .bg(cx.tones().hollow)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_whole(window, cx);
                    }
                }))
                .child(div().flex_1().min_h_0().child(editor))
                .child(h_flex().flex_none().gap(px(6.0)).children(take).child(close)),
        )
    }
}
