//! What can be done with a cell and its row, from the menu on it.

use casterm_data::written;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::table::TableState;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::grid::Grid;
use super::{DatabasePane, View, first_line};

/// A longer value is cut where the menu names it.
const MOST_NAMED: usize = 28;

/// The menu on a cell of the rows, which is the chosen one from then on.
pub fn of_cell(
    pane: &Entity<DatabasePane>,
    grid: &Entity<TableState<Grid>>,
    (row, column): (usize, usize),
    menu: PopupMenu,
    cx: &mut App,
) -> PopupMenu {
    grid.update(cx, |table, cx| table.set_selected_cell(row, column, cx));
    let of_grid = grid.read(cx).delegate();
    let value = of_grid.value(row, column).map(str::to_owned);
    let copy = |words: &'static str, text: String| {
        PopupMenuItem::new(words)
            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
    };
    let csv = grid.clone();
    let menu = menu
        .item(copy("Copy", value.clone().unwrap_or_default()))
        .item(copy("Copy row as JSON", of_grid.row_as_json(row)))
        .item(PopupMenuItem::new("Copy these rows as CSV").on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(csv.read(cx).delegate().as_csv()));
        }))
        .separator()
        .item(on_pane(pane, "Show all of it", move |pane, window, cx| pane.show_whole(row, column, window, cx)));
    let (Some(table), Some(name)) = (&of_grid.table, of_grid.column_of_table(column)) else { return menu };

    let named = first_line(value.as_deref().unwrap_or("null"), MOST_NAMED);
    let only = (table.schema.clone(), table.name.clone(), written::equals(table, name, value.as_deref()));
    let only = on_pane(pane, format!("Only rows with {name} {named}"), move |pane, window, cx| {
        let (schema, table, is_it) = only.clone();
        pane.only_where(schema, table, is_it, window, cx);
    });
    let tables = pane.read(cx).tables.clone();
    let refers = table.columns.iter().find(|it| it.name == name).and_then(|it| it.refers_to.as_ref()?.rsplit_once('.'));
    let other = refers.and_then(|(other, key)| Some((tables.iter().find(|table| table.name == other)?, key)));
    let follow = other.zip(value.as_deref()).map(|((other, key), value)| {
        let place = (other.schema.clone(), other.name.clone(), written::equals(other, key, Some(value)));
        on_pane(pane, format!("Go to {} {named}", other.name), move |pane, window, cx| {
            let (schema, table, is_it) = place.clone();
            pane.show_table(schema, table, is_it, window, cx);
        })
    });
    let on_grid = |words: &'static str, act: fn(&mut Grid, usize, usize)| {
        let grid = grid.clone();
        PopupMenuItem::new(words).on_click(move |_, _, cx| {
            grid.update(cx, |table, cx| {
                act(table.delegate_mut(), row, column);
                cx.notify();
            });
        })
    };
    let gone = if of_grid.is_gone(row) { "Keep this row" } else { "Delete row" };
    menu.item(only)
        .when_some(follow, PopupMenu::item)
        .separator()
        .item(on_grid("Set to null", |grid, row, column| grid.set(row, column, None)))
        .item(on_grid("Copy into a new row", |grid, row, _| grid.add(Some(row))))
        .item(on_grid(gone, |grid, row, _| grid.toggle_gone(row)))
}

fn on_pane(
    pane: &Entity<DatabasePane>,
    words: impl Into<SharedString>,
    act: impl Fn(&mut DatabasePane, &mut Window, &mut Context<DatabasePane>) + 'static,
) -> PopupMenuItem {
    let pane = pane.clone();
    PopupMenuItem::new(words).on_click(move |_, window, cx| pane.update(cx, |pane, cx| act(pane, window, cx)))
}

impl DatabasePane {
    /// Leaves only the rows of a table for which one more condition holds.
    fn only_where(
        &mut self,
        schema: String,
        table: String,
        is_it: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_shown = self.view == View::Table(schema.clone(), table.clone());
        let before = if is_shown { self.condition.read(cx).value().trim().to_owned() } else { String::new() };
        let condition = if before.is_empty() { is_it } else { format!("({before}) AND {is_it}") };
        self.show_table(schema, table, condition, window, cx);
    }
}
