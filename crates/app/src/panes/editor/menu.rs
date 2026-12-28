//! The menus of the editor: on the text, and on the line numbers beside it.

use casterm_proto::debugger::Breakpoint;
use gpui_kit::component::input::{ToggleCodeActions, default_context_menu};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::*;

use super::file::TextFile;
use super::line_beside;
use crate::window::commands::*;
use crate::window::hub::Hub;

/// The menu for wherever a text is clicked. All of it is about the cursor, which goes there first.
pub fn on(text: &TextFile) -> impl Fn(NativeMenu, &mut Window, &mut App) -> NativeMenu + use<> {
    let (editor, path) = (text.editor.clone(), text.intelligence.path.clone());
    move |menu, _, cx| {
        let editor = editor.read(cx);
        if let Some(line) = editor.context_menu_hit().and_then(line_beside) {
            let breakpoints = &Hub::of(cx).read(cx).debugger.breakpoints;
            return on_line(menu, breakpoints.iter().find(|it| it.path == path && it.line == line));
        }
        let can = editor.context_menu_capabilities();
        let menu = menu
            .menu("Go to definition", GoToDefinition.boxed_clone())
            .menu("Go to implementations", GoToImplementation.boxed_clone())
            .menu("Find usages", FindUsages.boxed_clone())
            .menu("Rename…", RenameSymbol.boxed_clone())
            .menu_with_disabled("Fix or refactor…", !can.has_code_actions(), ToggleCodeActions.boxed_clone())
            .separator()
            .menu("Send to the agent", SendToAgent.boxed_clone())
            .separator();
        // The kit's own begins with what is above when it is told of code.
        default_context_menu(menu, can.code_editor(false))
    }
}

fn on_line(menu: NativeMenu, breakpoint: Option<&Breakpoint>) -> NativeMenu {
    let has = |more: Option<&String>| more.is_some();
    let toggle = if breakpoint.is_some() { "Remove the breakpoint" } else { "Set a breakpoint" };
    let (condition, log) = breakpoint.map_or((None, None), |it| (it.condition.as_ref(), it.log.as_ref()));
    menu.menu(toggle, ToggleBreakpoint.boxed_clone())
        .menu_with_check("Stop only where…", has(condition), BreakpointCondition.boxed_clone())
        .menu_with_check("Write instead of stopping…", has(log), BreakpointLog.boxed_clone())
}
