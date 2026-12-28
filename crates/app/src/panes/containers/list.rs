//! The list of containers: those of the project first, then the other projects on the same engine, and then the rest.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use casterm_containers::{Act, Container, Grouped, Of, Project, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::look::{doing_words, sign};
use super::{Chosen, ContainersPane};
use crate::ui::{Looks, elapsed, icon_button, rows, section};
use crate::window::theme::ActiveTones;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Title(&'static str),
    /// A folder whose Compose files nothing was made from yet.
    Idle(PathBuf),
    Project(Rc<Project>),
    Container(Rc<Container>),
}

/// The title of the project's own.
pub const OWN: &str = "This project";

const WIDTH: Pixels = px(270.0);
const ROW: Pixels = px(28.0);

/// The rows for what there is, and for the folders of the project from which there could be more.
pub fn lay_out(grouped: Grouped, idle: Vec<PathBuf>) -> Vec<Row> {
    let of = |project: Project| {
        let containers: Vec<Row> = project.containers.iter().cloned().map(Rc::new).map(Row::Container).collect();
        [Row::Project(Rc::new(project))].into_iter().chain(containers)
    };
    let own = grouped.own.into_iter().flat_map(of).chain(idle.into_iter().map(Row::Idle)).collect();
    let others = grouped.others.into_iter().flat_map(of).collect();
    let alone = grouped.alone.into_iter().map(Rc::new).map(Row::Container).collect();
    let groups: [(&'static str, Vec<Row>); 3] = [(OWN, own), ("Elsewhere", others), ("On their own", alone)];
    let groups = groups.into_iter().filter(|(_, rows)| !rows.is_empty());
    groups.flat_map(|(title, rows)| [Row::Title(title)].into_iter().chain(rows)).collect()
}

impl Row {
    /// What is looked at once it is chosen.
    pub fn choice(&self) -> Option<Chosen> {
        match self {
            Self::Title(_) => None,
            Self::Idle(folder) => Some(Chosen::Idle(folder.clone())),
            Self::Project(project) => Some(Chosen::Of(Of::Project(project.name.clone()))),
            Self::Container(container) => Some(Chosen::Of(Of::Container(container.id.clone()))),
        }
    }
}

/// What a folder is called within a project, which itself goes by its name.
pub fn name_of(folder: &Path, root: &Path) -> String {
    match folder.strip_prefix(root) {
        Ok(within) if !within.as_os_str().is_empty() => within.display().to_string(),
        _ => folder.file_name().unwrap_or_default().to_string_lossy().into_owned(),
    }
}

impl ContainersPane {
    pub fn render_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let list = rows("containers", self.rows.len(), cx, |this, index, cx| this.render_row(index, cx));
        div()
            .when(self.is_narrow, |place| place.flex_1())
            .when(!self.is_narrow, |place| place.flex_none().w(WIDTH))
            .h_full()
            .px(px(6.0))
            .pb(px(6.0))
            .child(list.size_full().track_scroll(&self.scroll))
    }

    fn render_row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(index).cloned() else { return div().into_any_element() };
        let Some(choice) = row.choice() else {
            let title = if let Row::Title(title) = row { title } else { "" };
            return section(title, cx).h(ROW).pt(px(4.0)).into_any_element();
        };
        let ink = cx.tones().ink;
        let group = SharedString::from(format!("container-{index}"));
        let small = |id, icon, tip: &'static str| icon_button((id, index), icon, tip).size(px(21.0));
        let aside = |words: String| div().flex_none().text_size(px(12.0)).text_color(ink.faint).child(words);
        let line = h_flex()
            .id(index)
            .group(group.clone())
            .w_full()
            .h(ROW)
            .px(px(8.0))
            .gap(px(7.0))
            .rounded(px(7.0))
            .choice(self.chosen.as_ref() == Some(&choice), cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.shows_list = false;
                this.choose(choice.clone(), window, cx);
            }));
        match row {
            Row::Title(_) => line.into_any_element(),
            Row::Idle(folder) => {
                let name = name_of(&folder, &self.root);
                let start = small("up", IconName::Play, "Start it");
                let start = start.on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.up(&folder, cx);
                }));
                line.child(sign(State::New, None, cx))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(ending(&group, Some(aside("not up".into())), vec![start.into_any_element()]))
                    .into_any_element()
            }
            Row::Project(project) => {
                let (engine, of) = (self.engine.read(cx), Of::Project(project.name.clone()));
                let (up, due) = (project.up(), project.containers.len() - project.done());
                let doing = engine.doing(&of);
                let is_bad = project.containers.iter().any(|container| container.state.is_bad());
                let said = match doing {
                    Some(doing) => aside(doing_words(doing).into()),
                    None if due == 0 => aside("done".into()),
                    None => aside(format!("{up}/{due}")).when(is_bad, |it| it.text_color(cx.theme().danger)),
                };
                let buttons = match doing {
                    Some(_) => Vec::new(),
                    None => self.buttons(&of, up > 0, index, cx),
                };
                line.child(Icon::new(IconName::Boxes).flex_none().size(px(14.0)).text_color(ink.soft))
                    .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                    .child(ending(&group, Some(said), buttons))
                    .into_any_element()
            }
            Row::Container(container) => {
                let doing = self.engine.read(cx).doing_with(&container);
                let of = Of::Container(container.id.clone());
                let page = container.page().or(container.ports.first());
                let said = match (doing, page) {
                    (Some(doing), _) => Some(doing_words(doing).to_owned()),
                    (None, Some(port)) => Some(format!(":{}", port.outside)),
                    (None, None) => container.since.filter(|_| !container.state.is_up()).map(elapsed),
                };
                let buttons = match doing {
                    Some(_) => Vec::new(),
                    None => self.buttons(&of, container.state.is_up(), index, cx),
                };
                line.when(container.part.is_some(), |line| line.pl(px(22.0)))
                    .child(sign(container.state, doing, cx))
                    .child(div().flex_1().min_w_0().truncate().child(container.title()))
                    .child(ending(&group, said.map(aside), buttons))
                    .into_any_element()
            }
        }
    }

    /// The buttons that start and stop something of the list.
    fn buttons(&self, of: &Of, is_up: bool, index: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let button = |id: &'static str, icon, tip: &'static str, act: Act| {
            let of = of.clone();
            let button = icon_button((id, index), icon, tip).size(px(21.0));
            let button = button.on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.act(act, &of, cx);
            }));
            button.into_any_element()
        };
        match is_up {
            true => vec![
                button("restart", IconName::RotateCw, "Restart", Act::Restart),
                button("stop", IconName::Square, "Stop", Act::Stop),
            ],
            false => vec![button("start", IconName::Play, "Start", Act::Start)],
        }
    }
}

/// The end of a row: what is said of it, and in the place of that what can be done with it, while it is pointed at.
fn ending(group: &SharedString, said: Option<Div>, acts: Vec<AnyElement>) -> Div {
    let gives_way = !acts.is_empty();
    let said = said.map(|said| said.when(gives_way, |it| it.group_hover(group.clone(), |it| it.invisible())));
    let acts = h_flex().absolute().top_0().right_0().h_full().children(acts);
    let acts = acts.invisible().group_hover(group.clone(), |it| it.visible());
    h_flex().relative().flex_none().h_full().min_w(px(42.0)).justify_end().children(said).child(acts)
}

#[cfg(test)]
mod tests {
    use casterm_containers::Grouped;

    use super::{OWN, Row, lay_out, name_of};

    #[test]
    fn a_group_is_only_there_with_something_in_it() {
        assert_eq!(lay_out(Grouped::default(), Vec::new()), []);
        let rows = lay_out(Grouped::default(), vec!["/work/shop/infra".into()]);
        assert_eq!(rows, [Row::Title(OWN), Row::Idle("/work/shop/infra".into())]);
        let name = |folder: &str| name_of(folder.as_ref(), "/work/shop".as_ref());
        assert_eq!((name("/work/shop/infra"), name("/work/shop")), ("infra".into(), "shop".into()));
    }
}
