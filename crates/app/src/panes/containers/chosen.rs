//! What is looked at: a container or a project, how it is, what can be done with it, and what it writes.

use std::path::Path;

use casterm_containers::{Act, Container, Mount, Of, Port, Project, Source, State, is_unnamed, line_of};
use casterm_proto::{Request, paths};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenuItem};
use gpui_kit::component::{Icon, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::list::name_of;
use super::look::{doing_words, listed, sign, words};
use super::{Chosen, ContainersPane, writer};
use crate::ui::{Pill, PillButton, icon_button, nothing, pill};
use crate::window::hub::{tell, tell_agent_near};
use crate::window::island::Note;
use crate::window::theme::ActiveTones;
use crate::window::windows;

/// Something of the menu, by its words.
type Item = (&'static str, Box<dyn Fn(&mut ContainersPane, &mut Window, &mut Context<ContainersPane>)>);

/// What is said of something above its log.
#[derive(Default)]
struct Facts {
    said: String,
    is_bad: bool,
    /// What is wrong with it.
    why: Option<String>,
    ports: Vec<PillButton>,
    /// How many more there are.
    more_ports: usize,
    mounts: Vec<String>,
}

/// As many ports, and as many containers with trouble, are told of; one may have a hundred.
const MOST_PORTS: usize = 12;
const MOST_BAD: usize = 6;

/// The first shell that a container has, under its own name in the terminal.
const SHELL: &str = r#"printf '\033]2;%s\007' "$0"; exec "$(command -v bash || command -v ash || echo sh)""#;

impl ContainersPane {
    pub fn render_chosen(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.chosen {
            None => nothing("Choose a container", cx).into_any_element(),
            Some(Chosen::Idle(folder)) => self.render_idle(folder, cx).into_any_element(),
            Some(Chosen::Of(Of::Container(_))) => match self.container() {
                Some(container) => self.render_container(&container, cx).into_any_element(),
                None => div().into_any_element(),
            },
            Some(Chosen::Of(Of::Project(_))) => match self.project() {
                Some(project) => self.render_project(&project, cx).into_any_element(),
                None => div().into_any_element(),
            },
        }
    }

    fn render_container(&self, container: &Container, cx: &mut Context<Self>) -> Div {
        let (engine, of) = (self.engine.read(cx), Of::Container(container.id.clone()));
        let (doing, host) = (engine.doing_with(container), engine.host());
        let is_up = container.state.is_up();
        let ways: &[(&'static str, Act)] = match container.state {
            _ if doing.is_some() => &[],
            State::Paused => &[("Go on", Act::Resume), ("Stop", Act::Stop)],
            _ if is_up => &[("Restart", Act::Restart), ("Stop", Act::Stop)],
            _ => &[("Start", Act::Start)],
        };
        let shell = (is_up && container.state != State::Paused).then(|| {
            let name = container.name.clone();
            pill("shell", "Shell", Pill::Soft).on_click(cx.listener(move |this, _, _, cx| {
                let command = ["docker", "exec", "--interactive", "--tty", &name, "sh", "-c", SHELL, &name];
                this.run(command.map(str::to_owned).to_vec(), None, cx);
            }))
        });
        let (name, whole) = (container.name.clone(), container.clone());
        let mut more: Vec<Item> = vec![(
            "Copy its name",
            Box::new(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(name.clone()))),
        )];
        more.extend(self.open_file(container.part.as_ref().map(|part| part.service.as_str())));
        more.push(("Remove it…", Box::new(move |this, window, cx| this.remove(&whole, window, cx))));
        let title = container.title();
        let head = self.render_head(
            sign(container.state, doing, cx),
            title,
            container.image.clone(),
            self.act_pills(&of, ways, cx).into_iter().chain(shell),
            more,
            cx,
        );
        let ports = container.ports.iter().enumerate().take(MOST_PORTS);
        let ports = ports.map(|(index, port)| self.render_port(index, port, &host, cx)).collect();
        let more_ports = container.ports.len().saturating_sub(MOST_PORTS);
        let said = doing.map_or_else(|| words(container), |doing| doing_words(doing).to_owned());
        let mounts = container.mounts.iter().map(|mount| self.mounted(mount)).collect::<Vec<_>>();
        let (is_bad, why) = (container.state.is_bad(), container.said.clone());
        self.render_page(head, Facts { said, is_bad, why, ports, more_ports, mounts }, cx)
    }

    fn render_project(&self, project: &Project, cx: &mut Context<Self>) -> Div {
        let of = Of::Project(project.name.clone());
        let doing = self.engine.read(cx).doing(&of);
        let (up, done, all) = (project.up(), project.done(), project.containers.len());
        let ways: &[(&'static str, Act)] = match up {
            _ if doing.is_some() => &[],
            0 => &[("Start", Act::Start)],
            _ if up + done < all => &[("Start the rest", Act::Start), ("Restart", Act::Restart), ("Stop", Act::Stop)],
            _ => &[("Restart", Act::Restart), ("Stop", Act::Stop)],
        };
        let mut more: Vec<Item> = Vec::new();
        if let Some(command) = project.up_again() {
            let folder = project.place.as_ref().map(|place| place.folder.clone());
            more.push((
                "Update it from its Compose file",
                Box::new(move |this, _, cx| this.run(command.clone(), folder.clone(), cx)),
            ));
        }
        more.extend(self.open_file(None));
        let whole = project.clone();
        more.push(("Take it down…", Box::new(move |this, window, cx| this.take_down(&whole, window, cx))));
        let folder = project.place.as_ref().map(|place| paths::short(&place.folder)).unwrap_or_default();
        let sign = Icon::new(IconName::Boxes).flex_none().size(px(14.0)).text_color(cx.tones().ink.soft);
        let head = self.render_head(sign, project.name.clone(), folder, self.act_pills(&of, ways, cx), more, cx);
        let bad = project.containers.iter().filter(|container| container.state.is_bad());
        let mut bad: Vec<String> = bad.map(|it| format!("{}: {}", it.title(), words(it))).collect();
        if bad.len() > MOST_BAD {
            let more = bad.split_off(MOST_BAD).len();
            bad.push(format!("and {more} more"));
        }
        let said = match doing {
            Some(doing) => doing_words(doing).to_owned(),
            None if done == 0 => format!("{up} of {all} run"),
            None => format!("{up} of {all} run, {done} {} done", if done == 1 { "is" } else { "are" }),
        };
        let why = (!bad.is_empty()).then(|| bad.join("\n"));
        self.render_page(head, Facts { said, is_bad: !bad.is_empty(), why, ..Facts::default() }, cx)
    }

    /// A folder with Compose files that nothing was made from yet.
    fn render_idle(&self, folder: &Path, cx: &mut Context<Self>) -> Div {
        let own = folder.to_owned();
        let start = pill("up", "Start", Pill::Main).on_click(cx.listener(move |this, _, _, cx| this.up(&own, cx)));
        let head = self.render_head(
            sign(State::New, None, cx),
            name_of(folder, &self.root),
            String::new(),
            [start],
            Vec::new(),
            cx,
        );
        let words = "Nothing was made from its Compose file yet. Starting it fetches and builds what it needs, in a \
                     terminal below.";
        v_flex().size_full().child(head).child(div().flex_1().min_h_0().child(nothing(words, cx)))
    }

    fn act_pills(&self, of: &Of, ways: &[(&'static str, Act)], cx: &mut Context<Self>) -> Vec<PillButton> {
        let pills = ways.iter().map(|(words, act)| {
            let (of, act) = (of.clone(), *act);
            pill(*words, *words, Pill::Soft).on_click(cx.listener(move |this, _, _, cx| this.act(act, &of, cx)))
        });
        pills.collect()
    }

    fn render_head(
        &self,
        sign: Icon,
        title: String,
        detail: String,
        ways: impl IntoIterator<Item = PillButton>,
        more: Vec<Item>,
        cx: &mut Context<Self>,
    ) -> Div {
        let this = cx.entity();
        let more = (!more.is_empty()).then(|| {
            let button = Button::new("more").ghost().small().icon(IconName::Ellipsis).tooltip("What else can be done");
            let more = std::rc::Rc::new(more);
            button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                (0..more.len()).fold(menu, |menu, index| {
                    let (this, more) = (this.clone(), more.clone());
                    menu.item(PopupMenuItem::new(more[index].0).on_click(move |_, window, cx| {
                        this.update(cx, |this, cx| more[index].1(this, window, cx));
                    }))
                })
            })
        });
        h_flex()
            .flex_none()
            .h(px(30.0))
            .px(px(12.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .child(sign)
            .child(div().flex_none().max_w(relative(0.45)).truncate().font_weight(FontWeight::MEDIUM).child(title))
            .child(div().flex_1().min_w_0().truncate().text_color(cx.tones().ink.faint).child(detail))
            .children(ways)
            .children(more)
    }

    /// Something by its head, with what is said of it and its log.
    fn render_page(&self, head: Div, facts: Facts, cx: &mut Context<Self>) -> Div {
        let Facts { said, is_bad, why, ports, more_ports, mounts } = facts;
        let tones = *cx.tones();
        let (is_at_end, has_times) = self.log.as_ref().map_or((true, false), |log| {
            let log = log.read(cx);
            (log.is_at_end(), log.has_times())
        });
        let to_agent = is_bad.then(|| {
            pill("tell", "Send to the agent", Pill::Soft).on_click(cx.listener(|this, _, _, cx| this.tell_agent(cx)))
        });
        let times = icon_button("times", IconName::Clock, "When each line was written")
            .size(px(22.0))
            .selected(has_times)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.log.iter().for_each(|log| log.update(cx, |log, cx| log.show_times(!has_times, window, cx)));
            }));
        let to_end = icon_button("end", IconName::ArrowDownToLine, "Go to the end, and stay there")
            .size(px(22.0))
            .disabled(is_at_end)
            .on_click(cx.listener(|this, _, _, cx| {
                this.log.iter().for_each(|log| log.update(cx, |log, cx| log.go_to_end(cx)));
            }));
        let more_ports =
            (more_ports > 0).then(|| div().text_color(tones.ink.faint).child(format!("and {more_ports} more")));
        let facts = h_flex()
            .flex_none()
            .min_h(px(26.0))
            .px(px(12.0))
            .pb(px(6.0))
            .gap(px(8.0))
            .child(div().flex_none().text_color(if is_bad { tones.failed.ink } else { tones.ink.soft }).child(said))
            .child(h_flex().flex_1().min_w_0().flex_wrap().gap(px(5.0)).children(ports).children(more_ports))
            .children(to_agent)
            .child(h_flex().flex_none().child(times).child(to_end));
        let small = |words: String, color: Hsla| {
            div().flex_none().px(px(12.0)).pb(px(6.0)).text_size(px(12.0)).text_color(color).child(words)
        };
        v_flex()
            .size_full()
            .child(head)
            .child(facts)
            .children(why.map(|why| small(why, tones.failed.ink)))
            .when(!mounts.is_empty(), |page| page.child(small(format!("Has {}", listed(&mounts)), tones.ink.faint)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .mx(px(8.0))
                    .mb(px(8.0))
                    .rounded(px(10.0))
                    .bg(tones.hollow)
                    .overflow_hidden()
                    .children(self.log.clone()),
            )
    }

    /// A port, which opens as a page beside, or whose address is copied where it is for other programs.
    fn render_port(&self, index: usize, port: &Port, host: &str, cx: &mut Context<Self>) -> PillButton {
        let (address, is_page, pane) = (port.address(host), port.is_page(), self.pane);
        let of = if port.inside == port.outside { String::new() } else { format!(" for {}", port.inside) };
        let words = format!(":{}{of}{}", port.outside, if port.is_udp { " udp" } else { "" });
        pill(("port", index), words, Pill::Soft).on_click(cx.listener(move |_, _, _, cx| {
            if !is_page {
                cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                return tell(Note::done(format!("Copied {address}")), cx);
            }
            let target = format!("http://{address}");
            windows::open(Request::Open { target, line: None, pane: Some(pane), cwd: None, background: false }, cx);
        }))
    }

    /// What a container has of outside, and where.
    fn mounted(&self, mount: &Mount) -> String {
        let of = match &mount.of {
            Source::Volume(name) if is_unnamed(name) => "an unnamed volume".to_owned(),
            Source::Volume(name) => name.clone(),
            Source::Folder(folder) => match folder.strip_prefix(&self.root) {
                Ok(within) if within.as_os_str().is_empty() => "the project".to_owned(),
                Ok(within) => within.display().to_string(),
                Err(_) => paths::short(folder),
            },
        };
        format!("{of} at {}", mount.at)
    }

    /// The way to the Compose file of what is looked at, and there to one of its services.
    fn open_file(&self, service: Option<&str>) -> Option<Item> {
        let file = self.project()?.place.as_ref()?.files.first()?.clone();
        let (service, pane) = (service.map(str::to_owned), self.pane);
        let open = move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            let line = service.as_ref().and_then(|service| line_of(&file, service));
            windows::open(Request::open(&file, line, Some(pane)), cx);
        };
        Some(("Open its Compose file", Box::new(open)))
    }

    /// Puts how it is into the prompt of the agent beside, with what the user has selected of its log or with its end.
    pub fn tell_agent(&mut self, cx: &mut Context<Self>) {
        let (container, project) = (self.container(), self.project());
        let (what, all, bad) = match (container, project) {
            (Some(container), project) => {
                let of = project.map(|project| format!(" of the Compose project {}", project.name)).unwrap_or_default();
                let said = container.said.as_ref().map(|said| format!("\n{said}")).unwrap_or_default();
                let (name, image) = (&container.name, &container.image);
                let what = format!("The container {name} ({image}){of}: {}{said}", words(&container));
                (what, format!("docker logs {name}"), Vec::new())
            }
            (None, Some(project)) => {
                let each = project.containers.iter().map(|it| format!("\n- {}: {}", it.title(), words(it)));
                let what = format!("The Compose project {}:{}", project.name, each.collect::<String>());
                let bad = project.containers.iter().filter(|container| container.state.is_bad());
                (what, format!("docker compose -p {} logs", project.name), bad.filter_map(writer).collect())
            }
            _ => return,
        };
        let log = self.log.as_ref().map(|log| log.read(cx).told(&bad, cx)).filter(|log| !log.is_empty());
        let log = log.map(|log| format!("\n```\n{log}\n```\n`{all}` gives all of its log.")).unwrap_or_default();
        tell_agent_near(self.pane, format!("{what}{log}\n"), cx);
    }
}
