//! The board pane: what there is to do. A project has the cards that the user keeps in a file, and where they have kalfa
//! also the work that its agents know of: notes, the tasks in work, and what is done.

mod cards;
mod look;
mod work;

use std::path::{Path, PathBuf};

use casterm_paper::Folder;
use gpui_kit::component::v_flex;
use gpui_kit::*;

use self::cards::Cards;
use self::work::{Known, WorkBoard};
use crate::ui::{bar, tab};

pub struct BoardPane {
    cards: Entity<Cards>,
    /// Only on the board that a project has, and not on one in a file of its own.
    work: Option<Entity<WorkBoard>>,
    /// Which one shows, once it is known that there are two.
    shown: Option<View>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Work,
    Cards,
}

impl BoardPane {
    pub fn new(path: PathBuf, root: &Path, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let is_projects = path == Folder::of(root).board();
        let cards = cx.new(|cx| Cards::new(path, focus.clone(), cx));
        let work = is_projects.then(|| cx.new(|cx| WorkBoard::new(root.to_owned(), focus.clone(), window, cx)));
        let mut subscriptions = vec![cx.observe(&cards, |_, _, cx| cx.notify())];
        subscriptions.extend(work.iter().map(|work| cx.observe(work, |_, _, cx| cx.notify())));
        Self { cards, work, shown: None, focus, _subscriptions: subscriptions }
    }

    /// Keeps what was being written.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        self.cards.update(cx, |cards, cx| cards.finish(cx));
        if let Some(work) = &self.work {
            work.update(cx, |work, cx| work.finish(cx));
        }
    }

    /// The work and the tabs of the two, where there is any beside the cards.
    fn work_here(&self, cx: &App) -> Option<&Entity<WorkBoard>> {
        self.work.as_ref().filter(|work| !matches!(work.read(cx).known(), Known::NotYet | Known::Absent))
    }

    fn view(&mut self, cx: &App) -> View {
        if self.work_here(cx).is_none() {
            return View::Cards;
        }
        // Cards that the user wrote are what they come for. That is asked once, or the first card that an agent adds would
        // take the other view from under their eyes.
        let first = if self.cards.read(cx).has_any() { View::Cards } else { View::Work };
        *self.shown.get_or_insert(first)
    }

    fn render_tabs(&self, shown: View, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = [("Work", View::Work), ("Cards", View::Cards)].map(|(words, view)| {
            tab(words, view == shown, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.finish(cx);
                this.shown = Some(view);
                cx.notify();
            }))
        });
        bar().children(tabs)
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
        let is_unknown = self.work.as_ref().is_some_and(|work| matches!(work.read(cx).known(), Known::NotYet));
        // What there is shows once that is known, rather than an empty board that something else then takes the place of.
        if is_unknown && !self.cards.read(cx).has_any() {
            return v_flex().size_full().track_focus(&self.focus);
        }
        let shown = self.view(cx);
        let work = self.work_here(cx).cloned();
        let tabs = work.is_some().then(|| self.render_tabs(shown, cx));
        let view = match work.filter(|_| shown == View::Work) {
            Some(work) => work.into_any_element(),
            None => self.cards.clone().into_any_element(),
        };
        v_flex().size_full().children(tabs).child(div().flex_1().min_h_0().child(view))
    }
}
