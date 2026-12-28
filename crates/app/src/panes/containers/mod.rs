//! The containers of the project and of all else that Docker runs, through the user's own docker command.
//!
//! The window runs it, as it runs git, and hears from the engine what changes. Logs are followed as long as they show.

mod chosen;
mod engine;
mod list;
mod log;
mod look;
mod remove;
mod storage;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use casterm_containers::{Act, Container, Of, Project, Trouble, grouped, up_in};
use casterm_proto::request::Open;
use casterm_proto::{PaneId, Request, Side, paths};
use gpui_kit::assets::IconName;
use gpui_kit::base::ElementExt as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use self::engine::Engine;
use self::list::Row;
use self::log::LogView;
use crate::ui::{self, Pill, bar, icon_button, nothing, pill, tab};
use crate::window::commands::SendToAgent;
use crate::window::hub::request;
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct ContainersPane {
    pane: PaneId,
    root: PathBuf,
    engine: Entity<Engine>,
    view: View,
    rows: Vec<Row>,
    /// What the rows are of.
    containers: Option<Rc<Vec<Container>>>,
    /// The folders of the project with Compose files, and whether something in it changed since.
    composed: Vec<PathBuf>,
    is_stale: bool,
    /// Where the folders of Compose projects really are, and whether they belong to this one, once that was looked up.
    folders: HashMap<PathBuf, (PathBuf, bool)>,
    chosen: Option<Chosen>,
    /// What stays of the chosen one as others take its place: the name of a container, and the folder it was made in.
    name: Option<String>,
    folder: Option<PathBuf>,
    log: Option<Entity<LogView>>,
    is_narrow: bool,
    shows_list: bool,
    scroll: UniformListScrollHandle,
    kept_scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _look: Task<()>,
    _tick: Task<()>,
    _watch: Task<()>,
    _subscriptions: [Subscription; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Containers,
    Storage,
}

/// What of the list is looked at.
#[derive(Clone, Debug, PartialEq)]
pub enum Chosen {
    Of(Of),
    /// A folder whose Compose files nothing was made from yet.
    Idle(PathBuf),
}

/// In less than this there is no room for the list beside what a container writes.
const NARROW: Pixels = px(720.0);
/// Whoever works on the project changes several files at a time.
const SETTLES: Duration = Duration::from_millis(700);
/// How often it is said anew for how long something runs.
const TICKS: Duration = Duration::from_secs(30);

/// Ways to get the docker command and an engine, by the name of what they install.
const INSTALLS: [(&str, &str); 3] = [
    ("Docker Desktop", "brew install --cask docker-desktop"),
    ("OrbStack", "brew install --cask orbstack"),
    // Docker finds Compose only where it is told to look for its plugins, or here.
    (
        "Colima",
        "brew install colima docker docker-compose && mkdir -p ~/.docker/cli-plugins && \
         ln -sf \"$(brew --prefix)/lib/docker/cli-plugins/docker-compose\" ~/.docker/cli-plugins/",
    ),
];

impl ContainersPane {
    pub fn new(pane: PaneId, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (engine, focus) = (Engine::of(cx), cx.focus_handle());
        let subscriptions = [
            cx.observe_in(&engine, window, |this, _, window, cx| this.follow(window, cx)),
            // They may have started one themselves meanwhile, or had docker talk to another.
            cx.on_focus_in(&focus, window, |this, _, cx| this.engine.update(cx, |engine, cx| engine.changed(cx))),
        ];
        let this = cx.weak_entity();
        let watch = crate::watch::project(&root, SETTLES, cx, move |cx| {
            // They are only looked for again while somebody sees them.
            let _ = this.update(cx, |this, cx| {
                this.is_stale = true;
                cx.notify();
            });
        });
        let mut containers = Self {
            pane,
            root,
            engine,
            view: View::Containers,
            rows: Vec::new(),
            containers: None,
            composed: Vec::new(),
            is_stale: true,
            folders: HashMap::new(),
            chosen: None,
            name: None,
            folder: None,
            log: None,
            // Until it is known how much room there is.
            is_narrow: true,
            shows_list: true,
            scroll: UniformListScrollHandle::new(),
            kept_scroll: UniformListScrollHandle::new(),
            focus,
            _look: Task::ready(()),
            _tick: Task::ready(()),
            _watch: watch,
            _subscriptions: subscriptions,
        };
        containers.follow(window, cx);
        containers
    }

    /// Looks for the Compose files of the project.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.is_stale = false;
        let root = self.root.clone();
        let looking = cx.background_spawn(async move { casterm_lang::runs::composed(&root) });
        self._look = cx.spawn(async move |this, cx| {
            let composed = looking.await;
            let _ = this.update(cx, |this, cx| {
                this.composed = composed;
                this.lay_out(cx);
            });
        });
    }

    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let Some(containers) = self.containers.clone() else { return self.rows.clear() };
        for folder in containers.iter().filter_map(|it| Some(&it.part.as_ref()?.place.as_ref()?.folder)) {
            self.folders.entry(folder.clone()).or_insert_with(|| {
                // Compose names it as the user went there, which may be over a link.
                let real = folder.canonicalize().unwrap_or_else(|_| folder.clone());
                let is_own = belongs(&real, &self.root);
                (real, is_own)
            });
        }
        let groups = grouped(&containers, |folder| self.folders.get(folder).is_some_and(|(_, is_own)| *is_own));
        let made: Vec<&PathBuf> = groups.projects().filter_map(|project| self.folder_of(project)).collect();
        let idle = self.composed.iter().filter(|folder| !made.contains(folder)).cloned().collect();
        self.rows = list::lay_out(groups, idle);
        cx.notify();
    }

    /// Where a project was made.
    fn folder_of(&self, project: &Project) -> Option<&PathBuf> {
        self.folders.get(&project.place.as_ref()?.folder).map(|(real, _)| real)
    }

    /// Takes in how the containers are now.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let now = self.engine.read(cx).containers().cloned();
        if now.as_ref().map(Rc::as_ptr) == self.containers.as_ref().map(Rc::as_ptr) {
            return;
        }
        self.containers = now;
        self.lay_out(cx);
        if self.containers.is_none() {
            return;
        }
        if self.chosen.is_some() && !self.rows.iter().any(|row| row.choice() == self.chosen) {
            match self.successor() {
                Some(next) => self.choose(next, window, cx),
                None => (self.chosen, self.log, self.shows_list) = (None, None, true),
            }
        }
        if let (Some(log), Some((names, writes))) = (self.log.clone(), self.writers()) {
            log.update(cx, |log, cx| log.go_on(names, writes, window, cx));
        }
    }

    /// What has taken the place of the chosen one: the container of the same name, as Compose makes them anew, or else
    /// what there is of the same folder, which may be up by now or down.
    fn successor(&self) -> Option<Chosen> {
        let is_same = |row: &&Row| matches!(row, Row::Container(it) if Some(&it.name) == self.name.as_ref());
        let is_beside = |row: &&Row| match row {
            Row::Project(project) => self.folder.is_some() && self.folder_of(project) == self.folder.as_ref(),
            Row::Idle(folder) => Some(folder) == self.folder.as_ref(),
            _ => false,
        };
        self.rows.iter().find(is_same).or_else(|| self.rows.iter().find(is_beside))?.choice()
    }

    fn choose(&mut self, chosen: Chosen, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.as_ref() == Some(&chosen) {
            return cx.notify();
        }
        self.chosen = Some(chosen.clone());
        self.name = self.container().map(|container| container.name.clone());
        self.folder = match &chosen {
            Chosen::Idle(folder) => Some(folder.clone()),
            Chosen::Of(_) => self.project().and_then(|project| self.folder_of(&project).cloned()),
        };
        self.log = match (chosen, self.writers()) {
            (Chosen::Of(of), Some((names, _))) => Some(cx.new(|cx| LogView::new(of, names, window, cx))),
            _ => None,
        };
        let at = self.rows.iter().position(|row| row.choice() == self.chosen);
        at.into_iter().for_each(|at| self.scroll.scroll_to_item(at, ScrollStrategy::Nearest));
        cx.notify();
    }

    /// Chooses the project's own, which the user most likely came for, where there is room beside the list.
    fn choose_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_narrow
            && self.chosen.is_none()
            && let [Row::Title(list::OWN), first, ..] = self.rows.as_slice()
            && let Some(choice) = first.choice()
        {
            self.choose(choice, window, cx);
        }
    }

    /// Chooses the next one in a direction.
    fn step(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let choices: Vec<Chosen> = self.rows.iter().filter_map(Row::choice).collect();
        let at = choices.iter().position(|choice| Some(choice) == self.chosen.as_ref());
        let next = at.map_or(0, |at| at.saturating_add_signed(by).min(choices.len().saturating_sub(1)));
        if let Some(choice) = choices.into_iter().nth(next) {
            self.choose(choice, window, cx);
        }
    }

    /// The container that is looked at, and the project it is of or that is looked at itself.
    fn container(&self) -> Option<Rc<Container>> {
        let Some(Chosen::Of(Of::Container(id))) = &self.chosen else { return None };
        self.rows.iter().find_map(|row| match row {
            Row::Container(container) if container.id == *id => Some(container.clone()),
            _ => None,
        })
    }

    fn project(&self) -> Option<Rc<Project>> {
        let of = self.container();
        let name = match &self.chosen {
            Some(Chosen::Of(Of::Project(name))) => name,
            _ => &of.as_ref()?.part.as_ref()?.project,
        };
        self.rows.iter().find_map(|row| match row {
            Row::Project(project) if project.name == *name => Some(project.clone()),
            _ => None,
        })
    }

    /// Who writes into the log that shows, where that are several, and whether any of them runs.
    fn writers(&self) -> Option<(Vec<String>, bool)> {
        if let Some(container) = self.container() {
            return Some((Vec::new(), container.state.is_up()));
        }
        let project = self.project()?;
        Some((project.containers.iter().filter_map(writer).collect(), project.up() > 0))
    }

    fn act(&self, act: Act, of: &Of, cx: &mut Context<Self>) {
        self.engine.update(cx, |engine, cx| engine.act(act, of.clone(), cx));
    }

    /// Makes and starts what the Compose files of a folder say, in a terminal, as it may have a lot to fetch and build.
    fn up(&self, folder: &Path, cx: &mut Context<Self>) {
        self.run(up_in(), Some(folder.to_owned()), cx);
    }

    /// Runs a command in a terminal below, which closes once that is done and stays where it fails.
    fn run(&self, command: Vec<String>, cwd: Option<PathBuf>, cx: &mut Context<Self>) {
        let open = Open { command, cwd, ..Open::default() };
        request(Request::Split { pane: Some(self.pane), side: Side::Down, whole: false, open }, cx);
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A log has keys of its own.
        if !self.focus.is_focused(window) || self.view != View::Containers {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.step(1, window, cx),
            "up" => self.step(-1, window, cx),
            "enter" => self.shows_list = false,
            "escape" if self.is_narrow && !self.shows_list => self.shows_list = true,
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Why nothing is known of any container, with the way out of it.
    fn render_trouble(&self, trouble: &Trouble, cx: &mut Context<Self>) -> Div {
        let pane = self.pane;
        let again = pill("again", "Try again", Pill::Soft)
            .on_click(cx.listener(|this, _, _, cx| this.engine.update(cx, |engine, cx| engine.changed(cx))));
        match trouble {
            Trouble::Missing => {
                let install = |(name, installer): (&'static str, &'static str)| {
                    pill(name, format!("Install {name}"), Pill::Soft)
                        .on_click(move |_, _, cx| windows::install(name, installer, Some(pane), cx))
                };
                let words = "Containers come through the docker command, which is not installed.";
                let detail = "Each of these brings it, with an engine that runs them.";
                ui::trouble(words, detail, INSTALLS.map(install).into_iter().chain([again]), cx)
            }
            Trouble::Off => match self.engine.read(cx).starter() {
                Some(starter) => {
                    let start = pill("start", format!("Start {}", starter.name), Pill::Main).on_click(cx.listener(
                        move |this, _, _, cx| this.engine.update(cx, |engine, cx| engine.start(starter, cx)),
                    ));
                    ui::trouble("Docker does not run.", "It takes some seconds to start.", [start, again], cx)
                }
                None => {
                    let engine = self.engine.read(cx);
                    let address = engine.endpoint().map_or("its usual place", |endpoint| endpoint.address());
                    let detail =
                        format!("Nothing answers at {address}, where the docker command looks for its engine.");
                    ui::trouble("Docker does not run.", detail, [again], cx)
                }
            },
            Trouble::Said(words) => ui::trouble("Docker does not answer as it should.", words.clone(), [again], cx),
        }
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_deep = self.view == View::Containers && self.is_narrow && !self.shows_list;
        let back = is_deep.then(|| {
            icon_button("back", IconName::ArrowLeft, "All containers").on_click(cx.listener(|this, _, _, cx| {
                this.shows_list = true;
                cx.notify();
            }))
        });
        let view = |words: &'static str, view: View| {
            tab(words, self.view == view, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.view = view;
                this.engine.update(cx, |engine, cx| engine.kept_changed(cx));
                cx.notify();
            }))
        };
        let host = self.engine.read(cx).host();
        let elsewhere = (host != "localhost").then(|| format!("on {host}"));
        bar()
            .children(back)
            .child(view("Containers", View::Containers))
            .child(view("Storage", View::Storage))
            .child(div().flex_1())
            .children(elsewhere.map(|words| div().flex_none().text_color(cx.tones().ink.faint).child(words)))
    }

    fn render_content(&self, cx: &mut Context<Self>) -> AnyElement {
        let engine = self.engine.read(cx);
        if let Some(starter) = engine.starts() {
            return nothing(format!("{} starts…", starter.name), cx).into_any_element();
        }
        if let Some(trouble) = engine.trouble().cloned() {
            return self.render_trouble(&trouble, cx).into_any_element();
        }
        let Some(containers) = engine.containers() else {
            return nothing("Asking Docker…", cx).into_any_element();
        };
        if self.view == View::Storage {
            return self.render_storage(cx).into_any_element();
        }
        if containers.is_empty() && self.rows.is_empty() {
            let words = "There is no container, and no Compose file in this project to make some from.";
            return nothing(words, cx).into_any_element();
        }
        let list = (!self.is_narrow || self.shows_list).then(|| self.render_list(cx));
        let chosen = (!self.is_narrow || !self.shows_list)
            .then(|| div().flex_1().min_w_0().h_full().child(self.render_chosen(cx)));
        h_flex().size_full().items_start().children(list).children(chosen).into_any_element()
    }
}

/// What a container is called in the log of its project.
fn writer(container: &Container) -> Option<String> {
    container.part.as_ref().map(|part| format!("{}-{}", part.service, part.number))
}

/// Whether what was made in a folder belongs to a project: it is in it or around it, or in another checkout of it.
fn belongs(folder: &Path, root: &Path) -> bool {
    // Nothing belongs to a folder that holds everything but what lies right in it.
    if !paths::is_project(root) || !paths::is_project(folder) {
        return folder == root;
    }
    let of = |path: &Path| casterm_git::main_checkout(path);
    let is_near = folder.starts_with(root) || root.starts_with(folder);
    is_near || of(folder).is_some_and(|main| of(root) == Some(main))
}

impl Focusable for ContainersPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ContainersPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.is_stale {
            self.look(cx);
        }
        self.choose_first(window, cx);
        let is_storage = self.view == View::Storage;
        self.engine.update(cx, |engine, cx| {
            engine.seen(cx);
            if is_storage {
                engine.kept_seen(cx);
            }
        });
        // For as long as it is in view.
        self._tick = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TICKS).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        });
        let this = cx.weak_entity();
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .text_sm()
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &SendToAgent, _, cx| this.tell_agent(cx)))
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
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::belongs;

    #[test]
    fn what_was_made_around_a_project_or_in_another_checkout_is_its_own() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().canonicalize().unwrap();
        let at = |path: &str| {
            let path = folder.join(path);
            std::fs::create_dir_all(&path).unwrap();
            path
        };
        at("shop/.git/worktrees/fix");
        let fix = at("fix");
        std::fs::write(fix.join(".git"), format!("gitdir: {}/shop/.git/worktrees/fix", folder.display())).unwrap();
        std::fs::write(folder.join("shop/.git/worktrees/fix/commondir"), "../..").unwrap();
        let shop = at("shop");
        assert!(belongs(&at("shop/infra"), &shop) && belongs(&folder, &shop) && belongs(&at("shop/infra"), &fix));
        assert!(!belongs(&at("blog"), &shop));
        let home = casterm_proto::paths::user_home();
        assert!(!belongs(&shop, "/".as_ref()) && !belongs(&home, &home.join("shop")) && belongs(&home, &home));
    }
}
