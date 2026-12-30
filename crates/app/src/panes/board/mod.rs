//! The board pane: what there is to do. A project has one board, which is what kalfa has of its work, so that it shows
//! the same work as the project's agents have, in Casterm or not. Where the user has no kalfa it is a file of cards.

mod cards;
mod held;
mod look;
mod work;

use std::path::{Path, PathBuf};

use casterm_paper::Folder;
use gpui_kit::component::v_flex;
use gpui_kit::*;

use self::cards::Cards;
use self::work::{Known, WorkBoard};

pub struct BoardPane {
    cards: Entity<Cards>,
    /// Only for the board that a project has, and not for one in a file of its own.
    work: Option<Entity<WorkBoard>>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl BoardPane {
    pub fn new(path: PathBuf, root: &Path, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let is_projects = path == Folder::of(root).board();
        let cards = cx.new(|cx| Cards::new(path, focus.clone(), cx));
        let work = is_projects.then(|| cx.new(|cx| WorkBoard::new(root.to_owned(), focus.clone(), window, cx)));
        let subscriptions = work.iter().map(|work| cx.observe(work, |_, _, cx| cx.notify())).collect();
        Self { cards, work, focus, _subscriptions: subscriptions }
    }

    /// Keeps what was being written.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.cards.update(cx, |cards, cx| cards.finish(cx));
        if let Some(work) = &self.work {
            work.update(cx, |work, cx| work.finish(cx));
        }
    }
}

/// The branch for a worktree in which an agent does some work, by the first words of that.
fn branch_for(title: &str) -> String {
    let title = title.to_lowercase();
    let words = title.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty()).take(6);
    words.collect::<Vec<_>>().join("-")
}

impl Focusable for BoardPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for BoardPane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let work = self.work.as_ref().map(|work| (work, work.read(cx).known()));
        let pane = v_flex().size_full();
        match work {
            // What there is shows once that is known, rather than an empty board that something else takes the place of.
            Some((_, Known::NotYet)) => pane.track_focus(&self.focus),
            Some((work, Known::There(_) | Known::Trouble(_))) => pane.child(work.clone()),
            Some((_, Known::Absent)) | None => pane.child(self.cards.clone()),
        }
    }
}
