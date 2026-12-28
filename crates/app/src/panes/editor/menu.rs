//! The menus of the editor: on the text, and on the line numbers beside it.

use casterm_lang::testing::at_line;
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
    let (editor, path, tests) = (text.editor.clone(), text.intelligence.path.clone(), text.tests.clone());
    let requests = text.requests.as_ref().map(|requests| requests.knows.clone());
    move |menu, _, cx| {
        let editor = editor.read(cx);
        let line = editor.cursor_position().line + 1;
        if let Some(requests) = &requests {
            let knows = requests.borrow().clone();
            let menu = match knows.file.at_line(line) {
                Some(request) => menu
                    .menu(format!("Send {}", short(&request.key)), SendRequest.boxed_clone())
                    .menu("Copy as a curl command", CopyAsCurl.boxed_clone()),
                None => menu,
            };
            let menu = menu.menu("Send all of this file", SendRequests.boxed_clone()).separator();
            let menu = menu.menu("Send to the agent", SendToAgent.boxed_clone()).separator();
            return default_context_menu(menu, editor.context_menu_capabilities().code_editor(false));
        }
        let menu = match at_line(&tests, line) {
            Some(test) => {
                let name = short(test.names.last().map(String::as_str).unwrap_or_default());
                menu.menu(format!("Run {name}"), RunTest.boxed_clone())
                    .menu(format!("Debug {name}"), DebugTest.boxed_clone())
                    .separator()
            }
            None if !tests.is_empty() => menu.menu("Run the tests in this file", RunTest.boxed_clone()).separator(),
            None => menu,
        };
        if editor.context_menu_hit().and_then(line_beside).is_some() {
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

/// A name that is not wider than a menu should be.
fn short(name: &str) -> String {
    const LONGEST: usize = 40;
    match name.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &name[..at]),
        None => name.to_owned(),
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
