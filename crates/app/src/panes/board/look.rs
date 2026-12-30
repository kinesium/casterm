//! How columns and cards look, whoever keeps them.

use gpui_kit::assets::IconName;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use crate::ui::IconButton;
use crate::window::theme::ActiveTones;

/// The columns beside each other.
///
/// The board and its [`cards`] each scroll along their own axis only: otherwise the board takes scrolling down a
/// column as scrolling sideways, and moves with it.
pub fn board(columns: Vec<AnyElement>) -> Stateful<Div> {
    let board = h_flex().id("board").size_full().items_start().overflow_x_scroll().restrict_scroll_to_axis();
    board.p(px(14.0)).gap(px(14.0)).children(columns)
}

/// A column with what is over its cards, which it holds in [`cards`].
pub fn column(id: usize, name: &str, count: usize, add: Option<IconButton>, cx: &App) -> Stateful<Div> {
    let count = div().text_xs().text_color(cx.tones().ink.faint).child(count.to_string());
    let name = div().font_weight(FontWeight::MEDIUM).child(name.to_owned());
    let head = h_flex().px_1().h(px(26.0)).gap_2().child(name).child(count).child(div().flex_1()).children(add);
    v_flex().id(("column", id)).flex_1().min_w(px(190.0)).max_w(px(340.0)).h_full().gap_2().child(head)
}

pub fn cards(column: usize, cx: &App) -> Stateful<Div> {
    let cards = v_flex().id(("cards", column)).flex_1().min_h_0().overflow_y_scroll().restrict_scroll_to_axis();
    cards.gap_2().p_1().rounded(cx.theme().radius_lg)
}

/// A card with its title and what else it says.
pub fn card(id: impl Into<SharedString>, title: impl Into<SharedString>, details: &str, cx: &App) -> Stateful<Div> {
    let tones = *cx.tones();
    let details = details.trim().to_owned();
    v_flex()
        .id(id.into())
        .group("card")
        .px(px(12.0))
        .py(px(10.0))
        .gap_1()
        .rounded(px(10.0))
        .bg(tones.card)
        .hover(|it| it.bg(tones.card.blend(tones.hover)))
        .child(TextView::markdown("title", title.into()))
        .when(!details.is_empty(), |it| {
            let details = TextView::markdown("details", details);
            it.child(div().text_xs().max_h(px(72.0)).overflow_hidden().text_color(tones.ink.soft).child(details))
        })
}

/// What a card offers while the pointer is on it.
pub fn offer(words: &'static str, icon: IconName, cx: &App) -> Stateful<Div> {
    let tones = *cx.tones();
    h_flex()
        .id(words)
        .h_0()
        .overflow_hidden()
        .gap(px(6.0))
        .text_size(px(12.0))
        .text_color(tones.ink.soft)
        .group_hover("card", |offer| offer.h(px(22.0)).mt_1())
        .hover(|offer| offer.text_color(tones.ink.text))
        .child(Icon::new(icon).size(px(13.0)))
        .child(words)
}
