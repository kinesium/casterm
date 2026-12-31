//! Finding words on a page. The system draws the page over whatever the window draws there, so what is looked for is
//! typed in the pane's bar.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable, h_flex};
use gpui_kit::*;

use super::{BrowserPane, page};
use crate::ui::icon_button;
use crate::window::commands::Find;
use crate::window::theme::ActiveTones;

pub struct Finding {
    input: Entity<InputState>,
    /// Whether the page has no such words.
    is_missing: bool,
    _events: Subscription,
}

impl BrowserPane {
    pub(super) fn toggle_find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        if self.finding.is_some() {
            return self.end_find(window, cx);
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Find on the page"));
        input.update(cx, |input, cx| input.focus(window, cx));
        let events = cx.subscribe_in(&input, window, |this, input, event, window, cx| match event {
            InputEvent::Change => this.find_from_here(cx),
            InputEvent::PressEnter { shift, .. } => this.find_next(*shift, cx),
            InputEvent::Blur if input.read(cx).value().is_empty() => this.end_find(window, cx),
            _ => {}
        });
        self.finding = Some(Finding { input, is_missing: false, _events: events });
        cx.notify();
    }

    /// Looks for the words as they are typed, from the place on that the last ones were found at.
    fn find_from_here(&mut self, cx: &mut Context<Self>) {
        if let Some(page) = &self.page {
            let _ =
                page.read(cx).raw().evaluate_script("getSelection().rangeCount && getSelection().collapseToStart()");
        }
        self.find_next(false, cx);
    }

    /// Goes to the next place that has the words, around the page's ends, or to the one before.
    fn find_next(&mut self, back: bool, cx: &mut Context<Self>) {
        let (Some(finding), Some(page)) = (&self.finding, &self.page) else { return };
        let words = finding.input.read(cx).value();
        let (found, there) = flume::bounded(1);
        page::find(page.read(cx).raw(), &words, back, move |is_there| {
            let _ = found.try_send(is_there);
        });
        cx.spawn(async move |this, cx| {
            let Ok(is_there) = there.recv_async().await else { return };
            let _ = this.update(cx, |this, cx| {
                if let Some(finding) = &mut this.finding {
                    finding.is_missing = !is_there && !finding.input.read(cx).value().is_empty();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn end_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = None;
        self.focus_page(window, cx);
        cx.notify();
    }

    pub(super) fn render_finding(&self, finding: &Finding, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let ink = if finding.is_missing { tones.failed.ink } else { tones.ink.text };
        h_flex()
            .flex_none()
            .rounded(px(7.0))
            .bg(tones.hollow)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.end_find(window, cx);
                }
            }))
            .child(Input::new(&finding.input).text_color(ink).small().w(px(180.0)).appearance(false))
            .child(
                icon_button("before", IconName::ChevronUp, "The one before")
                    .on_click(cx.listener(|this, _, _, cx| this.find_next(true, cx))),
            )
            .child(
                icon_button("after", IconName::ChevronDown, "The one after")
                    .on_click(cx.listener(|this, _, _, cx| this.find_next(false, cx))),
            )
    }
}
