//! The environment that requests get their variables from: choosing it, and the files it is in.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use casterm_git::Repo;
use casterm_http::environment::{PRIVATE, PUBLIC};
use casterm_proto::http::Exchanges;
use casterm_proto::request::Exchanging;
use casterm_proto::{PaneId, Request, paths};
use gpui_kit::component::Sizable;
use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::*;

use crate::window::hub::{fail, request, tell};
use crate::window::island::Note;
use crate::window::windows;

/// What a new file with environments begins with.
const FIRST: &str = "{\n  \"dev\": {\n    \"host\": \"http://localhost:3000\"\n  }\n}\n";
const FIRST_SECRETS: &str = "{\n  \"dev\": {\n    \"token\": \"\"\n  }\n}\n";
const NONE: &str = "No environment";

/// A button with the environment of a project's requests, whose menu has the others there are for a folder.
pub fn choose(
    id: &'static str,
    folder: PathBuf,
    names: &[String],
    exchanges: &Rc<Exchanges>,
    pane: PaneId,
) -> impl IntoElement + use<> {
    let (names, exchanges) = (names.to_vec(), exchanges.clone());
    let chosen = exchanges.environment.clone().filter(|chosen| names.contains(chosen));
    let label = chosen.clone().unwrap_or_else(|| NONE.into());
    let button = Button::new(id).ghost().small().dropdown_caret(true).label(label);
    button.dropdown_menu(move |mut menu, _, _| {
        let use_it = |name: Option<String>| {
            let root = exchanges.root.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                let action = Exchanging::Use { environment: name.clone() };
                request(Request::Exchange { root: root.clone(), action }, cx);
            }
        };
        for name in &names {
            let item = PopupMenuItem::new(name.clone()).checked(Some(name) == chosen.as_ref());
            menu = menu.item(item.on_click(use_it(Some(name.clone()))));
        }
        menu = menu.item(PopupMenuItem::new(NONE).checked(chosen.is_none()).on_click(use_it(None))).separator();
        if let Some(name) = &chosen {
            let (is_open, root, name) = (exchanges.open_to_agents.contains(name), exchanges.root.clone(), name.clone());
            let item =
                PopupMenuItem::new(format!("Agents may send anything in {name} without asking")).checked(is_open);
            menu = menu.item(item.on_click(move |_, _, cx| {
                let action = Exchanging::OpenToAgents { environment: name.clone(), is_open: !is_open };
                request(Request::Exchange { root: root.clone(), action }, cx);
            }));
        }
        for (words, is_secret) in [("Edit the variables", false), ("Edit the secrets", true)] {
            let (root, folder) = (exchanges.root.clone(), folder.clone());
            menu = menu
                .item(PopupMenuItem::new(words).on_click(move |_, _, cx| edit(&root, &folder, is_secret, pane, cx)));
        }
        let root = exchanges.root.clone();
        menu.separator().item(PopupMenuItem::new("Forget all answers and cookies").on_click(move |_, _, cx| {
            request(Request::Exchange { root: root.clone(), action: Exchanging::Forget }, cx);
        }))
    })
}

/// Opens the file with the variables or the secrets that count in a folder, which is made if there is none.
fn edit(root: &Path, folder: &Path, is_secret: bool, pane: PaneId, cx: &mut App) {
    let name = if is_secret { PRIVATE } else { PUBLIC };
    let mut above = folder.ancestors().take_while(|above| above.starts_with(root)).map(|above| above.join(name));
    let known = above.find(|path| path.is_file());
    let path = known.unwrap_or_else(|| {
        let path = root.join(name);
        match paths::write(&path, if is_secret { FIRST_SECRETS } else { FIRST }) {
            Ok(()) if is_secret => ignore(&path, cx),
            Ok(()) => {}
            Err(error) => fail(format!("{name} is not made: {error}"), cx),
        }
        path
    });
    windows::open(Request::open(&path, None, Some(pane)), cx);
}

/// Whether git would take a file with secrets into a commit.
pub fn is_in_view(path: &Path) -> bool {
    Repo::at(path).is_ok_and(|repo| repo.run(&["check-ignore", "-q", "--", &path.to_string_lossy()]).is_err())
}

/// Has git ignore a file with secrets.
pub fn ignore(path: &Path, cx: &mut App) {
    let Some(repo) = Repo::at(path).ok().filter(|_| is_in_view(path)) else { return };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let file = repo.root.join(".gitignore");
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    match paths::write(&file, format!("{text}{name}\n")) {
        Ok(()) => tell(Note::done(format!("git ignores {name} from now on")), cx),
        Err(error) => fail(format!("git does not ignore {name}: {error}"), cx),
    }
}

#[cfg(test)]
mod tests {
    use casterm_git::Repo;

    use super::is_in_view;

    #[test]
    fn secrets_are_in_view_until_git_ignores_them() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let secrets = root.join("api/http-client.private.env.json");
        assert!(!is_in_view(&secrets), "there is no repository");
        Repo { root: root.clone() }.run(&["init", "-q"]).unwrap();
        assert!(is_in_view(&secrets));
        std::fs::write(root.join(".gitignore"), "http-client.private.env.json\n").unwrap();
        assert!(!is_in_view(&secrets));
    }
}
