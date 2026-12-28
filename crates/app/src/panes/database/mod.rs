//! The databases of a project: their tables, rows to look through and change, the user's own SQL, and what agents ask.
//!
//! The daemon holds the sessions with them, and what a database is reached with never comes here.

mod asked;
mod console;
mod grid;
mod look;
mod menu;
mod tree;
mod value;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use casterm_data::{sql, written};
use casterm_proto::database::{Database, Rows, Table};
use casterm_proto::request::Data;
use casterm_proto::{Event, PaneContent, PaneId, Request, paths};
use gpui_kit::component::input::{Copy, InputEvent, InputState};
use gpui_kit::component::table::{TableEvent, TableState};
use gpui_kit::*;
use serde::de::DeserializeOwned;
use serde_json::Value;

use self::console::Console;
use self::grid::Grid;
use self::value::Whole;
use crate::window::commands::RunStatement;
use crate::window::hub::{Hub, HubEvent, ask, ask_for_text, fail, request, tell};
use crate::window::island::{Note, ask_which};

pub struct DatabasePane {
    pane: PaneId,
    root: PathBuf,
    /// The databases there are, once they are looked for.
    databases: Option<Vec<Database>>,
    /// The one that shows, by its name.
    on: Option<String>,
    tables: Rc<Vec<Table>>,
    /// Why there are none to show.
    trouble: Option<SharedString>,
    view: View,
    grid: Entity<TableState<Grid>>,
    /// The statement whose rows the grid has, and why there are none where it failed.
    shown: Option<String>,
    failed: Option<SharedString>,
    /// The value that shows with room for all of it.
    whole: Option<Whole>,
    condition: Entity<InputState>,
    order: Option<(String, bool)>,
    find: Entity<InputState>,
    /// The rows of the list, as it was last drawn, and the tables whose columns show in it.
    list: Vec<tree::Row>,
    opened: HashSet<(String, String)>,
    console: Option<Console>,
    /// Since when a statement runs.
    runs: Option<Instant>,
    is_applying: bool,
    /// Since when each question of an agent can have been read.
    seen: HashMap<u64, Instant>,
    /// Whether there is no room for the list beside the rows, and whether it shows in their place.
    is_narrow: bool,
    shows_list: bool,
    focus: FocusHandle,
    _load: Task<()>,
    _run: Task<()>,
    _apply: Task<()>,
    _subscriptions: [Subscription; 8],
}

#[derive(Clone, PartialEq)]
enum View {
    Nothing,
    /// The rows of a table, by its schema and its name.
    Table(String, String),
    Console,
    /// What an agent asked, by its number.
    Asked(u64),
}

/// How often the time a statement takes is drawn.
const TICKS: Duration = Duration::from_millis(100);

/// Rows with changes that the database has not heard of, for the pane's next view.
pub struct Left {
    view: View,
    shown: Option<String>,
    condition: String,
    order: Option<(String, bool)>,
    grid: Grid,
}

fn read<T: DeserializeOwned>(answer: Result<Value, String>) -> Result<T, String> {
    answer.and_then(|value| serde_json::from_value(value).map_err(|error| error.to_string()))
}

impl DatabasePane {
    pub fn new(
        pane: PaneId,
        root: PathBuf,
        content: &PaneContent,
        left: Option<Left>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (on, table) =
            if let PaneContent::Database { on, table } = content { (on.clone(), table.clone()) } else { (None, None) };
        let (this, focus) = (cx.weak_entity(), cx.focus_handle());
        let grid = cx.new(|cx| {
            let grid = TableState::new(Grid::new(this), window, cx).cell_selectable(true).row_header(false);
            grid.col_movable(false).col_selectable(false).loop_selection(false)
        });
        let condition = cx.new(|cx| InputState::new(window, cx).placeholder("Only rows where …"));
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find a table"));
        let subscriptions = [
            cx.subscribe_in(&Hub::of(cx), window, |this, _, event: &HubEvent, _, cx| match event {
                HubEvent::Daemon(Event::Asked(asked)) => this.follow_agents(asked, cx),
                HubEvent::Connected => this.load(cx),
                _ => {}
            }),
            cx.subscribe_in(&condition, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.read_table(cx);
                }
            }),
            cx.subscribe_in(&find, window, |this, _, event, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => this.open_first(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&grid, window, |this, _, event, window, cx| {
                if let TableEvent::DoubleClickedCell(row, column) = event {
                    this.edit(*row, *column, window, cx);
                }
            }),
            // What the rows are changed to shows as SQL below them.
            cx.observe(&grid, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, Self::pass_focus),
            // What was typed last may still wait to be saved.
            cx.on_release(|this, cx| this.save_console(cx)),
            cx.on_app_quit(|this, cx| {
                this.save_console(cx);
                async {}
            }),
        ];
        let mut pane = Self {
            pane,
            root,
            databases: None,
            on,
            tables: Rc::default(),
            trouble: None,
            view: table.map_or(View::Nothing, |(schema, name)| View::Table(schema, name)),
            grid,
            shown: None,
            failed: None,
            whole: None,
            condition,
            order: None,
            find,
            list: Vec::new(),
            opened: HashSet::new(),
            console: None,
            runs: None,
            is_applying: false,
            seen: HashMap::new(),
            is_narrow: false,
            shows_list: true,
            focus,
            _load: Task::ready(()),
            _run: Task::ready(()),
            _apply: Task::ready(()),
            _subscriptions: subscriptions,
        };
        if let Some(left) = left {
            pane.take_over(left, window, cx);
        }
        pane.load(cx);
        let asked = Hub::of(cx).read(cx).queries.clone();
        pane.follow_agents(&asked, cx);
        pane
    }

    fn take_over(&mut self, left: Left, window: &mut Window, cx: &mut Context<Self>) {
        let Left { view, shown, condition, order, grid } = left;
        if view == View::Console {
            self.show_console(window, cx);
        }
        (self.view, self.shown, self.order) = (view, shown, order);
        self.condition.update(cx, |input, cx| input.set_value(condition, window, cx));
        let this = cx.weak_entity();
        self.grid.update(cx, |table, cx| {
            *table.delegate_mut() = grid.of(this);
            table.refresh(cx);
        });
    }

    /// How many rows the user has changed here and not in the database.
    pub fn unapplied(&self, cx: &App) -> usize {
        self.grid.read(cx).delegate().statements().len()
    }

    /// Gives up the changes that are not applied, with the rows they are to.
    pub fn leave(&mut self, cx: &mut Context<Self>) -> Option<Left> {
        self.save_console(cx);
        if self.unapplied(cx) == 0 {
            return None;
        }
        let nothing = Grid::new(cx.weak_entity());
        let grid = self.grid.update(cx, |table, _| std::mem::replace(table.delegate_mut(), nothing));
        let condition = self.condition.read(cx).value().to_string();
        Some(Left { view: self.view.clone(), shown: self.shown.clone(), condition, order: self.order.clone(), grid })
    }

    /// Puts the keyboard where the user can use it.
    fn pass_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.view, &self.console) {
            (View::Console, Some(console)) => console.editor.update(cx, |editor, cx| editor.focus(window, cx)),
            (View::Table(..), _) => self.grid.read(cx).focus_handle(cx).focus(window, cx),
            _ => self.find.update(cx, |find, cx| find.focus(window, cx)),
        }
    }

    fn ask<T: DeserializeOwned>(
        &self,
        action: Data,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<T, String>> + use<T> {
        let asked = ask(Request::Data { root: self.root.clone(), on: self.on.clone(), action }, cx);
        async move { read(asked.await) }
    }

    /// Looks which databases there are, and what is in the one that shows.
    fn load(&mut self, cx: &mut Context<Self>) {
        let asked = self.ask::<Vec<Database>>(Data::List, cx);
        self._load = cx.spawn(async move |this, cx| {
            let databases = asked.await;
            let _ = this.update(cx, |this, cx| {
                let databases = databases.unwrap_or_else(|error| {
                    this.trouble = Some(error.into());
                    Vec::new()
                });
                // A file that was opened goes by the name it has here, and is one of them from now on if it was not.
                if let Some(file) = this.on.clone().filter(|on| on.starts_with('/')) {
                    let short = paths::short(Path::new(&file));
                    match databases.iter().find(|it| it.address == short) {
                        Some(known) => this.on = Some(known.name.clone()),
                        None => return this.change_databases(Data::Add { address: file }, cx),
                    }
                }
                let is_there = |on: &String| databases.iter().any(|it| it.name == *on);
                if !this.on.as_ref().is_some_and(is_there) {
                    this.on = databases.first().map(|first| first.name.clone());
                }
                let is_any = !databases.is_empty();
                this.databases = Some(databases);
                if is_any {
                    this.load_tables(false, cx);
                    this.tell_shown(cx);
                }
                cx.notify();
            });
        });
    }

    fn load_tables(&mut self, again: bool, cx: &mut Context<Self>) {
        let asked = self.ask::<Vec<Table>>(Data::Tables { again }, cx);
        self._load = cx.spawn(async move |this, cx| {
            let tables = asked.await;
            let _ = this.update(cx, |this, cx| {
                match tables {
                    Ok(tables) => (this.tables, this.trouble) = (Rc::new(tables), None),
                    Err(error) => (this.tables, this.trouble) = (Rc::default(), Some(error.into())),
                }
                if let Some(console) = &this.console {
                    console.knows.replace(this.tables.clone());
                }
                if this.trouble.is_none() && matches!(this.view, View::Table(..)) && (again || this.shown.is_none()) {
                    this.read_table(cx);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Brings the pane to another database that is opened in it, such as a file.
    pub fn taken_to(&mut self, content: &PaneContent, window: &mut Window, cx: &mut Context<Self>) {
        if let PaneContent::Database { on: Some(on), .. } = content
            && Some(on) != self.on.as_ref()
        {
            self.go_on(on.clone(), window, cx);
        }
    }

    /// Tells the daemon what shows, for the tab's name and for when Casterm is opened again.
    fn tell_shown(&self, cx: &mut Context<Self>) {
        let table =
            if let View::Table(schema, name) = &self.view { Some((schema.clone(), name.clone())) } else { None };
        let title =
            table.as_ref().map(|(_, name)| name.clone()).or(self.on.clone()).unwrap_or_else(|| "Databases".into());
        let content = PaneContent::Database { on: self.on.clone(), table };
        request(Request::Shows { pane: self.pane, content, title }, cx);
    }

    fn database(&self) -> Option<&Database> {
        self.databases.as_ref()?.iter().find(|database| Some(&database.name) == self.on.as_ref())
    }

    /// Goes on to something else, once the user has let go of changes that are not applied.
    fn once_free(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let count = self.unapplied(cx);
        if count == 0 {
            return then(self, window, cx);
        }
        let answer = ask_which(drops(count), ONLY_HERE, &DROP, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            let _ = match answer.await {
                Some(_) => this.update_in(cx, then),
                // It may be the daemon that wanted something else here.
                None => this.update_in(cx, |this, _, cx| this.tell_shown(cx)),
            };
        })
        .detach();
    }

    fn go_on(&mut self, on: String, window: &mut Window, cx: &mut Context<Self>) {
        self.once_free(window, cx, move |this, _, cx| {
            this.save_console(cx);
            (this.on, this.console) = (Some(on), None);
            (this.view, this.shown, this.failed) = (View::Nothing, None, None);
            (this.tables, this.shows_list) = (Rc::default(), true);
            this.clear_grid(cx);
            this.load(cx);
        });
    }

    fn clear_grid(&mut self, cx: &mut Context<Self>) {
        self.whole = None;
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().show(Rows::default(), None, None);
            grid.clear_selection(cx);
            grid.refresh(cx);
        });
    }

    fn table(&self, schema: &str, name: &str) -> Option<&Table> {
        self.tables.iter().find(|table| table.schema == schema && table.name == name)
    }

    fn show_table(
        &mut self,
        schema: String,
        name: String,
        condition: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.once_free(window, cx, move |this, window, cx| {
            this.condition.update(cx, |input, cx| input.set_value(condition, window, cx));
            (this.view, this.order, this.shows_list) = (View::Table(schema, name), None, false);
            this.clear_grid(cx);
            this.read_table(cx);
            this.tell_shown(cx);
            this.focus_grid(window, cx);
        });
    }

    fn focus_grid(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.grid.read(cx).focus_handle(cx).focus(window, cx);
    }

    fn open_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let first = self.found(cx).first().map(|table| (table.schema.clone(), table.name.clone()));
        if let Some((schema, name)) = first {
            self.show_table(schema, name, String::new(), window, cx);
        }
    }

    /// Reads the rows of the table that shows from the first one on.
    fn read_table(&mut self, cx: &mut Context<Self>) {
        let View::Table(schema, name) = &self.view else { return };
        let Some(table) = self.table(schema, name) else {
            self.failed = Some(format!("There is no {name} any more").into());
            return cx.notify();
        };
        let condition = self.condition.read(cx).value().to_string();
        let order = self.order.as_ref().map(|(column, falls)| (column.as_str(), *falls));
        self.run(vec![written::rows_of(table, &condition, order)], cx);
    }

    pub fn sort(&mut self, order: Option<(String, bool)>, cx: &mut Context<Self>) {
        self.order = order;
        self.read_table(cx);
    }

    /// Runs statements one after the other and shows what the last one gives, or what went wrong first.
    fn run(&mut self, statements: Vec<String>, cx: &mut Context<Self>) {
        let Some(last) = statements.last().cloned() else { return };
        let changes_tables = statements.iter().any(|it| matches!(sql::verb(it).as_str(), "CREATE" | "ALTER" | "DROP"));
        (self.runs, self.failed) = (Some(Instant::now()), None);
        self.tick(cx);
        let (root, on) = (self.root.clone(), self.on.clone());
        self._run = cx.spawn(async move |this, cx| {
            let mut rows = Ok(Rows::default());
            for sql in statements {
                let action = Data::Run { sql, from: 0 };
                let asked = cx.update(|cx| ask(Request::Data { root: root.clone(), on: on.clone(), action }, cx));
                rows = read::<Rows>(asked.await);
                if rows.is_err() {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.runs = None;
                match rows {
                    Ok(rows) => this.show_rows(last, rows, cx),
                    Err(error) => {
                        this.failed = Some(error.into());
                        this.clear_grid(cx);
                    }
                }
                if changes_tables {
                    this.load_tables(false, cx);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Draws the time that passes while something runs.
    fn tick(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut runs = true;
            while runs {
                cx.background_executor().timer(TICKS).await;
                runs = this
                    .update(cx, |this, cx| {
                        cx.notify();
                        this.runs.is_some()
                    })
                    .unwrap_or(false);
            }
        })
        .detach();
    }

    fn show_rows(&mut self, statement: String, rows: Rows, cx: &mut Context<Self>) {
        self.whole = None;
        let source = rows.source.as_ref().and_then(|it| self.table(&it.schema, &it.table));
        let table = source.filter(|table| !table.is_view).cloned();
        let sorted = matches!(self.view, View::Table(..)).then(|| self.order.clone());
        self.shown = Some(statement);
        self.grid.update(cx, |grid, cx| {
            let chosen = grid.selected_cell();
            grid.delegate_mut().show(rows, table, sorted);
            grid.refresh(cx);
            let (rows, columns) = (grid.delegate().rows.rows.len(), grid.delegate().rows.columns.len());
            match chosen.filter(|(row, column)| *row < rows && *column < columns) {
                Some((row, column)) => grid.set_selected_cell(row, column, cx),
                None if rows > 0 => grid.set_selected_cell(0, 0, cx),
                None => grid.clear_selection(cx),
            }
        });
    }

    /// Reads the next page of rows, as the user comes to the end of those there are.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx).delegate();
        let (Some(sql), true) = (self.shown.clone(), grid.rows.has_more && !grid.is_loading && self.runs.is_none())
        else {
            return;
        };
        let from = grid.rows.rows.len() as u64;
        self.grid.update(cx, |grid, _| grid.delegate_mut().is_loading = true);
        let asked = self.ask::<Rows>(Data::Run { sql: sql.clone(), from }, cx);
        cx.spawn(async move |this, cx| {
            let page = asked.await;
            let _ = this.update(cx, |this, cx| {
                let is_same = this.shown.as_ref() == Some(&sql);
                this.grid.update(cx, |grid, cx| {
                    let of_grid = grid.delegate_mut();
                    of_grid.is_loading = false;
                    match page {
                        Ok(page) if is_same && of_grid.rows.rows.len() as u64 == from => of_grid.add_page(page),
                        Ok(_) => {}
                        Err(error) => {
                            of_grid.rows.has_more = false;
                            fail(error, cx);
                        }
                    }
                    cx.notify();
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let stopped = self.ask::<Value>(Data::Stop, cx);
        cx.spawn(async move |_, cx| {
            if let Err(error) = stopped.await {
                cx.update(|cx| fail(error, cx));
            }
        })
        .detach();
    }

    /// Makes the changes the user has seen as SQL, and reads the rows again.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let statements = self.grid.read(cx).delegate().statements();
        if statements.is_empty() || self.is_applying {
            return;
        }
        self.is_applying = true;
        let count = statements.len();
        let asked = self.ask::<Value>(Data::Apply { statements }, cx);
        self._apply = cx.spawn(async move |this, cx| {
            let applied = asked.await;
            let _ = this.update(cx, |this, cx| {
                this.is_applying = false;
                match applied {
                    Ok(_) => {
                        tell(Note::done(format!("Changed {}", rows_of(count))), cx);
                        if let Some(statement) = this.shown.clone() {
                            this.run(vec![statement], cx);
                        }
                    }
                    Err(error) => fail(error, cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.grid.update(cx, |grid, cx| {
            grid.delegate_mut().changes = Default::default();
            grid.refresh(cx);
        });
        cx.notify();
    }

    fn show_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(on) = self.on.clone() else { return };
        self.once_free(window, cx, move |this, window, cx| {
            if this.console.as_ref().is_none_or(|console| console.on != on) {
                let console = Console::new(&on, &this.root, window, cx);
                console.knows.replace(this.tables.clone());
                this.console = Some(console);
            }
            if this.view != View::Console {
                (this.view, this.shown, this.failed) = (View::Console, None, None);
                this.clear_grid(cx);
            }
            this.shows_list = false;
            this.tell_shown(cx);
            this.pass_focus(window, cx);
            cx.notify();
        });
    }

    /// Runs what the user means in the console, and asks first where that would empty a table or more.
    fn run_console(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(console) = &self.console else { return };
        let statements = console.meant(cx);
        let Some((statement, what)) = statements.iter().find_map(|it| Some((it, sql::sweeps(it)?))) else {
            return self.once_free(window, cx, move |this, _, cx| this.run(statements, cx));
        };
        let question = format!("This {what}. Run it on {}?", self.on.as_deref().unwrap_or_default());
        let answer = ask_which(question, first_lines(statement, 3), &["Run it"], window, cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.is_some() {
                let _ = this.update(cx, |this, cx| this.run(statements, cx));
            }
        })
        .detach();
    }

    /// Does what ⌘↩ is for here: runs the statement, or applies the changes that show as SQL.
    fn go(&mut self, _: &RunStatement, window: &mut Window, cx: &mut Context<Self>) {
        if self.whole.is_some() {
            self.take_whole(window, cx);
        } else if self.grid.read(cx).delegate().is_changed() {
            self.apply(cx);
        } else if self.view == View::Console {
            self.run_console(window, cx);
        } else {
            self.read_table(cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let grid = self.grid.read(cx);
        if let Some((row, column)) = grid.selected_cell() {
            let value = grid.delegate().value(row, column).unwrap_or_default().to_owned();
            cx.write_to_clipboard(ClipboardItem::new_string(value));
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        // While a cell is written into, its keys are its own.
        let grid = self.grid.read(cx);
        let Some((row, column)) = grid.selected_cell().filter(|_| !grid.delegate().is_editing()) else { return };
        match (stroke.key.as_str(), stroke.modifiers.platform) {
            ("enter", false) => self.edit(row, column, window, cx),
            ("space", false) => self.show_whole(row, column, window, cx),
            ("backspace" | "delete", true) => self.grid.update(cx, |grid, cx| {
                grid.delegate_mut().toggle_gone(row);
                cx.notify();
            }),
            ("backspace" | "delete", false) => self.grid.update(cx, |grid, cx| {
                grid.delegate_mut().set(row, column, None);
                cx.notify();
            }),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn add_database(cx: &mut Context<Self>) {
        let this = cx.entity();
        let title = "Its address, such as postgres://me:password@example.com/shop, or a SQLite file";
        ask_for_text(title, "", cx, move |address, _, cx| {
            if !address.is_empty() {
                this.update(cx, |this, cx| this.change_databases(Data::Add { address }, cx));
            }
        });
    }

    /// Adds a database or forgets one, and shows the one that was added.
    fn change_databases(&mut self, action: Data, cx: &mut Context<Self>) {
        let changed = self.ask::<Option<String>>(action, cx);
        cx.spawn(async move |this, cx| {
            let changed = changed.await;
            let _ = this.update(cx, |this, cx| match changed {
                Ok(added) => {
                    (this.on, this.console) = (added, None);
                    (this.view, this.shown, this.trouble) = (View::Nothing, None, None);
                    this.clear_grid(cx);
                    this.load(cx);
                }
                Err(error) => fail(error, cx),
            });
        })
        .detach();
    }
}

/// What is asked before changes are lost that the database has not heard of, why, and the way to agree.
pub fn drops(rows: usize) -> String {
    format!("Drop your changes to {}?", rows_of(rows))
}
pub const ONLY_HERE: &str = "They are only here, and not in the database.";
pub const DROP: [&str; 1] = ["Drop them"];

/// How many rows, in words.
fn rows_of(count: usize) -> String {
    if count == 1 { "1 row".into() } else { format!("{count} rows") }
}

/// The first line of a text, and whether that is not all.
fn first_line(text: &str, most: usize) -> SharedString {
    let line = text.lines().next().unwrap_or_default();
    let end = line.char_indices().nth(most).map_or(line.len(), |(end, _)| end);
    let is_whole = end == line.len() && line.len() == text.trim_end().len();
    if is_whole { line.to_owned().into() } else { format!("{} …", &line[..end]).into() }
}

fn first_lines(text: &str, most: usize) -> String {
    let lines: Vec<&str> = text.lines().take(most).collect();
    let cut = if text.lines().nth(most).is_some() { "\n…" } else { "" };
    lines.join("\n") + cut
}

impl Focusable for DatabasePane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
