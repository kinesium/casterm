//! The pull requests of a repository on GitHub, with what is checked of them and of its branches, through the user's gh.
//!
//! It is asked beside the window, as git is by the git pane, and what it says is all there is: Casterm keeps nothing of
//! it, and has no token of its own.

mod changes;
mod checks;
mod drafts;
mod form;
mod fresh;
mod list;
mod look;
mod page;
mod talk;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use casterm_git::Repo;
use casterm_git::github::{self, GitHub, List, Listed, Trouble};
use casterm_proto::request::Open as OpenIn;
use casterm_proto::{PaneContent, PaneId, Request, Side};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::*;

use self::checks::ChecksView;
use self::drafts::Drafts;
use self::form::Form;
use self::fresh::{Fresh, KeepsUp};
use self::list::{Key, Row};
use self::page::PullPage;
use crate::panes::InLight;
use crate::ui::{Pill, bar, icon_button, pill};
use crate::window::commands::Find;
use crate::window::hub::{checked, fail, request};
use crate::window::theme::ActiveTones;
use crate::window::windows;

pub struct PullsPane {
    pane: PaneId,
    repo: Repo,
    light: InLight,
    github: Option<GitHub>,
    /// Why GitHub said nothing the last time it was asked.
    trouble: Option<Trouble>,
    here: Here,
    list: Option<List>,
    /// Whether the list is of those that are merged or closed.
    is_of_past: bool,
    /// What GitHub found for some words.
    found: Option<Vec<Listed>>,
    find: Entity<InputState>,
    rows: Vec<Row>,
    scroll: ListState,
    chosen: Option<Key>,
    view: View,
    /// The pull requests that were opened here.
    pages: HashMap<u64, Entity<PullPage>>,
    drafts: Entity<Drafts>,
    /// The one the user is about to open.
    form: Option<Entity<Form>>,
    /// The checks of the branch, where it has no pull request.
    checks: Option<Entity<ChecksView>>,
    fresh: Fresh,
    /// Whether something in the checkout changed since, which may be where its branch is.
    has_moved: bool,
    focus: FocusHandle,
    _watch: Task<()>,
    _load: Task<()>,
    _look: Task<()>,
    _find: Task<()>,
    _subscriptions: [Subscription; 2],
}

enum View {
    List,
    Pull(u64),
    /// The checks of the branch.
    Branch,
    /// The form for a new one.
    New,
}

/// Where the checkout is, as far as GitHub has to do with it.
#[derive(Clone, Default, PartialEq, Eq)]
struct Here {
    commit: String,
    branch: Option<String>,
    /// The branch by its name at GitHub, whether it is there or not.
    at_github: Option<String>,
    /// How many commits GitHub does not have of it, or none where it has no such branch.
    ahead: Option<usize>,
}

impl Here {
    fn of(repo: &Repo) -> Result<Self, Trouble> {
        let status = repo.status().map_err(|error| Trouble::Said(format!("{error:#}")))?;
        let to = status.branch.as_ref().map(|branch| repo.destination(branch));
        let ahead = to.as_ref().and_then(|to| repo.ahead_of(to));
        Ok(Self { commit: status.head, branch: status.branch, at_github: to.map(|to| to.branch), ahead })
    }
}

const SETTLES: Duration = Duration::from_millis(700);
const INSTALL: &str = "brew install gh";

impl PullsPane {
    pub fn new(
        pane: PaneId,
        root: PathBuf,
        content: &PaneContent,
        light: InLight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("Find, or ⏎ to search GitHub"));
        let focus = cx.focus_handle();
        let subscriptions = [
            cx.subscribe_in(&find, window, |this, _, event, _, cx| match event {
                InputEvent::Change => {
                    if this.find.read(cx).value().is_empty() {
                        this.found = None;
                    }
                    this.lay_out(cx);
                }
                InputEvent::PressEnter { .. } => this.search(cx),
                _ => {}
            }),
            cx.on_focus(&focus, window, |this, window, cx| match (&this.trouble, &this.github) {
                // They may just have signed in.
                (Some(_), None) => this.find_repository(window, cx),
                (Some(_), Some(_)) => this.load(cx),
                _ => {}
            }),
        ];
        let this = cx.weak_entity();
        let watch = crate::watch::project(&root, SETTLES, cx, move |cx| {
            let _ = this.update(cx, |this, cx| {
                this.has_moved = true;
                cx.notify();
            });
        });
        let drafts = Drafts::of(&root, cx);
        let mut pulls = Self {
            pane,
            repo: Repo { root },
            light,
            github: None,
            trouble: None,
            here: Here::default(),
            list: None,
            is_of_past: false,
            found: None,
            find,
            rows: Vec::new(),
            scroll: ListState::new(0, ListAlignment::Top, px(400.0)),
            chosen: None,
            view: View::List,
            pages: HashMap::new(),
            drafts,
            form: None,
            checks: None,
            fresh: Fresh::default(),
            has_moved: false,
            focus,
            _watch: watch,
            _load: Task::ready(()),
            _look: Task::ready(()),
            _find: Task::ready(()),
            _subscriptions: subscriptions,
        };
        if let PaneContent::PullRequests { number: Some(number) } = content {
            pulls.view = View::Pull(*number);
        }
        pulls.find_repository(window, cx);
        pulls
    }

    /// Asks gh which repository this is, and goes on with what is to show of it.
    fn find_repository(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let asked = cx.background_spawn(async move { GitHub::of(&repo) });
        self._load = cx.spawn_in(window, async move |this, cx| {
            let github = asked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match github {
                    Ok(github) => {
                        (this.github, this.trouble) = (Some(github), None);
                        this.load(cx);
                        if let View::Pull(number) = this.view {
                            this.open(number, window, cx);
                        }
                    }
                    Err(trouble) => this.trouble = Some(trouble),
                }
                cx.notify();
            });
        });
    }

    /// Looks whether the checkout is on another branch by now or was pushed, and only then asks GitHub.
    fn look_here(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        let looking = cx.background_spawn(async move { Here::of(&repo) });
        self._look = cx.spawn(async move |this, cx| {
            let Ok(here) = looking.await else { return };
            let _ = this.update(cx, |this, cx| {
                let is_moved = here.at_github != this.here.at_github;
                let is_pushed = here.ahead == Some(0) && here != this.here;
                this.here = here;
                if is_pushed {
                    this.pushed(cx);
                    this.pages.values().for_each(|page| page.update(cx, |page, cx| page.pushed(cx)));
                } else if is_moved {
                    this.load(cx);
                }
                this.lay_out(cx);
            });
        });
    }

    fn take(&mut self, here: Here, list: List, cx: &mut Context<Self>) {
        let tip = |list: &List| list.tip.as_ref().map(|tip| (tip.commit.clone(), github::worst(&tip.checks)));
        let ran = self.list.as_ref().and_then(tip).filter(|(_, state)| state.is_some_and(|state| !state.is_over()));
        if let Some(checks) = &self.checks {
            let of = list.tip.as_ref().map(|tip| tip.checks.clone()).unwrap_or_default();
            checks.update(cx, |checks, cx| checks.follow(of, cx));
        }
        let ended = tip(&list).filter(|(_, state)| state.is_some_and(|state| state.is_over()));
        if let (Some((before, _)), Some((commit, _)), Some(tip), None) = (ran, ended, &list.tip, self.open_one(&list))
            && before == commit
        {
            checked(self.pane, here.at_github.as_deref().unwrap_or_default(), &tip.checks, cx);
        }
        (self.here, self.list) = (here, Some(list));
        self.lay_out(cx);
    }

    /// The open pull request of the branch.
    fn open_one<'a>(&self, list: &'a List) -> Option<&'a Listed> {
        list.of_branch.as_ref().filter(|pull| pull.state == github::PullState::Open)
    }

    /// Asks GitHub for whatever has the words in the box, also for what is over.
    fn search(&mut self, cx: &mut Context<Self>) {
        let words = self.find.read(cx).value().trim().to_owned();
        let (Some(github), false) = (self.github.clone(), words.is_empty()) else { return };
        // A number is one of them.
        if let Ok(number) = words.trim_start_matches('#').parse() {
            return self.show(number, cx);
        }
        let asked = words.clone();
        let asked = cx.background_spawn(async move { github.find(&asked) });
        self._find = cx.spawn(async move |this, cx| {
            let found = asked.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    // They may look for something else by now.
                    Ok(_) if this.find.read(cx).value().trim() != words => return,
                    Ok(found) => this.found = Some(found),
                    Err(trouble) => fail(trouble, cx),
                }
                this.lay_out(cx);
            });
        });
    }

    fn show_past(&mut self, is_of_past: bool, cx: &mut Context<Self>) {
        self.is_of_past = is_of_past;
        self.list = None;
        self.load(cx);
        self.lay_out(cx);
    }

    /// Has the pane show a pull request, which is opened as it is drawn.
    fn show(&mut self, number: u64, cx: &mut Context<Self>) {
        self.view = View::Pull(number);
        self.tell_shown(cx);
        cx.notify();
    }

    fn open(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<PullPage>> {
        let github = self.github.clone()?;
        let (pane, light) = (self.pane, self.light.clone());
        if let Some(page) = self.pages.get(&number) {
            return Some(page.clone());
        }
        let drafts = self.drafts.clone();
        let page = cx.new(|cx| PullPage::new(pane, github, number, light, drafts, window, cx));
        cx.subscribe_in(&page, window, |this, _, event: &page::Said, window, cx| match event {
            page::Said::Back => this.show_list(window, cx),
            page::Said::Title => this.tell_shown(cx),
            // It may be in another group of the list by now, or in none.
            page::Said::Changed => this.load(cx),
        })
        .detach();
        self.pages.insert(number, page.clone());
        Some(page)
    }

    /// Goes back to the list, which is as it was.
    fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view = View::List;
        self.focus.focus(window, cx);
        self.tell_shown(cx);
        cx.notify();
    }

    fn show_branch(&mut self, cx: &mut Context<Self>) {
        let (Some(github), Some(list)) = (&self.github, &self.list) else { return };
        let checks = list.tip.as_ref().map(|tip| tip.checks.clone()).unwrap_or_default();
        let of = format!("the branch {}", self.here.at_github.as_deref().unwrap_or_default());
        let (pane, github) = (self.pane, github.clone());
        self.checks = Some(cx.new(|cx| ChecksView::new(pane, github, of, checks, cx)));
        self.view = View::Branch;
        cx.notify();
    }

    /// Starts a pull request from the branch.
    fn show_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(github), Some(branch), Some(list)) = (&self.github, &self.here.branch, &self.list) else { return };
        // One that was left for later is as it was.
        if !self.form.as_ref().is_some_and(|form| form.read(cx).branch() == Some(branch)) {
            let base = list.rules.default_branch().unwrap_or("main").to_owned();
            let (github, branch) = (github.clone(), branch.clone());
            let drafts = self.drafts.clone();
            let form = cx.new(|cx| Form::to_open(github, branch, base, drafts, window, cx));
            cx.subscribe_in(&form, window, |this, _, event: &form::Done, window, cx| match event {
                form::Done::Opened(number) => {
                    this.form = None;
                    this.load(cx);
                    this.show(*number, cx);
                }
                form::Done::Reworded | form::Done::Left => this.show_list(window, cx),
            })
            .detach();
            self.form = Some(form);
        }
        self.view = View::New;
        cx.notify();
    }

    /// Brings the pane to another pull request that is opened in it.
    pub fn taken_to(&mut self, content: &PaneContent, cx: &mut Context<Self>) {
        if let PaneContent::PullRequests { number: Some(number) } = content
            && !matches!(self.view, View::Pull(shown) if shown == *number)
        {
            self.view = View::Pull(*number);
            cx.notify();
        }
    }

    /// Tells the daemon what shows, for the tab's name and for when Casterm is opened again.
    fn tell_shown(&self, cx: &mut Context<Self>) {
        let number = if let View::Pull(number) = self.view { Some(number) } else { None };
        let page = number.and_then(|number| self.pages.get(&number));
        let title = match (number, page.and_then(|page| page.read(cx).title())) {
            (Some(number), Some(title)) => format!("#{number} {title}"),
            (Some(number), None) => format!("#{number}"),
            (None, _) => "Pull requests".into(),
        };
        request(Request::Shows { pane: self.pane, content: PaneContent::PullRequests { number }, title }, cx);
    }

    /// Why there is nothing to show, with the way out of it.
    fn render_trouble(&self, trouble: &Trouble, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ink = cx.tones().ink;
        let pane = self.pane;
        let (words, detail, way_out) = match trouble {
            Trouble::Missing => (
                "Pull requests come through gh, GitHub's own command line tool, which is not installed.".into(),
                "Casterm needs no other access to GitHub.".to_owned(),
                Some(
                    pill("install", "Install gh", Pill::Main)
                        .on_click(move |_, _, cx| windows::install("gh", INSTALL, Some(pane), cx)),
                ),
            ),
            Trouble::SignedOut => (
                "gh is not signed in to GitHub.".to_owned(),
                "It asks you how in a terminal, and Casterm sees nothing of it.".to_owned(),
                Some(pill("sign-in", "Sign in", Pill::Main).on_click(cx.listener(|this, _, _, cx| this.sign_in(cx)))),
            ),
            Trouble::Elsewhere => (
                "This repository is not on GitHub.".to_owned(),
                "None of its remotes is one that gh knows.".to_owned(),
                None,
            ),
            Trouble::Said(words) => ("GitHub does not answer as it should.".to_owned(), words.clone(), None),
        };
        let again = pill("again", "Try again", Pill::Soft)
            .on_click(cx.listener(|this, _, window, cx| this.find_repository(window, cx)));
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .p(px(24.0))
            .text_center()
            .child(div().max_w(px(440.0)).child(words))
            .child(div().max_w(px(440.0)).text_color(ink.faint).child(detail))
            .child(h_flex().mt(px(6.0)).gap(px(7.0)).children(way_out).child(again))
    }

    /// Has gh ask the user how they want to sign in, in a terminal beside.
    fn sign_in(&self, cx: &mut Context<Self>) {
        let command = ["gh", "auth", "login"].map(str::to_owned).to_vec();
        let open = OpenIn { command, cwd: Some(self.repo.root.clone()), ..OpenIn::default() };
        request(Request::Split { pane: Some(self.pane), side: Side::Down, whole: false, open }, cx);
    }

    /// The checks of the branch, with the commit they are of.
    fn render_branch(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ink = cx.tones().ink;
        let tip = self.list.as_ref().and_then(|list| list.tip.as_ref());
        let branch = self.here.at_github.as_deref().unwrap_or_default().to_owned();
        v_flex()
            .size_full()
            .child(
                bar()
                    .child(self.render_back(cx))
                    .child(Icon::new(IconName::GitBranch).flex_none().size(px(14.0)).text_color(ink.faint))
                    .child(div().flex_none().child(branch))
                    .children(tip.map(|tip| {
                        let words = tip.headline.clone();
                        div().flex_1().min_w_0().truncate().text_color(ink.faint).child(words)
                    })),
            )
            .children(self.checks.clone().map(|checks| div().flex_1().min_h_0().child(checks)))
    }

    fn render_back(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        icon_button("back", IconName::ArrowLeft, "All pull requests")
            .on_click(cx.listener(|this, _, window, cx| this.show_list(window, cx)))
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_list = matches!(self.view, View::List);
        match event.keystroke.key.as_str() {
            // Out of what is written first, and then of what shows.
            "escape" if !self.focus.is_focused(window) => self.focus.focus(window, cx),
            "escape" if !is_list => self.show_list(window, cx),
            // What is typed into the box is its own.
            _ if !is_list || !self.focus.is_focused(window) => return,
            "down" => self.step(1, cx),
            "up" => self.step(-1, cx),
            "enter" => self.open_chosen(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl KeepsUp for PullsPane {
    fn fresh(&mut self) -> &mut Fresh {
        &mut self.fresh
    }

    fn runs(&self) -> bool {
        let tip = self.list.as_ref().and_then(|list| list.tip.as_ref());
        tip.and_then(|tip| github::worst(&tip.checks)).is_some_and(|state| !state.is_over())
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (Some(github), repo, is_of_past) = (self.github.clone(), self.repo.clone(), self.is_of_past) else {
            return;
        };
        let asked = cx.background_spawn(async move {
            let here = Here::of(&repo)?;
            let list = github.list(here.at_github.as_deref(), is_of_past)?;
            Ok::<_, Trouble>((here, list))
        });
        self._load = cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok((here, list)) => {
                        this.trouble = None;
                        this.take(here, list, cx);
                    }
                    Err(trouble) => this.trouble = Some(trouble),
                }
                this.ask_later(cx);
                cx.notify();
            });
        });
    }
}

impl Focusable for PullsPane {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PullsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.has_moved) {
            self.look_here(cx);
        }
        let content = match (&self.view, &self.trouble) {
            (_, Some(trouble)) if self.github.is_none() => self.render_trouble(&trouble.clone(), cx).into_any_element(),
            (View::Pull(number), _) => {
                let number = *number;
                match self.open(number, window, cx) {
                    Some(page) => page.into_any_element(),
                    None => self.render_waiting(cx).into_any_element(),
                }
            }
            (View::New, _) => div().size_full().children(self.form.clone()).into_any_element(),
            (View::Branch, _) => {
                self.seen(cx);
                self.render_branch(cx).into_any_element()
            }
            (View::List, _) => {
                self.seen(cx);
                self.render_list(cx).into_any_element()
            }
        };
        v_flex()
            .size_full()
            .text_sm()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &Find, window, cx| match this.view {
                View::List => this.find.update(cx, |find, cx| find.focus(window, cx)),
                _ => cx.propagate(),
            }))
            .child(content)
    }
}
