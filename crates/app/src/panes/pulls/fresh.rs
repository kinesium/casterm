//! Keeping up with GitHub, which tells nobody of what changes there: a view asks again soon while something runs, and
//! otherwise once in a while, as long as somebody looks at it.

use std::time::{Duration, Instant};

use gpui_kit::*;

/// How long what runs is left alone where the user looks, and where they do not.
const SOON: Duration = Duration::from_secs(10);
const UNSEEN: Duration = Duration::from_secs(30);
/// How long anything else is.
const LATER: Duration = Duration::from_secs(60);
/// How long after a push GitHub may take to begin with its checks.
const BEGINS: Duration = Duration::from_secs(90);

pub struct Fresh {
    /// Whether it is time to ask again, which waits until somebody looks.
    is_stale: bool,
    /// Whether the view was drawn since it last asked.
    is_seen: bool,
    /// Until when something is about to begin.
    begins: Option<Instant>,
    _next: Task<()>,
}

impl Default for Fresh {
    fn default() -> Self {
        Self { is_stale: false, is_seen: false, begins: None, _next: Task::ready(()) }
    }
}

pub trait KeepsUp: Sized + 'static {
    fn fresh(&mut self) -> &mut Fresh;

    /// Whether something runs, of which the user wants to know the end wherever they are.
    fn runs(&self) -> bool;

    /// Asks GitHub, and calls [`ask_later`](Self::ask_later) with its answer.
    fn load(&mut self, cx: &mut Context<Self>);

    /// Whether to ask again soon, as something runs or is about to.
    fn is_busy(&mut self) -> bool {
        self.fresh().begins.is_some_and(|until| until > Instant::now()) || self.runs()
    }

    /// To be called after a push, whose checks are to come.
    fn pushed(&mut self, cx: &mut Context<Self>) {
        let fresh = self.fresh();
        (fresh.begins, fresh.is_stale) = (Some(Instant::now() + BEGINS), true);
        cx.notify();
    }

    fn ask_later(&mut self, cx: &mut Context<Self>) {
        let fresh = self.fresh();
        fresh.is_stale = false;
        let was_seen = std::mem::take(&mut fresh.is_seen);
        let wait = match self.is_busy() {
            true if was_seen => SOON,
            true => UNSEEN,
            false => LATER,
        };
        self.fresh()._next = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |this, cx| {
                if this.is_busy() {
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
