//! How the database pane looks: its bar, the rows, and the changes to them as SQL.

use casterm_proto::request::Data;
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::resizable::{resizable_panel, v_resizable};
use gpui_kit::component::table::DataTable;
use gpui_kit::component::{FocusableExt, Sizable, button::*, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::console::Console;
use super::grid::Grid;
use super::{DatabasePane, View, rows_of};
use crate::ui::{Pill, bar, code, icon_button, in_well, nothing, pill};
use crate::window::commands::{DATABASE, RunStatement, chord_of};
use crate::window::config::Config;
use crate::window::hub::Hub;
use crate::window::theme::ActiveTones;

/// In less than this there is no room for the list beside the rows.
const NARROW: Pixels = px(640.0);

impl DatabasePane {
    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ink = cx.tones().ink;
        let shown = self.database();
        let (name, address) = shown.map(|it| (it.name.clone(), it.address.clone())).unwrap_or_default();
        let from = shown.map(|it| it.from.join(", ")).filter(|from| !from.is_empty());
        let words = from.map_or(address.clone(), |from| format!("{address}, from {from}"));
        let (this, databases, on) = (cx.entity(), self.databases.clone().unwrap_or_default(), self.on.clone());
        let choose = Button::new("databases").ghost().small().dropdown_caret(true).label(name);
        let choose = choose.dropdown_menu(move |mut menu, _, _| {
            for database in &databases {
                let (this, name) = (this.clone(), database.name.clone());
                let is_shown = Some(&name) == on.as_ref();
                let item = PopupMenuItem::new(format!("{}   {}", database.name, database.address)).checked(is_shown);
                menu = menu.item(item.on_click(move |_, window, cx| {
                    this.update(cx, |this, cx| this.go_on(name.clone(), window, cx));
                }));
            }
            let (add, open, forget) = (this.clone(), this.clone(), this.clone());
            menu = menu.separator().item(PopupMenuItem::new("Add a database…").on_click(move |_, _, cx| {
                add.update(cx, |_, cx| Self::add_database(cx));
            }));
            let Some(database) = databases.iter().find(|it| Some(&it.name) == on.as_ref()) else { return menu };
            let is_open = database.is_open_to_agents;
            menu = menu.item(
                PopupMenuItem::new("Agents may change it without asking")
                    .checked(is_open)
                    .on_click(move |_, _, cx| open.update(cx, |this, cx| this.open_to_agents(!is_open, cx))),
            );
            if database.from.is_empty() {
                menu = menu.item(PopupMenuItem::new("Forget this one").on_click(move |_, _, cx| {
                    forget.update(cx, |this, cx| this.change_databases(Data::Forget, cx));
                }));
            }
            menu
        });
        let back = (self.is_narrow && !self.shows_list).then(|| {
            icon_button("back", IconName::ArrowLeft, "The tables").on_click(cx.listener(|this, _, _, cx| {
                this.shows_list = true;
                cx.notify();
            }))
        });
        bar()
            .children(back)
            .child(choose)
            .child(div().flex_1().min_w_0().truncate().text_color(ink.faint).child(words))
            .child(
                icon_button("again", IconName::RefreshCw, "Read everything again")
                    .on_click(cx.listener(|this, _, _, cx| this.load_tables(true, cx))),
            )
    }

    pub fn render_sql(&self, sql: String, cx: &App) -> Div {
        div()
            .font_family(cx.global::<Config>().window.font.clone())
            .text_size(px(12.5))
            .text_color(cx.tones().ink.soft)
            .whitespace_normal()
            .child(sql)
    }

    /// The rows, or why there are none.
    pub fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(why) = &self.failed {
            let ink = cx.tones().failed.ink;
            let words = div().id("why").size_full().overflow_y_scroll().p(px(14.0)).text_color(ink).child(why.clone());
            return words.into_any_element();
        }
        let grid = self.grid.read(cx).delegate();
        if grid.rows.columns.is_empty() {
            let words = match (self.shown.is_some(), grid.rows.count) {
                (true, Some(count)) => format!("Done, {}", rows_of(count as usize)),
                (true, None) => "Done".into(),
                (false, _) => String::new(),
            };
            return nothing(words, cx).into_any_element();
        }
        div()
            .size_full()
            .on_key_down(cx.listener(Self::key))
            // The chosen cell says well enough where the keyboard is.
            .child(DataTable::new(&self.grid).small().bordered(false).focus_ring(false))
            .into_any_element()
    }

    /// What there is to say of the rows: how many, how long they took, and how to end what still runs.
    fn render_facts(&self, cx: &mut Context<Self>) -> Div {
        let facts = h_flex().flex_none().gap(px(6.0)).text_size(px(12.0)).text_color(cx.tones().ink.faint);
        if let Some(since) = self.runs {
            let seconds = since.elapsed().as_secs_f32();
            let stop = icon_button("stop", IconName::Square, "Stop it").size(px(22.0));
            // What is quick needs no clock.
            return facts.when(seconds > 0.3, |facts| {
                facts.child(format!("{seconds:.1} s")).child(stop.on_click(cx.listener(|this, _, _, cx| this.stop(cx))))
            });
        }
        let rows = &self.grid.read(cx).delegate().rows;
        if rows.columns.is_empty() {
            return facts;
        }
        let count = rows.rows.len();
        let words = match (rows.has_more, rows.count) {
            (true, _) => format!("the first {count}"),
            (false, Some(all)) => format!("{count} of {all}"),
            (false, None) => rows_of(count),
        };
        facts.child(format!("{words} · {} ms", rows.millis))
    }

    /// The changes as the SQL that makes them, which the user sees before it runs.
    fn render_changes(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let statements = self.grid.read(cx).delegate().statements();
        if statements.is_empty() {
            return None;
        }
        let tones = *cx.tones();
        let count = statements.len();
        Some(
            v_flex()
                .flex_none()
                .max_h(relative(0.45))
                .mx(px(10.0))
                .mb(px(10.0))
                .p(px(12.0))
                .gap(px(9.0))
                .rounded(px(10.0))
                .bg(tones.hollow)
                .child(
                    div()
                        .id("changes")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.render_sql(statements.join(";\n") + ";", cx)),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap(px(6.0))
                        .child(
                            pill("apply", format!("Change {}", rows_of(count)), Pill::Main)
                                .keys(chord_of(&RunStatement, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                        )
                        .child(
                            pill("discard", "Discard", Pill::Soft)
                                .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                        ),
                ),
        )
    }

    fn render_table(&self, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let well = cx.tones().hollow;
        let is_open = self.grid.read(cx).delegate().table.is_some();
        let selected = self.grid.read(cx).selected_cell().map(|(row, _)| row);
        let facts = self.render_facts(cx);
        let on_grid = |act: fn(&mut Grid, usize)| {
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.grid.update(cx, |grid, cx| {
                    act(grid.delegate_mut(), selected.unwrap_or(0));
                    cx.notify();
                });
            })
        };
        let head = h_flex()
            .flex_none()
            .px(px(10.0))
            .pb(px(8.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex_none()
                    .max_w(relative(0.4))
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.to_owned()),
            )
            .child(
                div().flex_1().min_w_0().rounded(px(8.0)).bg(well).child(
                    Input::new(&self.condition)
                        .text_color(cx.tones().ink.text)
                        .small()
                        .appearance(false)
                        .font_family(cx.global::<Config>().window.font.clone()),
                ),
            )
            .child(facts)
            .when(is_open, |head| {
                let add = icon_button("add", IconName::Plus, "Add a row");
                let remove =
                    icon_button("remove", IconName::Minus, "Delete the row, or keep it").disabled(selected.is_none());
                head.child(add.on_click(on_grid(|grid, _| grid.add(None))))
                    .child(remove.on_click(on_grid(Grid::toggle_gone)))
            });
        v_flex()
            .size_full()
            .child(head)
            .child(div().flex_1().min_h_0().child(self.render_rows(cx)))
            .children(self.render_whole(cx))
            .children(self.render_changes(cx))
            .into_any_element()
    }

    fn render_console(&self, console: &Console, cx: &mut Context<Self>) -> AnyElement {
        let editor = in_well(code(&console.editor, cx).h_full(), cx);
        let run = pill("run", "Run", Pill::Soft)
            .keys(chord_of(&RunStatement, cx))
            .on_click(cx.listener(|this, _, window, cx| this.run_console(window, cx)));
        let results = v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .h(px(36.0))
                    .px(px(10.0))
                    .gap(px(8.0))
                    .child(run)
                    .child(div().flex_1())
                    .child(self.render_facts(cx)),
            )
            .child(div().flex_1().min_h_0().child(self.render_rows(cx)))
            .children(self.render_whole(cx))
            .children(self.render_changes(cx));
        v_resizable("console")
            .child(resizable_panel().size(px(230.0)).child(div().size_full().px(px(6.0)).child(editor)))
            .child(resizable_panel().child(results))
            .into_any_element()
    }

    /// What the pane is about when there is nothing to choose from yet, with what can be done about it.
    fn render_trouble(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let databases = self.databases.as_ref()?;
        let (words, act): (SharedString, _) = match (&self.trouble, databases.is_empty()) {
            (Some(why), _) => {
                let again = pill("retry", "Try again", Pill::Soft);
                (why.clone(), again.on_click(cx.listener(|this, _, _, cx| this.load(cx))))
            }
            (None, true) => {
                let words =
                    "No file of this project names a database: neither .env nor Compose, Drizzle, Prisma or Supabase";
                let add = pill("add-one", "Add one by its address", Pill::Soft);
                (words.into(), add.on_click(cx.listener(|_, _, _, cx| Self::add_database(cx))))
            }
            (None, false) => return None,
        };
        let trouble = v_flex().size_full().items_center().justify_center().gap(px(14.0)).p(px(20.0));
        let words = div().max_w(px(460.0)).text_center().text_color(cx.tones().ink.soft).child(words);
        Some(trouble.child(words).child(act).into_any_element())
    }
}

impl Render for DatabasePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = Hub::of(cx).read(cx).queries.clone();
        let content = match (self.render_trouble(cx), &self.view, &self.console) {
            (Some(trouble), View::Nothing | View::Table(..), _) => trouble,
            (_, View::Table(_, name), _) => self.render_table(&name.clone(), cx),
            (_, View::Console, Some(console)) => self.render_console(console, cx),
            (_, View::Asked(id), _) => self.render_asked(all.iter().find(|asked| asked.id == *id), cx),
            _ if self.databases.is_none() => nothing("Looking for databases…", cx).into_any_element(),
            _ => nothing("Choose a table, or write SQL", cx).into_any_element(),
        };
        let has_any = self.databases.as_ref().is_some_and(|all| !all.is_empty());
        let shows_list = has_any && (!self.is_narrow || self.shows_list);
        let list = shows_list.then(|| self.render_tree(&all, cx));
        let shows_content = !(self.is_narrow && shows_list);
        let this = cx.weak_entity();
        v_flex()
            .size_full()
            .key_context(DATABASE)
            .track_focus(&self.focus)
            .text_sm()
            .on_action(cx.listener(Self::go))
            .on_action(cx.listener(Self::copy))
            .on_prepaint(move |bounds, window, cx| {
                let is_narrow = bounds.size.width < NARROW;
                let _ = this.update(cx, |this, _| {
                    if this.is_narrow != is_narrow {
                        this.is_narrow = is_narrow;
                        window.request_animation_frame();
                    }
                });
            })
            .child(self.render_bar(cx))
            .children(self.render_questions(&all, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .children(list)
                    .when(shows_content, |it| it.child(div().flex_1().min_w_0().h_full().child(content))),
            )
    }
}
