//! Rows, which are changed where they stand. The database hears nothing of it until the user has seen the SQL.

use std::collections::{BTreeMap, BTreeSet};

use casterm_data::written::{Change, Values, is_of_numbers};
use casterm_proto::database::{Cell, Rows, Table};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::table::{Column, ColumnSort, TableDelegate, TableState};
use gpui_kit::component::{Icon, Sizable, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::{DatabasePane, first_line, menu};
use crate::ui::nothing;
use crate::window::commands::CELL;
use crate::window::config::Config;
use crate::window::theme::ActiveTones;

pub struct Grid {
    pane: WeakEntity<DatabasePane>,
    pub rows: Rows,
    /// The table the rows are from, where they can be changed.
    pub table: Option<Table>,
    pub changes: Changes,
    editing: Option<Editing>,
    /// The column the rows are sorted by and whether they fall, where the user can choose another one.
    pub sorted: Option<Option<(String, bool)>>,
    pub is_loading: bool,
    widths: Vec<Pixels>,
}

/// What the user has written and not applied yet.
#[derive(Default)]
pub struct Changes {
    /// The new values of rows that were read, by their columns; nothing is `NULL`.
    cells: BTreeMap<usize, BTreeMap<usize, Option<String>>>,
    gone: BTreeSet<usize>,
    /// New rows, which stand before the others. What is not given is left to the database.
    added: Vec<BTreeMap<usize, Option<String>>>,
}

struct Editing {
    at: (usize, usize),
    input: Entity<InputState>,
    _events: Subscription,
}

/// A row as it is shown: a new one, or one of those that were read.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Added(usize),
    Read(usize),
}

/// What a cell shows.
enum Shown<'a> {
    Value(&'a str),
    Null,
    /// The database will give it a value.
    Given,
}

const WIDTHS: (f32, f32) = (64.0, 380.0);
const LETTERS: Pixels = px(12.5);
const BESIDE: Pixels = px(8.0);
/// A letter of the code font in a cell, and what is around the words there.
const LETTER: f32 = 7.3;
const AROUND: f32 = 26.0;
/// How many rows tell how wide a column has to be, and how much of a value is drawn.
const MEASURED: usize = 60;
const LONGEST: usize = 240;

type Context<'a> = gpui_kit::Context<'a, TableState<Grid>>;

impl Grid {
    pub fn new(pane: WeakEntity<DatabasePane>) -> Self {
        Self {
            pane,
            rows: Rows::default(),
            table: None,
            changes: Changes::default(),
            editing: None,
            sorted: None,
            is_loading: false,
            widths: Vec::new(),
        }
    }

    /// The same rows with their changes, for another pane.
    pub fn of(self, pane: WeakEntity<DatabasePane>) -> Self {
        Self { pane, editing: None, ..self }
    }

    /// Shows other rows, of the table they are from if that is known. Rows of the same columns keep their widths.
    pub fn show(&mut self, rows: Rows, table: Option<Table>, sorted: Option<Option<(String, bool)>>) {
        let is_alike = self.rows.columns == rows.columns && !self.widths.is_empty();
        (self.rows, self.table, self.sorted) = (rows, table, sorted);
        (self.changes, self.editing) = (Changes::default(), None);
        if !is_alike {
            self.widths = (0..self.rows.columns.len()).map(|at| self.width(at)).collect();
        }
    }

    pub fn add_page(&mut self, page: Rows) {
        self.rows.rows.extend(page.rows);
        self.rows.has_more = page.has_more;
    }

    fn width(&self, at: usize) -> Pixels {
        let column = &self.rows.columns[at];
        let head = column.name.chars().count() + column.kind.chars().count() + 4;
        let letters =
            |cell: &Cell| cell.text().map_or(4, |text| text.lines().next().unwrap_or_default().chars().count());
        let widest = self.rows.rows.iter().take(MEASURED).filter_map(|row| row.get(at)).map(letters).max();
        px((widest.unwrap_or(0).max(head) as f32 * LETTER + AROUND).clamp(WIDTHS.0, WIDTHS.1))
    }

    fn place(&self, row: usize) -> Place {
        row.checked_sub(self.changes.added.len()).map_or(Place::Added(row), Place::Read)
    }

    fn shown(&self, row: usize, column: usize) -> Shown<'_> {
        let written = match self.place(row) {
            Place::Added(at) => match self.changes.added[at].get(&column) {
                Some(value) => value.as_deref(),
                None => return Shown::Given,
            },
            Place::Read(at) => match self.changes.cells.get(&at).and_then(|cells| cells.get(&column)) {
                Some(value) => value.as_deref(),
                None => self.rows.rows[at].get(column).and_then(Cell::text),
            },
        };
        written.map_or(Shown::Null, Shown::Value)
    }

    pub fn value(&self, row: usize, column: usize) -> Option<&str> {
        match self.shown(row, column) {
            Shown::Value(value) => Some(value),
            Shown::Null | Shown::Given => None,
        }
    }

    /// The table's own column that one of the answer is.
    pub fn column_of_table(&self, column: usize) -> Option<&str> {
        self.rows.source.as_ref()?.columns.get(column)?.as_deref()
    }

    /// Whether a value is not seen as it is in a line, of which one that is written into in place would make one.
    pub fn needs_room(&self, row: usize, column: usize) -> bool {
        self.value(row, column).is_some_and(|value| value.contains('\n') || value.len() > LONGEST)
    }

    /// Whether a value can be written into a cell: not where it is computed, or not all of it is here.
    pub fn is_open(&self, row: usize, column: usize) -> bool {
        let is_whole = match self.place(row) {
            Place::Added(_) => true,
            Place::Read(at) => !matches!(self.rows.rows[at].get(column), Some(Cell::Cut { .. }) | None),
        };
        self.table.is_some() && self.column_of_table(column).is_some() && is_whole
    }

    pub fn set(&mut self, row: usize, column: usize, value: Option<String>) {
        if !self.is_open(row, column) {
            return;
        }
        match self.place(row) {
            Place::Added(at) => drop(self.changes.added[at].insert(column, value)),
            Place::Read(at) => {
                let was = self.rows.rows[at].get(column).and_then(Cell::text);
                let cells = self.changes.cells.entry(at).or_default();
                if was == value.as_deref() {
                    cells.remove(&column);
                } else {
                    cells.insert(column, value);
                }
                if cells.is_empty() {
                    self.changes.cells.remove(&at);
                }
            }
        }
    }

    /// Adds a new row before the others, like another one if that is given, but for its key.
    pub fn add(&mut self, like: Option<usize>) {
        let is_key = |name: &str| self.table.iter().flat_map(|it| &it.columns).any(|it| it.name == name && it.is_key);
        let mut added = BTreeMap::new();
        for column in 0..self.rows.columns.len() {
            if let Some(row) = like.filter(|row| self.is_open(*row, column))
                && !self.column_of_table(column).is_some_and(is_key)
            {
                added.insert(column, self.value(row, column).map(str::to_owned));
            }
        }
        self.changes.added.insert(0, added);
    }

    /// Takes a row out, or puts it back.
    pub fn toggle_gone(&mut self, row: usize) {
        match self.place(row) {
            Place::Added(at) => drop(self.changes.added.remove(at)),
            Place::Read(at) if self.table.is_some() => {
                if !self.changes.gone.remove(&at) {
                    self.changes.gone.insert(at);
                }
            }
            Place::Read(_) => {}
        }
    }

    pub fn is_gone(&self, row: usize) -> bool {
        matches!(self.place(row), Place::Read(at) if self.changes.gone.contains(&at))
    }

    pub fn is_changed(&self) -> bool {
        !(self.changes.cells.is_empty() && self.changes.gone.is_empty() && self.changes.added.is_empty())
    }

    /// The SQL that makes the changes, a statement for each row: those that go first, so that new ones may take their
    /// place.
    pub fn statements(&self) -> Vec<String> {
        let Some(table) = &self.table else { return Vec::new() };
        let named = |values: &BTreeMap<usize, Option<String>>| -> Values {
            let named = values.iter().map(|(at, value)| Some((self.column_of_table(*at)?.to_owned(), value.clone())));
            named.flatten().collect()
        };
        let key = |row: usize| -> Values {
            let keys = table.columns.iter().filter(|column| column.is_key).map(|column| column.name.as_str());
            let place = |key: &str| (0..self.rows.columns.len()).find(|at| self.column_of_table(*at) == Some(key));
            let read = |at: usize| self.rows.rows[row][at].text().map(str::to_owned);
            keys.filter_map(|key| Some((key.to_owned(), read(place(key)?)))).collect()
        };
        let gone = self.changes.gone.iter().map(|row| Change::Delete { key: key(*row) });
        let kept = self.changes.cells.iter().filter(|(row, _)| !self.changes.gone.contains(row));
        let changed = kept.map(|(row, cells)| Change::Update { key: key(*row), to: named(cells) });
        let added = self.changes.added.iter().rev().map(|row| Change::Insert { row: named(row) });
        gone.chain(changed).chain(added).map(|change| change.sql(table)).collect()
    }

    /// Lets the user write into a cell, in its place.
    pub fn edit(table: &mut TableState<Self>, row: usize, column: usize, window: &mut Window, cx: &mut Context) {
        let grid = table.delegate_mut();
        if !grid.is_open(row, column) {
            return;
        }
        let value = grid.value(row, column).unwrap_or_default().to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let events = cx.subscribe_in(&input, window, |table, _, event, window, cx| match event {
            InputEvent::PressEnter { .. } => Self::finish(table, true, window, cx),
            InputEvent::Blur => Self::finish(table, false, window, cx),
            _ => {}
        });
        table.delegate_mut().editing = Some(Editing { at: (row, column), input, _events: events });
        cx.notify();
    }

    /// Takes what was written into the cell, and gives the keyboard back to the rows if it was there.
    fn finish(table: &mut TableState<Self>, focus: bool, window: &mut Window, cx: &mut Context) {
        let Some(Editing { at: (row, column), input, .. }) = table.delegate_mut().editing.take() else { return };
        let text = input.read(cx).value().to_string();
        let grid = table.delegate_mut();
        // Whoever only looked into an empty cell has not made it a text.
        if !(text.is_empty() && grid.value(row, column).is_none()) {
            grid.set(row, column, Some(text));
        }
        if focus {
            table.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    fn sort(&self, at: usize, sort: ColumnSort, cx: &mut Context) {
        let falls = match sort {
            ColumnSort::Default => None,
            ColumnSort::Ascending => Some(false),
            ColumnSort::Descending => Some(true),
        };
        let order = falls.map(|falls| (self.rows.columns[at].name.clone(), falls));
        let pane = self.pane.clone();
        // Deferred, since the pane changes the rows that are being sorted here.
        cx.defer(move |cx| drop(pane.update(cx, |pane, cx| pane.sort(order, cx))));
    }

    /// How a click on a column's name sorts the rows: by it, then the other way around, and then as they were.
    fn sort_by_name(table: &TableState<Self>, at: usize, cx: &mut Context) {
        let grid = table.delegate();
        let Some(sorted) = grid.sorted.as_ref().filter(|_| grid.column_of_table(at).is_some()) else { return };
        let falls = sorted.as_ref().filter(|(name, _)| *name == grid.rows.columns[at].name).map(|(_, falls)| *falls);
        let next = match falls {
            None => ColumnSort::Ascending,
            Some(false) => ColumnSort::Descending,
            Some(true) => ColumnSort::Default,
        };
        grid.sort(at, next, cx);
    }

    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Goes on to the next cell or the one before with Tab, and leaves the cell as it was with Escape.
    fn key(table: &mut TableState<Self>, event: &KeyDownEvent, window: &mut Window, cx: &mut Context) {
        let stroke = &event.keystroke;
        match (stroke.key.as_str(), table.delegate().editing.as_ref().map(|editing| editing.at)) {
            ("escape", _) => Self::leave(table, window, cx),
            ("tab", Some((row, column))) => {
                Self::finish(table, true, window, cx);
                let grid = table.delegate();
                let columns = 0..grid.rows.columns.len();
                let next = if stroke.modifiers.shift {
                    columns.rev().find(|at| *at < column && grid.is_open(row, *at))
                } else {
                    columns.into_iter().find(|at| *at > column && grid.is_open(row, *at))
                };
                if let Some(next) = next {
                    table.set_selected_cell(row, next, cx);
                    table.scroll_to_col(next, cx);
                    if !table.delegate().needs_room(row, next) {
                        Self::edit(table, row, next, window, cx);
                    }
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn leave(table: &mut TableState<Self>, window: &mut Window, cx: &mut Context) {
        table.delegate_mut().editing = None;
        table.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    pub fn row_as_json(&self, row: usize) -> String {
        let kinds = self.rows.columns.iter().map(|column| column.kind.as_str());
        let value = |(at, kind): (usize, &str)| match self.value(row, at) {
            None => serde_json::Value::Null,
            Some(text) if matches!(kind, "json" | "jsonb") => {
                serde_json::from_str(text).unwrap_or_else(|_| text.into())
            }
            Some(text) if is_of_numbers(kind) || matches!(kind, "bool" | "boolean") => {
                serde_json::from_str(text).unwrap_or_else(|_| text.into())
            }
            Some(text) => text.into(),
        };
        let names = self.rows.columns.iter().map(|column| column.name.clone());
        let row: serde_json::Map<_, _> = names.zip(kinds.enumerate().map(value)).collect();
        serde_json::to_string_pretty(&row).unwrap_or_default()
    }

    /// All rows that were read, as a table for other programs.
    pub fn as_csv(&self) -> String {
        let field = |text: &str| {
            let is_plain = !text.contains(['"', ',', '\n', '\r']);
            if is_plain { text.to_owned() } else { format!("\"{}\"", text.replace('"', "\"\"")) }
        };
        let line = |fields: Vec<String>| fields.join(",") + "\n";
        let head = line(self.rows.columns.iter().map(|column| field(&column.name)).collect());
        let rows =
            self.rows.rows.iter().map(|row| line(row.iter().map(|it| field(it.text().unwrap_or_default())).collect()));
        head + &rows.collect::<String>()
    }
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize {
        self.rows.columns.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.changes.added.len() + self.rows.rows.len()
    }

    fn column(&self, at: usize, _: &App) -> Column {
        let of = &self.rows.columns[at];
        let width = self.widths.get(at).copied().unwrap_or(px(WIDTHS.0));
        let column =
            Column::new(at.to_string(), of.name.clone()).width(width).min_width(px(40.0)).max_width(px(1200.0)).p_0();
        let column = if is_of_numbers(&of.kind) { column.text_right() } else { column };
        match &self.sorted {
            Some(Some((name, falls))) if *name == of.name => {
                column.sort(if *falls { ColumnSort::Descending } else { ColumnSort::Ascending })
            }
            Some(_) if self.column_of_table(at).is_some() => column.sortable(),
            _ => column,
        }
    }

    fn perform_sort(&mut self, at: usize, sort: ColumnSort, _: &mut Window, cx: &mut Context) {
        self.sort(at, sort, cx);
    }

    fn render_th(&mut self, at: usize, _: &mut Window, cx: &mut Context) -> impl IntoElement {
        let column = &self.rows.columns[at];
        let own = self.column_of_table(at);
        let own = own.and_then(|name| self.table.as_ref()?.columns.iter().find(|column| column.name == name));
        let ink = cx.tones().ink;
        h_flex()
            .id(("column", at))
            .w_full()
            .px(BESIDE)
            .min_w_0()
            .gap(px(5.0))
            .on_click(cx.listener(move |table, _, _, cx| Self::sort_by_name(table, at, cx)))
            .children(
                own.filter(|own| own.is_key)
                    .map(|_| Icon::new(IconName::KeyRound).size(px(11.0)).text_color(ink.faint)),
            )
            .child(div().flex_none().text_color(ink.text).child(column.name.clone()))
            .child(div().min_w_0().truncate().text_size(px(11.0)).text_color(ink.faint).child(column.kind.clone()))
    }

    fn render_tr(&mut self, row: usize, _: &mut Window, cx: &mut Context) -> Stateful<Div> {
        let tones = *cx.tones();
        let place = self.place(row);
        div()
            .id(("row", row))
            .when(matches!(place, Place::Added(_)), |it| it.bg(tones.done.light.opacity(0.10)))
            .when(self.is_gone(row), |it| it.bg(tones.failed.light.opacity(0.12)).opacity(0.7).line_through())
    }

    fn render_td(&mut self, row: usize, at: usize, _: &mut Window, cx: &mut Context) -> impl IntoElement {
        let font = cx.global::<Config>().window.font.clone();
        if let Some(editing) = self.editing.as_ref().filter(|editing| editing.at == (row, at)) {
            let input = Input::new(&editing.input)
                .text_color(cx.tones().ink.text)
                .small()
                .appearance(false)
                .bordered(false)
                .px_0();
            let input = input.font_family(font).text_size(LETTERS);
            let cell = div().size_full().px(BESIDE).key_context(CELL).on_key_down(cx.listener(Self::key));
            return cell.child(input).into_any_element();
        }
        let tones = *cx.tones();
        let is_written = match self.place(row) {
            Place::Added(added) => self.changes.added[added].contains_key(&at),
            Place::Read(read) => self.changes.cells.get(&read).is_some_and(|cells| cells.contains_key(&at)),
        };
        let words = div().w_full().truncate().font_family(font).text_size(LETTERS);
        let words = words.when(is_written, |words| words.text_color(tones.works.ink));
        let words = match self.shown(row, at) {
            Shown::Value(text) => words.child(first_line(text, LONGEST)),
            Shown::Null => words.text_color(tones.ink.faint).child("null"),
            Shown::Given => words.text_color(tones.ink.faint).child("default"),
        };
        let cell = h_flex().id(("cell", at)).size_full().px(BESIDE).child(words);
        let (pane, grid) = (self.pane.clone(), cx.entity());
        // The kit has a menu only for rows, and keeps what happens in a cell from whatever is around the table.
        cell.context_menu(move |menu, _, cx| match pane.upgrade() {
            Some(pane) => menu::of_cell(&pane, &grid, (row, at), menu, cx),
            None => menu,
        })
        .into_any_element()
    }

    fn cell_text(&self, row: usize, at: usize, _: &App) -> String {
        self.value(row, at).unwrap_or_default().to_owned()
    }

    fn has_more(&self, _: &App) -> bool {
        self.rows.has_more
    }

    fn load_more(&mut self, _: &mut Window, cx: &mut Context) {
        let pane = self.pane.clone();
        cx.defer(move |cx| drop(pane.update(cx, |pane, cx| pane.more(cx))));
    }

    fn render_empty(&mut self, _: &mut Window, cx: &mut Context) -> impl IntoElement {
        nothing(if self.is_loading { "" } else { "No rows" }, cx)
    }

    fn fit_column(&mut self, at: usize, _: &mut Window, _: &mut Context) -> Option<Pixels> {
        Some(self.width(at))
    }
}

#[cfg(test)]
mod tests {
    use casterm_proto::database::{Cell, Column, RowColumn, Rows, Source, Table};
    use gpui_kit::WeakEntity;

    use super::Grid;

    fn grid() -> Grid {
        let column = |name: &str, is_key: bool| Column {
            name: name.into(),
            kind: if is_key { "integer".into() } else { "text".into() },
            is_nullable: !is_key,
            is_key,
            is_given: is_key,
            refers_to: None,
        };
        let table = Table {
            schema: "public".into(),
            name: "users".into(),
            is_view: false,
            columns: vec![column("id", true), column("name", false)],
        };
        let shown = |name: &str| RowColumn { name: name.into(), kind: String::new() };
        let row = |id: &str, name: Cell| vec![Cell::Text(id.into()), name, Cell::Text("x".into())];
        let rows = Rows {
            columns: vec![shown("id"), shown("who"), shown("sum")],
            rows: vec![
                row("1", Cell::Text("Ana".into())),
                row("2", Cell::Null(())),
                row("3", Cell::Cut { start: "a".into(), length: 9 }),
            ],
            source: Some(Source {
                schema: "public".into(),
                table: "users".into(),
                columns: vec![Some("id".into()), Some("name".into()), None],
            }),
            ..Rows::default()
        };
        let mut grid = Grid::new(WeakEntity::new_invalid());
        grid.show(rows, Some(table), None);
        grid
    }

    #[test]
    fn changes_become_a_statement_for_each_row() {
        let mut grid = grid();
        grid.set(0, 1, Some("Eva".into()));
        grid.set(1, 0, Some("5".into()));
        // The key says which row it was, whatever it becomes.
        assert_eq!(
            grid.statements(),
            ["UPDATE public.users SET name = 'Eva' WHERE id = 1", "UPDATE public.users SET id = 5 WHERE id = 2"]
        );
        grid.toggle_gone(1);
        grid.add(Some(0));
        // It stands before the others, so they are one further down.
        grid.set(1, 1, Some("Ana".into()));
        grid.set(0, 0, None);
        assert_eq!(
            grid.statements(),
            ["DELETE FROM public.users WHERE id = 2", "INSERT INTO public.users (id, name) VALUES (NULL, 'Eva')"]
        );
        grid.toggle_gone(0);
        grid.toggle_gone(1);
        grid.set(1, 0, Some("2".into()));
        assert!(!grid.is_changed(), "{:?}", grid.statements());
    }

    #[test]
    fn what_is_computed_or_not_whole_stays_as_it_is() {
        let mut grid = grid();
        grid.set(0, 2, Some("y".into()));
        grid.set(2, 1, Some("y".into()));
        assert!(!grid.is_changed());
        // What is written back is no change.
        grid.set(1, 1, None);
        grid.set(0, 1, Some("b".into()));
        grid.set(0, 1, Some("Ana".into()));
        assert!(!grid.is_changed());
        grid.table = None;
        grid.set(0, 1, Some("b".into()));
        grid.toggle_gone(0);
        assert!(!grid.is_changed());
    }

    #[test]
    fn rows_are_copied_for_other_programs() {
        let mut grid = grid();
        grid.set(0, 1, Some("say \"hi\", Eva".into()));
        assert!(grid.row_as_json(0).contains(r#""who": "say \"hi\", Eva""#));
        assert_eq!(grid.as_csv().lines().next(), Some("id,who,sum"));
        assert_eq!(grid.as_csv().lines().nth(2), Some("2,,x"));
    }
}
