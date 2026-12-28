//! Keeping up with GitHub, which tells nobody of what changes there: a view asks again soon while something runs, and
//! otherwise once in a while, as long as somebody looks at it.

use std::time::Duration;

use gpui_kit::*;

/// How long what runs is left alone where the user looks, and where they do not.
const SOON: Duration = Duration::from_secs(10);
const UNSEEN: Duration = Duration::from_secs(30);
/// How long anything else is.
const LATER: Duration = Duration::from_secs(60);

pub struct Fresh {
    /// Whether it is time to ask again, which waits until somebody looks.
    is_stale: bool,
    /// Whether the view was drawn since it last asked.
    is_seen: bool,
    _next: Task<()>,
}

impl Default for Fresh {
    fn default() -> Self {
        Self { is_stale: false, is_seen: false, _next: Task::ready(()) }
    }
}

pub trait KeepsUp: Sized + 'static {
    fn fresh(&mut self) -> &mut Fresh;

    /// Whether something runs, of which the user wants to know the end wherever they are.
    fn runs(&self) -> bool;

    /// Asks GitHub, and calls [`ask_later`](Self::ask_later) with its answer.
    fn load(&mut self, cx: &mut Context<Self>);

    fn ask_later(&mut self, cx: &mut Context<Self>) {
        let fresh = self.fresh();
        fresh.is_stale = false;
        let was_seen = std::mem::take(&mut fresh.is_seen);
        let wait = match self.runs() {
            true if was_seen => SOON,
            true => UNSEEN,
            false => LATER,
        };
        self.fresh()._next = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.runs() {
                    return this.load(cx);
                }
                this.fresh().is_stale = true;
                cx.notify();
            });
        });
    }

    /// To be called as the view is drawn.
    fn seen(&mut self, cx: &mut Context<Self>) {
        self.fresh().is_seen = true;
        if std::mem::take(&mut self.fresh().is_stale) {
            self.load(cx);
        }
    }
}
