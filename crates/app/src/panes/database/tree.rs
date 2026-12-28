//! The list beside the rows: the user's SQL, what agents asked, and the tables with their columns.

use casterm_proto::AgentState;
use casterm_proto::database::{Asked, Outcome, Table};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{DatabasePane, View};
use crate::search;
use crate::ui::{Looks, icon_button, rows, section};
use crate::window::agents;
use crate::window::hub::Hub;
use crate::window::theme::ActiveTones;

#[derive(Clone)]
enum Row {
    Console,
    Title(SharedString),
    Asked(Asked),
    /// A table, by its place among them.
    Table(usize),
    /// A column of a table.
    Column(usize, usize),
}

const WIDTH: Pixels = px(230.0);
const ROW: Pixels = px(27.0);
/// How many of the statements of agents are offered.
const MOST_ASKED: usize = 6;

impl DatabasePane {
    /// The tables whose names have what is looked for, the best first.
    pub fn found(&self, cx: &App) -> Vec<&Table> {
        self.places(cx).into_iter().map(|at| &self.tables[at]).collect()
    }

    fn places(&self, cx: &App) -> Vec<usize> {
        let query = self.find.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return (0..self.tables.len()).collect();
        }
        search::completing(&query, self.tables.iter().map(|table| table.name.as_str()))
    }

    fn rows(&self, all: &[Asked], cx: &App) -> Vec<Row> {
        let is_looking = !self.find.read(cx).value().trim().is_empty();
        let mut rows = Vec::new();
        if !is_looking {
            rows.push(Row::Console);
            let asked: Vec<Row> = self.asked(all).rev().take(MOST_ASKED).cloned().map(Row::Asked).collect();
            if !asked.is_empty() {
                rows.push(Row::Title("Asked by agents".into()));
                rows.extend(asked);
            }
        }
        let places = self.places(cx);
        let several = self.tables.iter().any(|table| table.schema != self.tables[0].schema);
        let mut schema = None;
        for at in places {
            let table = &self.tables[at];
            if !is_looking && schema != Some(&table.schema) {
                schema = Some(&table.schema);
                rows.push(Row::Title(if several { table.schema.clone().into() } else { "Tables".into() }));
            }
            rows.push(Row::Table(at));
            if self.opened.contains(&(table.schema.clone(), table.name.clone())) {
                rows.extend((0..table.columns.len()).map(|column| Row::Column(at, column)));
            }
        }
        rows
    }

    pub fn render_tree(&self, all: &[Asked], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let count = self.rows(all, cx).len();
        let list = rows("tables", count, cx, |this, index, cx| {
            let all = Hub::of(cx).read(cx).queries.clone();
            // The list may have changed since it was counted.
            let row = this.rows(&all, cx).get(index).cloned();
            row.map_or_else(|| div().into_any_element(), |row| this.render_row(index, row, cx))
        });
        v_flex()
            .when(self.is_narrow, |list| list.flex_1())
            .when(!self.is_narrow, |list| list.flex_none().w(WIDTH))
            .h_full()
            .child(
                h_flex()
                    .flex_none()
                    .mx(px(8.0))
                    .mb(px(6.0))
                    .h(px(28.0))
                    .rounded(px(8.0))
                    .bg(cx.tones().well)
                    .child(Input::new(&self.find).small().appearance(false).cleanable(true)),
            )
            .child(div().flex_1().min_h_0().px(px(6.0)).child(list.size_full()))
    }

    fn render_row(&self, index: usize, row: Row, cx: &mut Context<Self>) -> AnyElement {
        let ink = cx.tones().ink;
        let line = |is_chosen: bool| {
            h_flex().id(index).w_full().h(ROW).px(px(8.0)).gap(px(7.0)).rounded(px(7.0)).choice(is_chosen, cx)
        };
        let sign = |icon: IconName| Icon::new(icon).flex_none().size(px(13.0)).text_color(ink.faint);
        match row {
            Row::Title(title) => section("", cx).h(ROW).px(px(8.0)).pt(px(4.0)).child(title).into_any_element(),
            Row::Console => line(self.view == View::Console)
                .child(sign(IconName::SquareTerminal))
                .child("SQL")
                .on_click(cx.listener(|this, _, window, cx| this.show_console(window, cx)))
                .into_any_element(),
            Row::Asked(asked) => {
                let state = match &asked.outcome {
                    Outcome::Waits => AgentState::Blocked,
                    Outcome::Runs => AgentState::Working,
                    Outcome::Failed { .. } | Outcome::Refused { .. } => AgentState::Failed,
                    Outcome::Rows { .. } | Outcome::Changed { .. } => AgentState::Idle,
                };
                let (id, words) = (asked.id, asked.sql.split_whitespace().collect::<Vec<_>>().join(" "));
                line(self.view == View::Asked(id))
                    .child(agents::light(state, cx))
                    .child(div().min_w_0().truncate().text_color(ink.soft).child(words))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.once_free(window, cx, move |this, _, cx| {
                            this.shows_list = false;
                            this.show_asked(id, cx);
                        });
                    }))
                    .into_any_element()
            }
            Row::Table(at) => {
                let table = &self.tables[at];
                let key = (table.schema.clone(), table.name.clone());
                let is_open = self.opened.contains(&key);
                let icon = if is_open { IconName::ChevronDown } else { IconName::ChevronRight };
                let (group, opens) = (SharedString::from(format!("table-{index}")), key.clone());
                let columns =
                    icon_button(("columns", index), icon, if is_open { "Hide its columns" } else { "Its columns" });
                let columns = columns.size(px(20.0)).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.opened.remove(&opens) {
                        this.opened.insert(opens.clone());
                    }
                    cx.stop_propagation();
                    cx.notify();
                }));
                line(self.view == View::Table(key.0.clone(), key.1.clone()))
                    .group(group.clone())
                    .child(sign(if table.is_view { IconName::Eye } else { IconName::Table2 }))
                    .child(div().flex_1().min_w_0().truncate().child(table.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .when(!is_open, |it| it.invisible())
                            .group_hover(group, |it| it.visible())
                            .child(columns),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_table(key.0.clone(), key.1.clone(), String::new(), window, cx);
                    }))
                    .into_any_element()
            }
            Row::Column(table, column) => {
                let column = &self.tables[table].columns[column];
                let refers = column.refers_to.as_ref().map(|other| format!(" → {other}")).unwrap_or_default();
                h_flex()
                    .id(index)
                    .h(ROW)
                    .pl(px(28.0))
                    .pr(px(8.0))
                    .gap(px(7.0))
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex_none()
                            .max_w(relative(0.6))
                            .truncate()
                            .text_color(ink.soft)
                            .child(column.name.clone()),
                    )
                    .children(
                        column
                            .is_key
                            .then(|| Icon::new(IconName::KeyRound).flex_none().size(px(11.0)).text_color(ink.faint)),
                    )
                    .child(div().min_w_0().truncate().text_color(ink.faint).child(format!("{}{refers}", column.kind)))
                    .into_any_element()
            }
        }
    }
}
