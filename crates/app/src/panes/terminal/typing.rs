//! What the user types, pastes and drops into a terminal, and what they copy from it.

use std::ops::Range;

use casterm_proto::paths;
use casterm_term::{Engine, KeyAction, shell_words};
use gpui_kit::*;
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::NSApplication;

use super::{TerminalView, keys};
use crate::window::commands::Copy;
use crate::window::config::{Config, OptionAsAlt};

impl TerminalView {
    /// Sends what the user typed, and shows the present again if they had scrolled away.
    fn typed(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if bytes.is_empty() {
            return;
        }
        if let Some(engine) = &mut self.engine {
            engine.scroll_to_bottom();
            engine.clear_selection();
        }
        self.cursor_on = true;
        self.take_size_back();
        self.send(bytes);
        cx.notify();
    }

    /// Whether what is typed is the program's, rather than that of the field to find something in.
    fn takes_keys(&self, window: &Window) -> bool {
        self.composing.is_none() && self.focus.is_focused(window)
    }

    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = option_is_alt(cx);
        let stroke = &event.keystroke;
        let is_ours = self.takes_keys(window);
        let Some(engine) = self.engine.as_mut().filter(|_| is_ours) else { return };
        if let Some(bytes) = keys::in_line(stroke, engine.tells_keys_apart()) {
            cx.stop_propagation();
            return self.typed(bytes.to_vec(), cx);
        }
        // Any other chord with ⌘ is Casterm's.
        if stroke.modifiers.platform {
            return;
        }
        if keys::types_text(stroke, option_as_alt) && !engine.reports_all_keys() {
            // The system's text input delivers it, composed where the language needs it.
            return;
        }
        let action = if event.is_held { KeyAction::Repeat } else { KeyAction::Press };
        let press = keys::press(stroke, window.modifiers().shift, action, option_as_alt);
        let bytes = engine.encode_key(&press).unwrap_or_default();
        if !bytes.is_empty() {
            cx.stop_propagation();
            self.typed(bytes, cx);
        }
    }

    pub fn key_up(&mut self, event: &KeyUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let option_as_alt = option_is_alt(cx);
        if event.keystroke.modifiers.platform || !self.takes_keys(window) {
            return;
        }
        let Some(engine) = self.engine.as_mut().filter(|engine| engine.reports_releases()) else { return };
        let press = keys::press(&event.keystroke, window.modifiers().shift, KeyAction::Release, option_as_alt);
        let bytes = engine.encode_key(&press).unwrap_or_default();
        self.send(bytes);
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.engine.as_ref().and_then(Engine::selected_text) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
        let text = item.text().filter(|text| !text.is_empty()).unwrap_or_else(|| {
            // Agents take a picture as the path of its file.
            shell_words(&item.entries().iter().filter_map(save_picture).collect::<Vec<_>>())
        });
        self.paste_text(&text, cx);
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bytes = self.engine.as_ref().and_then(|engine| engine.encode_paste(text).ok()).unwrap_or_default();
        self.typed(bytes, cx);
    }

    pub fn drop_files(&mut self, files: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let paths: Vec<String> = files.paths().iter().map(|path| path.to_string_lossy().into_owned()).collect();
        self.focus.focus(window, cx);
        self.paste_text(&format!("{} ", shell_words(&paths)), cx);
    }
}

/// Whether the Option key that is held now is Alt.
fn option_is_alt(cx: &App) -> bool {
    match cx.global::<Config>().window.option_as_alt {
        OptionAsAlt::Both => true,
        OptionAsAlt::Left => !holds_right_option(),
        OptionAsAlt::Right => holds_right_option(),
        OptionAsAlt::Neither => false,
    }
}

/// Whether it is the Option key at the right, which only the system's own event says.
#[cfg(target_os = "macos")]
fn holds_right_option() -> bool {
    /// `NX_DEVICERALTKEYMASK` of IOKit.
    const RIGHT_OPTION: usize = 0x40;
    let app = MainThreadMarker::new().map(NSApplication::sharedApplication);
    app.and_then(|app| app.currentEvent()).is_some_and(|event| event.modifierFlags().0 & RIGHT_OPTION != 0)
}

#[cfg(not(target_os = "macos"))]
fn holds_right_option() -> bool {
    false
}

/// Keeps a picture from the clipboard as a file, and answers with its path.
fn save_picture(entry: &ClipboardEntry) -> Option<String> {
    let ClipboardEntry::Image(image) = entry else { return None };
    let extension = image.format().mime_type().rsplit('/').next().unwrap_or("png");
    let path = paths::home().join("pasted").join(format!("{:x}.{extension}", image.id()));
    paths::write(&path, image.bytes()).ok()?;
    Some(path.to_string_lossy().into_owned())
}

/// The system's text input, which composes characters from several keys. The terminal's text is not its to change, so
/// it is told of none.
pub struct TextInput(pub Entity<TerminalView>);

impl TextInput {
    fn compose(&self, text: Option<String>, cx: &mut App) {
        self.0.update(cx, |view, cx| {
            view.composing = text;
            cx.notify();
        });
    }
}

impl InputHandler for TextInput {
    /// A held key repeats, rather than offering its accents.
    fn apple_press_and_hold_enabled(&mut self) -> bool {
        false
    }

    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut App) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.0.read(cx).composing.as_ref().map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        self.compose(None, cx);
    }

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut App) {
        self.compose(None, cx);
        self.0.update(cx, |view, cx| view.typed(text.as_bytes().to_vec(), cx));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) {
        self.compose(Some(text.to_owned()).filter(|text| !text.is_empty()), cx);
    }

    /// Where the input method puts its candidates: at the cursor.
    fn bounds_for_range(&mut self, _: Range<usize>, _: &mut Window, cx: &mut App) -> Option<Bounds<Pixels>> {
        self.0.update(cx, |view, _| {
            let engine = view.engine.as_mut()?;
            let (width, height) = engine.size().cell;
            let cell = size(px(f32::from(width) / view.scale), px(f32::from(height) / view.scale));
            let cursor = engine.frame().ok()?.cursor?;
            let place = point(cell.width * f32::from(cursor.col), cell.height * f32::from(cursor.row));
            Some(Bounds { origin: view.grid.origin + place, size: cell })
        })
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut App) -> Option<usize> {
        None
    }
}
