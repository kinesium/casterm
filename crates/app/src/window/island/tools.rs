//! The tools, each with the letter that opens it beside the user.

use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{Island, Opened};
use crate::panes::TOOLS;
use crate::window::commands::ISLAND;
use crate::window::theme::ActiveTones;

/// How many tools are side by side, and how wide each is.
const IN_A_ROW: usize = TOOLS.len().div_ceil(2);
const TILE: f32 = 76.0;
const BETWEEN: f32 = 2.0;
const ASIDE: f32 = 7.0;

impl Island {
    /// Shows the tools, or lets go of them again.
    pub fn show_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.opened {
            Some(Opened::Tools(_)) => self.close(window, cx),
            _ => self.open(Opened::Tools(0), window, cx),
        }
    }

    fn open_tool(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        // First, so the command finds the keyboard where the user had it.
        self.close(window, cx);
        window.defer(cx, move |window, cx| window.dispatch_action((TOOLS[index].command)(), cx));
    }

    fn key_in_tools(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Opened::Tools(chosen)) = &mut self.opened else { return };
        let Keystroke { key, modifiers, .. } = &event.keystroke;
        let mut step = |by: usize| *chosen = (*chosen + by) % TOOLS.len();
        match key.as_str() {
            "right" => step(1),
            "left" => step(TOOLS.len() - 1),
            "down" | "up" => {
                let below = (*chosen + IN_A_ROW) % (2 * IN_A_ROW);
                // The second row may be shorter.
                *chosen = below.min(TOOLS.len() - 1);
            }
            "enter" => {
                let chosen = *chosen;
                self.open_tool(chosen, window, cx);
            }
            "escape" => self.close(window, cx),
            key if !modifiers.modified() => match TOOLS.iter().position(|tool| key == tool.letter.to_string()) {
                Some(index) => self.open_tool(index, window, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub fn render_tools(&self, chosen: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tones = *cx.tones();
        let tiles = TOOLS.iter().enumerate().map(|(index, tool)| {
            v_flex()
                .id(tool.name)
                .relative()
                .w(px(TILE))
                .h(px(72.0))
                .items_center()
                .justify_center()
                .gap(px(7.0))
                .rounded(px(14.0))
                .text_size(px(12.0))
                .text_color(if index == chosen { tones.ink.text } else { tones.ink.soft })
                .when(index == chosen, |tile| tile.bg(tones.select))
                .child(Icon::new(tool.icon).size(px(18.0)))
                .child(tool.name)
                .child(
                    div()
                        .absolute()
                        .right(px(7.0))
                        .top(px(4.0))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if index == chosen { tones.accent } else { tones.ink.hint })
                        .child(tool.letter.to_uppercase().to_string()),
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if let Some(Opened::Tools(chosen)) = &mut this.opened
                        && *chosen != index
                    {
                        *chosen = index;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.open_tool(index, window, cx)))
        });
        h_flex()
            .key_context(ISLAND)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_in_tools))
            .flex_wrap()
            .w(px(IN_A_ROW as f32 * (TILE + BETWEEN) - BETWEEN + 2.0 * ASIDE))
            .gap(px(BETWEEN))
            .p(px(ASIDE))
            .children(tiles.collect::<Vec<_>>())
    }
}
