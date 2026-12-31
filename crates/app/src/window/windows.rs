//! The app's windows: which tabs each has, which of them it shows, and which window the user is in.
//!
//! A tab is in one window, and the views of its panes with it: a terminal has one size, and a page or a text that is
//! open twice would be two. The daemon knows of one user and of no windows, so a tab that is new belongs to the window
//! that has the tab before it, which is the one it was opened from.

use std::path::PathBuf;
use std::time::Duration;

use casterm_proto::request::Open;
use casterm_proto::{Event, PaneId, Request, SessionId, State, Tab, TabId, paths};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use super::carry::{self, Carried};
use super::glass::Glass;
use super::hub::{self, Hub, HubEvent, ask, fail, request, state};
use super::island::{Island, ask_which};
use super::kept::{self, Frame, Kept};
use super::screens;
use super::theme;
use super::top;
use super::workspace::Workspace;
use crate::panes::Left;
use crate::panes::database;
use crate::panes::editor::{EditorPane, ask_to_save};

#[derive(Default)]
struct Windows {
    /// The one the user was in last is at the end.
    open: Vec<Shown>,
    /// The tab and the pane the user was in when the windows last followed them.
    user: Option<(TabId, PaneId)>,
    /// The folder the app was opened on, until the daemon is asked for it.
    folder: Option<PathBuf>,
    /// Whether the daemon was asked for the first session. Until its state has it, there being none says nothing.
    awaits_session: bool,
    /// Whether every window that comes back is there, so that none takes the tabs of another.
    are_back: bool,
    /// Where the windows are written down, and how they were the last time.
    file: PathBuf,
    kept: Vec<Kept>,
    /// Writes them down in a moment.
    keeping: Option<Task<()>>,
    /// The pane the user put down in another window, where they go once it is there.
    put: Option<(PaneId, AnyWindowHandle)>,
}

/// How long the windows change before they are written down.
const KEEP_AFTER: Duration = Duration::from_millis(500);

impl Global for Windows {}

#[derive(Clone)]
struct Shown {
    window: AnyWindowHandle,
    workspace: Entity<Workspace>,
    island: Entity<Island>,
    /// The tabs that are in this window, in the order of their sessions.
    tabs: Vec<TabId>,
    /// The one it shows; nothing while it has none.
    place: Option<Place>,
    /// The pane whose tab it is to have.
    awaits: Option<Awaited>,
}

/// A pane that gets a tab for a window, until the state has that.
#[derive(Clone, Copy)]
struct Awaited {
    pane: PaneId,
    /// The tab it is in until then, unless it is new.
    leaves: Option<TabId>,
}

/// Where a window is.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub tab: TabId,
    /// The tab's session, where the window stays when the tab goes.
    pub session: SessionId,
}

impl Place {
    fn at(tab: TabId, state: &State) -> Option<Self> {
        let session = state.sessions.iter().find(|session| session.tab(tab).is_some())?;
        Some(Self { tab, session: session.id })
    }
}

/// Where to go when a tab of a session is gone, of the tabs that were after it and before it: to the next one or else
/// back, and in the same session if that has any left.
pub fn nearest(
    session: SessionId,
    after: impl Iterator<Item = Place>,
    before: impl DoubleEndedIterator<Item = Place>,
) -> Option<Place> {
    let near: Vec<Place> = after.chain(before.rev()).collect();
    near.iter().find(|place| place.session == session).or(near.first()).copied()
}

impl Shown {
    /// Does something with the window, unless it is gone or in the middle of something itself.
    fn update<T>(
        &self,
        cx: &mut App,
        act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> T,
    ) -> Option<T> {
        self.window.update(cx, |_, window, cx| self.workspace.update(cx, |it, cx| act(it, window, cx))).ok()
    }

    /// The pane the user is in when they are in this window.
    fn pane(&self, state: &State) -> Option<PaneId> {
        state.tab(self.place?.tab).map(|tab| tab.active_pane)
    }

    /// Where the window goes when the tab it shows is gone.
    fn nearest(&self, state: &State) -> Option<Place> {
        let gone = self.place?;
        let (before, after) = self.tabs.split_at(self.tabs.iter().position(|tab| *tab == gone.tab)?);
        // It may only be gone from this window.
        let place = |tab: &TabId| Place::at(*tab, state).filter(|place| place.tab != gone.tab);
        nearest(gone.session, after.iter().filter_map(place), before.iter().filter_map(place))
    }
}

impl Windows {
    /// Gives each window its tabs as the daemon has them now, and finds the one it shows. A window without any has
    /// nothing left to show.
    fn settle(&mut self, state: &State) {
        let Some(users) = self.open.len().checked_sub(1) else { return };
        self.give_awaited(state);
        let user = state.focused().and_then(|pane| Some((state.place(pane)?.1, pane)));
        let before = std::mem::replace(&mut self.user, user);
        let went = user.filter(|_| user != before).map(|(tab, _)| tab);
        // The daemon goes on to another tab when the user's closes, which may be one of a window they are not in.
        let closed = before.is_some_and(|(tab, _)| state.tab(tab).is_none());
        let tabs = self.share_out(users, state);
        for (index, (shown, tabs)) in self.open.iter_mut().zip(tabs).enumerate() {
            let went = went.filter(|tab| tabs.contains(tab) && (index == users || !closed));
            let stays = || shown.place.and_then(|place| Place::at(place.tab, state));
            shown.place = went
                .and_then(|tab| Place::at(tab, state))
                .or_else(|| stays().filter(|place| tabs.contains(&place.tab)))
                .or_else(|| shown.nearest(state))
                .or_else(|| Place::at(*tabs.first()?, state));
            shown.tabs = tabs;
        }
    }

    /// Gives each window the tab it waits for, once the state has it.
    fn give_awaited(&mut self, state: &State) {
        for index in 0..self.open.len() {
            let tab = |awaited: &Awaited| state.place(awaited.pane).map(|(_, tab)| tab);
            let is_there = |awaited: &mut Awaited| match tab(awaited) {
                Some(tab) => Some(tab) != awaited.leaves,
                // A state that has given out the pane's id but has no such pane is from after the pane closed.
                None => awaited.pane <= state.last_id,
            };
            if let Some(tab) = self.open[index].awaits.take_if(is_there).as_ref().and_then(tab) {
                self.open.iter_mut().for_each(|shown| shown.tabs.retain(|it| *it != tab));
                self.open[index].tabs.push(tab);
            }
        }
    }

    /// Every window's tabs, in the order of their sessions. A new one goes to the window that has the one before it in
    /// its session, and the first of a session to the window the user is in.
    fn share_out(&self, users: usize, state: &State) -> Vec<Vec<TabId>> {
        let mut shares = vec![Vec::new(); self.open.len()];
        let owner = |tab: &Tab| self.open.iter().position(|shown| shown.tabs.contains(&tab.id));
        for session in &state.sessions {
            let mut near = session.tabs.iter().find_map(owner).unwrap_or(users);
            for tab in &session.tabs {
                near = owner(tab).unwrap_or(near);
                shares[near].push(tab.id);
            }
        }
        shares
    }
}

/// Opens the windows there were when the app quit, as `file` has them, or else one, and has them follow the daemon. The
/// user goes to a folder's session when one is given.
pub fn start(folder: Option<PathBuf>, file: PathBuf, cx: &mut App) {
    let mut kept = kept::read(&file);
    cx.set_global(Windows { folder, file, kept: kept.clone(), ..Windows::default() });
    cx.subscribe(&Hub::of(cx), |_, event, cx| match event {
        HubEvent::State => follow(cx),
        // It knows nothing yet of the colors programs are to have.
        HubEvent::Connected => theme::tell_again(cx),
        HubEvent::Daemon(Event::Ask { id, request }) => answer(*id, request, cx),
        // Said once, where the user sees it.
        event => {
            if let Some(users) = users(cx) {
                users.update(cx, |it, window, cx| it.told(event, window, cx));
            }
        }
    })
    .detach();
    cx.on_app_quit(|cx| {
        keep(cx);
        async {}
    })
    .detach();
    carry::put_back_with_escape(cx);
    let last = kept.pop().unwrap_or_default();
    cx.spawn(async move |cx| {
        for window in kept {
            cx.update(|cx| show(window, None, false, cx)).await;
        }
        cx.update(|cx| show(last, None, true, cx)).await;
        cx.update(|cx| {
            cx.global_mut::<Windows>().are_back = true;
            follow(cx);
        });
    })
    .detach();
}

/// Writes down how the windows are, in a moment, since they may go on changing.
pub fn keep_soon(cx: &mut App) {
    if cx.global::<Windows>().keeping.is_none() {
        let keeping = cx.spawn(async move |cx| {
            cx.background_executor().timer(KEEP_AFTER).await;
            cx.update(keep);
        });
        cx.global_mut::<Windows>().keeping = Some(keeping);
    }
}

/// Writes down how the windows are, for them to come back that way.
fn keep(cx: &mut App) {
    let windows = cx.global_mut::<Windows>();
    windows.keeping = None;
    if !windows.are_back {
        return;
    }
    let kept = windows.open.clone().into_iter().filter_map(|shown| {
        let (frame, bars) = shown.update(cx, |it, window, cx| (Frame::of(window, cx), it.sidebars.bars))?;
        Some(Kept { tabs: shown.tabs, place: shown.place, bars, frame: Some(frame) })
    });
    let kept: Vec<Kept> = kept.collect();
    let windows = cx.global_mut::<Windows>();
    if windows.kept != kept {
        kept::write(&windows.file, &kept);
        windows.kept = kept;
    }
}

/// Opens another window with a new terminal and nothing else, in the folder the user is in. Its sidebars are where they
/// have them in the window they are in, once they call them.
pub fn open_another(cx: &mut App) {
    let users = users(cx);
    let pane = users.as_ref().and_then(|users| users.pane(&state(cx)));
    let bars = users.map(|users| users.workspace.read(cx).sidebars.bars.closed()).unwrap_or_default();
    let opened = ask(Request::new_tab(pane, Open { background: true, ..Open::default() }), cx);
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| match opened {
            Ok(opened) => {
                let awaits = opened["pane"].as_u64().map(|pane| Awaited { pane, leaves: None });
                show(Kept { bars, ..Kept::default() }, awaits, true, cx).detach();
            }
            Err(error) => fail(error, cx),
        });
    })
    .detach();
}

/// Opens a window: one that comes back, or another one for tabs that were elsewhere or for that of a pane which is to get
/// one. Without `focus` the user stays where they are.
fn show(kept: Kept, awaits: Option<Awaited>, focus: bool, cx: &mut App) -> Task<()> {
    let Kept { tabs, place, bars, frame } = kept;
    let (display_id, window_bounds) = match frame {
        Some(frame) => {
            let (display, bounds) = frame.find(cx);
            (display, Some(bounds))
        }
        // As large as the one the user is in, and a little below it to the right.
        None if awaits.is_some() || !tabs.is_empty() => (None, None),
        None => (None, Some(WindowBounds::centered(None, size(px(1440.0), px(900.0)), cx))),
    };
    let options = WindowOptions {
        window_bounds,
        display_id,
        focus,
        window_min_size: Some(size(px(640.0), px(400.0))),
        titlebar: Some(TitlebarOptions {
            title: Some("Casterm".into()),
            appears_transparent: true,
            traffic_light_position: Some(top::WINDOWS_BUTTONS),
        }),
        // The system would take the window by whatever is at the top of it, also by a tab.
        app_owns_titlebar_drag: true,
        window_background: Glass::appearance(),
        ..WindowOptions::default()
    };
    let opened = open_window(options, cx, move |window, cx| {
        let (workspace, window_handle) = (cx.new(|cx| Workspace::new(window, cx)), window.window_handle());
        window.on_window_should_close(cx, move |_, cx| {
            close(window_handle, cx);
            false
        });
        workspace.update(cx, |it, _| it.sidebars.bars = bars);
        #[cfg(all(feature = "driver", target_os = "macos"))]
        super::pictured::show_behind(window);
        let island = workspace.read(cx).island.clone();
        tabs.iter().for_each(|tab| let_go(*tab, cx));
        let shown = Shown { window: window_handle, workspace: workspace.clone(), island, tabs, place, awaits };
        cx.global_mut::<Windows>().open.push(shown);
        // Deferred, since the window cannot be reached before it is made.
        cx.defer(follow);
        workspace
    });
    cx.spawn(async move |_| {
        if let Err(error) = opened.await {
            eprintln!("a window cannot open: {error}");
        }
    })
}

/// The window the user is in, or was in last.
fn users(cx: &App) -> Option<Shown> {
    cx.global::<Windows>().open.last().cloned()
}

/// Whether a window is the one the user is in, or was in last.
pub fn is_users(window: AnyWindowHandle, cx: &App) -> bool {
    cx.global::<Windows>().open.last().is_some_and(|shown| shown.window == window)
}

pub fn island_of(window: AnyWindowHandle, cx: &App) -> Option<Entity<Island>> {
    let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window)?;
    Some(shown.island.clone())
}

/// The tab a window shows.
pub fn tab_of(window: AnyWindowHandle, cx: &App) -> Option<TabId> {
    let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window)?;
    shown.place.map(|place| place.tab)
}

/// The tabs that are in a window.
pub fn tabs_of(window: AnyWindowHandle, cx: &App) -> &[TabId] {
    let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window);
    shown.map_or(&[], |shown| &shown.tabs)
}

/// Takes note of the window the user is in now.
pub fn entered(window: AnyWindowHandle, cx: &mut App) {
    let open = &mut cx.global_mut::<Windows>().open;
    if let Some(at) = open.iter().position(|shown| shown.window == window) {
        open[at..].rotate_left(1);
        // Deferred, since the window is still busy with becoming the active one.
        cx.defer(tell_where);
        keep_soon(cx);
    }
}

/// Tells the daemon where the user is when it thinks they are elsewhere, as after an agent opened something in a window
/// they are not in.
fn tell_where(cx: &mut App) {
    let Some(users) = users(cx) else { return };
    let active = users.window.update(cx, |_, window, _| window.is_window_active()).unwrap_or_default();
    let state = state(cx);
    if let Some(pane) = users.pane(&state).filter(|pane| active && state.focused() != Some(*pane)) {
        hub::focus(pane, cx);
    }
}

/// Takes the user to a pane, in the window that has its tab.
pub fn go_to(pane: PaneId, cx: &mut App) {
    let state = state(cx);
    let place = state.place(pane).map(|(session, tab)| Place { tab, session });
    let open = &mut cx.global_mut::<Windows>().open;
    if let Some(place) = place
        && let Some(at) = open.iter().position(|shown| shown.tabs.contains(&place.tab))
    {
        open[at].place = Some(place);
        if at + 1 < open.len() {
            let window = open[at].window;
            open[at..].rotate_left(1);
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.activate_window())));
        }
    }
    hub::focus(pane, cx);
    // They may be in the pane already, with the keyboard in the files.
    cx.defer(|cx| {
        if let Some(users) = users(cx) {
            let _ = users.update(cx, |it, window, cx| it.focus_pane(window, cx));
        }
    });
}

/// Has the window at a spot hold what is carried out of another one, and the rest of them let go of it. Says whether it is
/// at the pointer there, as one of the tabs.
pub fn carry_over(from: AnyWindowHandle, over: Option<(Carried, Point<Pixels>, f32)>, cx: &mut App) -> bool {
    let (mut over, mut is_held) = (over, false);
    for other in others(from, cx) {
        let there = other.update(cx, |it, window, cx| {
            let there = over.and_then(|(what, at, grip)| Some((what, screens::within(window, at, cx)?, grip)));
            (there.is_some(), it.carry_here(there, cx))
        });
        if let Some((true, held)) = there {
            (over, is_held) = (None, held);
        }
    }
    is_held
}

/// Puts down what was carried out of a window: in the one at that spot, as if it had been picked up there, or else in one
/// of its own.
pub fn put_down(from: AnyWindowHandle, what: Carried, at: Point<Pixels>, cx: &mut App) {
    let is_down = others(from, cx).into_iter().any(|other| {
        let put_down = |it: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>| {
            let is_there = screens::within(window, at, cx).is_some();
            if is_there {
                it.put_down(window, cx);
            }
            is_there
        };
        other.update(cx, put_down).unwrap_or_default()
    });
    if !is_down {
        open_for(what, Some(at), cx);
    }
}

/// The other windows, the one the user was in last first, which is in front.
fn others(window: AnyWindowHandle, cx: &App) -> Vec<Shown> {
    cx.global::<Windows>().open.iter().rev().filter(|shown| shown.window != window).cloned().collect()
}

/// The window the user was in before one.
pub fn before(window: AnyWindowHandle, cx: &App) -> Option<AnyWindowHandle> {
    others(window, cx).first().map(|shown| shown.window)
}

/// Takes the user to a pane once it is in a tab of a window.
pub fn follow_to(pane: PaneId, window: AnyWindowHandle, cx: &mut App) {
    cx.global_mut::<Windows>().put = Some((pane, window));
}

/// Gives a window what was in another one, as a tab, and takes the user there. It goes to a place among the tabs of its
/// session, or stays where it was among them.
pub fn take(what: Carried, index: Option<usize>, window: AnyWindowHandle, cx: &mut App) {
    // Deferred, since the window that has it may be in the middle of a click.
    cx.defer(move |cx| {
        let state = state(cx);
        let Some(pane) = what.pane(&state) else { return };
        follow_to(pane, window, cx);
        let tab = whole_tab(what, &state);
        if let Some(tab) = tab {
            let_go(tab, cx);
        }
        if let Some(shown) = cx.global_mut::<Windows>().open.iter_mut().find(|shown| shown.window == window) {
            shown.tabs.extend(tab);
            shown.awaits = tab.is_none().then(|| Awaited { pane, leaves: what.tab(&state) });
        }
        match (tab, index) {
            (Some(tab), Some(index)) => request(Request::MoveTab { tab, index, session: None }, cx),
            (Some(_), None) => {}
            (None, index) => pane_to_tab(pane, index, cx),
        }
        follow(cx);
    });
}

/// Opens a window for what was in another one, as large as that one. The pointer has it by its tabs where it let go, or
/// else it is a little below the other one.
pub fn open_for(what: Carried, at: Option<Point<Pixels>>, cx: &mut App) {
    cx.defer(move |cx| {
        let state = state(cx);
        let (tab, leaves) = (whole_tab(what, &state), what.tab(&state));
        let open = &cx.global::<Windows>().open;
        let from = open.iter().find(|shown| leaves.is_some_and(|tab| shown.tabs.contains(&tab))).cloned();
        let (Some(from), Some(pane)) = (from, what.pane(&state)) else { return };
        // One that is alone in its window has that for itself already.
        if tab.is_some() && from.tabs.len() == 1 {
            return;
        }
        let as_it_was = |it: &mut Workspace, window: &mut Window, _: &mut Context<Workspace>| {
            // Of one that fills the screen, it is the size it had before.
            (window.window_bounds().get_bounds().size, it.strip.held_at(), it.sidebars.bars.closed())
        };
        let Some((size, by, bars)) = from.update(cx, as_it_was) else { return };
        let frame = at.map(|at| Frame::held(at, by, size, cx));
        let place = tab.and_then(|tab| Place::at(tab, &state));
        let awaits = tab.is_none().then_some(Awaited { pane, leaves });
        show(Kept { tabs: tab.into_iter().collect(), place, bars, frame }, awaits, true, cx).detach();
        if tab.is_none() {
            pane_to_tab(pane, None, cx);
        }
    });
}

/// Moves a pane to a tab of its own, which a window waits for.
fn pane_to_tab(pane: PaneId, index: Option<usize>, cx: &mut App) {
    let moved = ask(Request::PaneToTab { pane, index }, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = moved.await {
            cx.update(|cx| {
                for shown in &mut cx.global_mut::<Windows>().open {
                    shown.awaits = shown.awaits.filter(|awaited| awaited.pane != pane);
                }
                fail(error, cx);
                follow(cx);
            });
        }
    })
    .detach();
}

/// The tab that something is, also a pane that has one for itself.
fn whole_tab(what: Carried, state: &State) -> Option<TabId> {
    let tab = what.tab(state)?;
    let is_whole = |pane| state.tab(tab).is_some_and(|tab| tab.layout.panes() == [pane]);
    match what {
        Carried::Tab(_) => Some(tab),
        Carried::Pane(pane) => is_whole(pane).then_some(tab),
    }
}

/// Takes a tab from the window that has it, which goes to where the user was in it before.
fn let_go(tab: TabId, cx: &mut App) {
    let state = state(cx);
    let open = &cx.global::<Windows>().open;
    let Some(at) = open.iter().position(|shown| shown.tabs.contains(&tab)) else { return };
    let session = state.sessions.iter().find(|session| session.tab(tab).is_some());
    let beneath = session.and_then(|session| open[at].workspace.read(cx).beneath(session, tab, cx)).map(|tab| tab.id);
    let shown = &mut cx.global_mut::<Windows>().open[at];
    if shown.place.is_some_and(|place| place.tab == tab) {
        shown.place = beneath.and_then(|tab| Place::at(tab, &state)).or_else(|| shown.nearest(&state));
    }
    shown.tabs.retain(|it| *it != tab);
}

/// How many files an editor has open besides the one it shows, as far as a window has shown it.
pub fn other_files(pane: PaneId, cx: &App) -> usize {
    let views = cx.global::<Windows>().open.iter().filter_map(|shown| shown.workspace.read(cx).known_view(pane));
    views.filter_map(|view| view.as_a::<EditorPane>()).map(|editor| editor.read(cx).other_files()).max().unwrap_or(0)
}

/// Takes the user to a session, in the window they are in if that has any of it.
pub fn go_to_session(session: SessionId, cx: &mut App) {
    // Deferred, since the window may be in the middle of a key or a click.
    cx.defer(move |cx| {
        if let Some(users) = users(cx) {
            users.update(cx, |it, _, cx| it.go_to_session(session, cx));
        }
    });
}

/// Opens something for the user and takes them there, which may be in another window.
pub fn open(wanted: Request, cx: &mut App) {
    go_to_opened(wanted, cx).detach();
}

/// Opens something, and says whether that worked once the user is there or was told why they are not.
fn go_to_opened(wanted: Request, cx: &mut App) -> Task<bool> {
    let opened = ask(wanted, cx);
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            match &opened {
                Ok(opened) => {
                    if let Some(pane) = opened["pane"].as_u64() {
                        go_to(pane, cx);
                    } else if let Some(session) = opened["session"].as_u64() {
                        go_to_session(session, cx);
                    }
                }
                Err(error) => fail(error, cx),
            }
            opened.is_ok()
        })
    })
}

/// Installs something in a tab of its own, where the user sees what that does.
pub fn install(what: &str, installer: &str, beside: Option<PaneId>, cx: &mut App) {
    let command = vec!["sh".into(), "-c".into(), installer.to_owned()];
    let (name, open) = (Some(format!("Install {what}")), Open { command, ..Open::default() });
    request(Request::NewTab { session: None, name, pane: beside, open }, cx);
    Hub::of(cx).update(cx, |hub, cx| {
        hub.servers.retain(|_, server| server.install.as_deref() != Some(installer));
        cx.notify();
    });
}

/// Brings the windows to what the daemon says now, and closes those with nothing left to show.
fn follow(cx: &mut App) {
    if !Hub::of(cx).read(cx).knows_state || !cx.global::<Windows>().are_back {
        return;
    }
    let state = state(cx);
    let windows = cx.global_mut::<Windows>();
    windows.settle(&state);
    let is_there = |(pane, window): &mut (PaneId, AnyWindowHandle)| {
        let tab = state.place(*pane).map(|(_, tab)| tab);
        let shown = windows.open.iter().find(|shown| shown.window == *window);
        shown.is_none_or(|shown| tab.is_some_and(|tab| shown.tabs.contains(&tab)))
    };
    let put = windows.put.take_if(is_there);
    windows.awaits_session &= state.sessions.is_empty();
    let is_empty = state.sessions.is_empty() && !windows.awaits_session;
    let (open, folder) = (windows.open.clone(), windows.folder.take());

    for shown in &open {
        shown.update(cx, Workspace::follow);
    }
    // Without a session every window is empty, and the last one waits for the next.
    let stays = open.iter().rposition(|shown| shown.place.is_some()).unwrap_or(open.len().saturating_sub(1));
    let is_done = |shown: &Shown| shown.place.is_none() && shown.awaits.is_none();
    for (_, shown) in open.iter().enumerate().filter(|(index, shown)| is_done(shown) && *index != stays) {
        close(shown.window, cx);
    }
    if let Some(folder) = folder.or_else(|| is_empty.then(paths::user_home)) {
        open_first(folder, cx);
    }
    if let Some((pane, _)) = put {
        go_to(pane, cx);
    }
    tell_where(cx);
    keep_soon(cx);
}

/// Opens the session the app starts with, or the user's home when that cannot be.
fn open_first(folder: PathBuf, cx: &mut App) {
    cx.global_mut::<Windows>().awaits_session = true;
    let is_home = folder == paths::user_home();
    let opened = go_to_opened(Request::open_session(folder), cx);
    cx.spawn(async move |cx| {
        if !opened.await {
            cx.update(|cx| {
                cx.global_mut::<Windows>().awaits_session = false;
                if !is_home {
                    follow(cx);
                }
            });
        }
    })
    .detach();
}

/// Takes what the user has in a pane alone from the window that had it, for the one that shows it now.
pub fn take_over(pane: PaneId, window: AnyWindowHandle, cx: &mut App) -> Option<Left> {
    let others = cx.global::<Windows>().open.iter().filter(|shown| shown.window != window);
    let others: Vec<_> = others.map(|shown| shown.workspace.clone()).collect();
    others.into_iter().find_map(|other| other.update(cx, |other, _| other.give_up(pane)))?.leave(cx)
}

/// Does what only a window can.
fn answer(id: u64, asked: &Request, cx: &mut App) {
    if *asked == Request::Raise {
        cx.activate(true);
        if let Some(users) = users(cx) {
            let _ = users.window.update(cx, |_, window, _| window.activate_window());
        }
        return request(Request::Answer { id, result: Ok(serde_json::Value::Null) }, cx);
    }
    // A browser pane does what an agent asks of its page, in the window that has it or else in the user's.
    let Request::Browser { pane: Some(browser), dialog, action } = asked else { return };
    let tab = state(cx).place(*browser).map(|(_, tab)| tab);
    let open = cx.global::<Windows>().open.clone();
    let has = open.iter().find(|shown| shown.workspace.read(cx).has(*browser));
    let owns = open.iter().find(|shown| tab.is_some_and(|tab| shown.tabs.contains(&tab)));
    let answer = has.or(owns).or(open.last()).and_then(|window| {
        window.update(cx, |it, window, cx| it.answer(*browser, action.clone(), dialog.clone(), window, cx))
    });
    let answer = answer.unwrap_or_else(|| Task::ready(Err("no window can show the page".into())));
    cx.spawn(async move |cx| {
        let result = answer.await;
        cx.update(|cx| request(Request::Answer { id, result }, cx));
    })
    .detach();
}

/// Closes a window, and quits with the last one. Everything in it goes on: its tabs, with what the user has in them
/// alone, go to the window they were in before.
pub fn close(window: AnyWindowHandle, cx: &mut App) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let open = &mut cx.global_mut::<Windows>().open;
        let Some(at) = open.iter().position(|shown| shown.window == window) else { return };
        if open.len() == 1 {
            return quit(cx);
        }
        let closing = open.remove(at);
        if let Some(next) = open.last_mut() {
            next.tabs.extend(closing.tabs);
        }
        let left = closing.workspace.update(cx, Workspace::leave);
        if let Some(next) = users(cx) {
            next.update(cx, |it, window, cx| {
                left.into_iter().for_each(|(pane, left)| it.receive(pane, left, window, cx));
            });
        }
        let _ = window.update(cx, |_, window, _| window.remove_window());
        follow(cx);
    });
}

/// Closes the window the user is in.
pub fn close_users(cx: &mut App) {
    if let Some(users) = users(cx) {
        close(users.window, cx);
    }
}

/// Quits. The daemon keeps every program running.
pub fn quit(cx: &mut App) {
    end(|cx| cx.quit(), cx);
}

/// Quits, and ends the daemon with every program in it once the user has said so.
pub fn quit_all(cx: &mut App) {
    let detail = "What runs in your terminals ends, agents included. When you open Casterm again, your sessions come \
                  back and agents pick up their conversations.";
    let question = "End every program and quit?".to_owned();
    once_agreed(question, detail, &["End them and quit"], |cx| end(end_daemon, cx), cx);
}

/// Does something the user may not mean, once they have said that they do.
pub fn once_agreed(
    question: String,
    detail: impl Into<SharedString> + 'static,
    yes: &'static [&'static str; 1],
    act: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    let ask = move |window: &mut Window, cx: &mut App| ask_which(question, detail, yes, window, cx);
    let then = |answer: Option<usize>, cx: &mut App| {
        if answer.is_some() {
            act(cx);
        }
    };
    ask_user(ask, then, cx);
}

/// Quits or restarts, once the user has said what becomes of text that cannot be saved.
pub fn end(act: fn(&mut App), cx: &mut App) {
    once_settled(|_| true, act, cx);
}

/// Does something that takes panes away, once the user has let go of changes to rows in them, and the text in them is
/// saved or the user has said what becomes of what cannot be.
pub fn once_settled(goes: impl Fn(PaneId) -> bool + 'static, act: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let open = cx.global::<Windows>().open.clone();
        match open.iter().map(|shown| shown.workspace.read(cx).unapplied(&goes, cx)).sum() {
            0 => once_saved(goes, act, cx),
            rows => {
                let then = |cx: &mut App| once_saved(goes, act, cx);
                once_agreed(database::drops(rows), database::ONLY_HERE, &database::DROP, then, cx);
            }
        }
    });
}

fn once_saved(goes: impl Fn(PaneId) -> bool + 'static, act: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let open = cx.global::<Windows>().open.clone();
        let unsaved = open.iter().filter_map(|shown| shown.update(cx, |it, window, cx| it.save(&goes, window, cx)));
        let (editors, files): (Vec<_>, Vec<_>) = unsaved.flatten().unzip();
        if editors.is_empty() {
            return act(cx);
        }
        let files = files.concat().join(", ");
        let then = move |save: Option<bool>, cx: &mut App| {
            let Some(save) = save else { return };
            if !save || editors.iter().all(|editor| editor.update(cx, |editor, cx| editor.save_anyway(cx))) {
                act(cx);
            }
        };
        ask_user(move |window, cx| ask_to_save(&files, window, cx), then, cx);
    });
}

/// Asks the user something in the window they are in, which comes forward should it be minimized, and goes on with their
/// answer.
pub fn ask_user<T: 'static, A: Future<Output = T> + 'static>(
    ask: impl FnOnce(&mut Window, &mut App) -> A + 'static,
    then: impl FnOnce(T, &mut App) + 'static,
    cx: &mut App,
) {
    // Deferred, since a window in the middle of a click cannot be reached.
    cx.defer(move |cx| {
        let Some(users) = users(cx) else { return };
        let asked = users.window.update(cx, |_, window, cx| {
            window.activate_window();
            ask(window, cx)
        });
        let Ok(answer) = asked else { return };
        cx.spawn(async move |cx| {
            let answer = answer.await;
            cx.update(|cx| then(answer, cx));
        })
        .detach();
    });
}

/// Quits as soon as the daemon has ended.
fn end_daemon(cx: &mut App) {
    let ended = ask(Request::Shutdown, cx);
    cx.spawn(async move |cx| {
        // A daemon that is gone before its answer arrives has ended as well.
        let _ = ended.await;
        cx.update(|cx| {
            // Or the window would start another one.
            Hub::of(cx).update(cx, |hub, _| hub.disconnect());
            cx.quit();
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    use casterm_proto::database::{Cell, Column, Database, Engine, RowColumn, Rows, Source, Table};
    use casterm_proto::debugger::{Breakpoint, DebuggerState};
    use casterm_proto::event::Envelope;
    use casterm_proto::http::Which;
    use casterm_proto::request::{Data, Debugging, Exchanging};
    use casterm_proto::{
        Agent, AgentState, Ask, Event, Pane, PaneContent, PaneId, Reply, Request, Session, Side, State, TabId, paths,
    };
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{
        AnyWindowHandle, App, Bounds, Context, ElementId, Entity, Modifiers, MouseButton, Pixels, Point,
        TestAppContext, VisualTestContext, Window, point, px, size,
    };
    use serde_json::{Value, json};

    use super::{Windows, close, go_to, start, tab_of, tabs_of, users};
    use crate::panes::editor::EditorPane;
    use crate::window::config::Config;
    use crate::window::hub::{FromDaemon, Hub};
    use crate::window::island::ask_before_loss;
    use crate::window::sidebar::{Bar, Edge};
    use crate::window::text_scale::TextScale;
    use crate::window::tiles::GAP;
    use crate::window::workspace::Workspace;
    use crate::window::{commands, take_app_commands, theme};

    /// Windows on a daemon that has sessions, tabs and panes, and runs nothing in them.
    struct Desk {
        cx: TestAppContext,
        state: State,
        asked: flume::Receiver<Envelope>,
        says: flume::Sender<FromDaemon>,
        /// Where the windows are written down.
        folder: tempfile::TempDir,
        /// Whether the state goes out before the answer to what changed it, as it may.
        state_first: bool,
        /// The agents that were answered.
        replied: Vec<PaneId>,
        /// What runs in panes.
        running: HashMap<PaneId, String>,
        /// Whether the computer is connected to Tailscale.
        has_tailscale: bool,
        /// How remote control was turned on.
        turned_on: Vec<Request>,
        /// Which tests and breakpoints were asked for.
        tried: Vec<Request>,
        breakpoints: Vec<Breakpoint>,
        /// What language servers say of where any name is defined, or why they cannot.
        defined: Result<Value, String>,
    }

    impl Desk {
        /// Opens the app on two sessions: 1 with the tabs 11 and 12, of the panes 110 and 120, and 2 with 21, of 210.
        fn new() -> Self {
            let session = |id| {
                let name = format!("session {id}");
                Session {
                    id,
                    name,
                    root: "/".into(),
                    mark: Default::default(),
                    tabs: Vec::new(),
                    active_tab: 0,
                    been: Vec::new(),
                    branch: None,
                }
            };
            let mut state = State { sessions: vec![session(1), session(2)], active_session: 1, ..State::default() };
            for (session, tab, pane) in [(1, 11, 110), (1, 12, 120), (2, 21, 210)] {
                add_pane(&mut state, pane, PaneContent::Debug);
                state.last_id = tab - 1;
                state.add_tab(session, None, None, pane).unwrap();
            }
            state.last_id = 1000;
            let mut desk = Self::open(state, tempfile::tempdir().unwrap(), None);
            desk.activate(0);
            desk
        }

        /// Quits the app and opens it again, after what happened in the daemon meanwhile.
        fn reopen(self, meanwhile: impl FnOnce(&mut State)) -> Self {
            self.cx.quit();
            let mut state = self.state;
            meanwhile(&mut state);
            Self::open(state, self.folder, None)
        }

        /// A desk with two windows: the one of [`Desk::new`], which is small and where the user is, and one with its tab 12,
        /// which was carried out of it to the right and lies in part over it. Gives where that is, seen from the first.
        fn with_two() -> (Self, Bounds<Pixels>) {
            let mut desk = Self::new();
            desk.cx.simulate_window_resize(desk.windows()[0], size(px(1100.0), px(600.0)));
            let (tab, out) = (desk.bounds(("tab", 12u64)).center(), point(px(1200.0), px(60.0)));
            desk.pull(tab, &[out]);
            desk.let_go(out);
            desk.activate(1);
            assert_eq!((desk.own(0), desk.own(1), desk.state.focused()), (vec![11, 21], vec![12], Some(120)));
            let [own, other] = [0, 1].map(|at| desk.within(at, |_, window, _| window.bounds()));
            assert!((out.y - (other.origin - own.origin).y).abs() < px(40.0), "the pointer has it by its top");
            desk.activate(0);
            (desk, Bounds::new(other.origin - own.origin, other.size))
        }

        /// Opens the app, on a project when one is given.
        fn open(state: State, folder: tempfile::TempDir, project: Option<PathBuf>) -> Self {
            let cx = TestAppContext::single();
            let file = folder.path().join("windows.json");
            let ((requests, asked), (says, received)) = (flume::unbounded(), flume::unbounded());
            cx.update(|cx| {
                gpui_kit::init(cx);
                let config = Config::default();
                cx.set_global(TextScale::default());
                cx.set_global(config.clone());
                commands::bind(&config, cx);
                Hub::listen(requests, received, cx);
                theme::read(cx);
                theme::apply(&config, None, cx);
                take_app_commands(cx);
                start(project, file, cx);
            });
            let mut desk = Self {
                cx,
                state,
                asked,
                says,
                folder,
                state_first: false,
                replied: Vec::new(),
                running: HashMap::new(),
                has_tailscale: false,
                turned_on: Vec::new(),
                tried: Vec::new(),
                breakpoints: Vec::new(),
                defined: Ok(Value::Null),
            };
            // Or the windows take it for one that is away, as soon as the test has run for a moment.
            desk.says.send(FromDaemon::Connected).unwrap();
            desk.tell();
            desk.cx.run_until_parked();
            // The daemon may say it again before it hears what the windows want.
            desk.tell();
            desk.settle();
            desk
        }

        /// Says what the state is now, as the daemon does whenever it changed.
        fn tell(&self) {
            let event = Box::new(Event::State(self.state.clone()));
            self.says.send(FromDaemon::Reply(Reply::Event { event })).unwrap();
        }

        /// Lets the windows and the daemon talk until neither has anything more to say.
        fn settle(&mut self) {
            for _ in 0..50 {
                self.cx.run_until_parked();
                let asked: Vec<Envelope> = self.asked.drain().collect();
                if asked.is_empty() {
                    return;
                }
                for Envelope { id, request } in asked {
                    let reply = match request {
                        Request::OpenSession { path, .. } if path == Path::new("/gone") => {
                            Reply::Error { id, error: "no such folder".into() }
                        }
                        Request::Lsp { lsp, .. } if lsp == "textDocument/definition" => match self.defined.clone() {
                            Ok(result) => Reply::Result { id, result },
                            Err(error) => Reply::Error { id, error },
                        },
                        request => Reply::Result { id, result: self.act(request) },
                    };
                    if self.state_first {
                        self.tell();
                    }
                    self.says.send(FromDaemon::Reply(reply)).unwrap();
                }
                // An answer comes before the state it is about, and the windows may act on it alone.
                self.cx.run_until_parked();
                self.tell();
            }
            panic!("the windows and the daemon never agree where the user is");
        }

        fn act(&mut self, request: Request) -> Value {
            let state = &mut self.state;
            match request {
                Request::Focus { pane } => state.focus(pane).unwrap(),
                Request::NewTab { pane, open, .. } => {
                    let id = state.next_id();
                    add_pane(state, id, PaneContent::Debug);
                    let (session, tab) = state.place(pane.unwrap()).unwrap();
                    state.add_tab(session, Some(tab), None, id).unwrap();
                    if !open.background {
                        state.focus(id).unwrap();
                    }
                    return json!({ "pane": id });
                }
                Request::Split { pane, side, .. } => {
                    let id = state.next_id();
                    add_pane(state, id, PaneContent::Debug);
                    state.put_beside(pane.unwrap(), side, id).unwrap().active_pane = id;
                }
                Request::PaneToTab { pane, index } => state.pane_to_tab(pane, index).unwrap(),
                Request::TabToPane { tab, target, side } => state.tab_to_pane(tab, target, side).unwrap(),
                Request::MovePane { pane, target, side } => state.move_pane(pane, target, side).unwrap(),
                Request::Resize { tab, path, index, share } => {
                    assert!(state.tab_mut(tab).unwrap().layout.resize(&path, index, share));
                }
                Request::MoveTab { tab, index, session } => state.move_tab(tab, index, session).unwrap(),
                Request::Running { panes } => {
                    return json!(panes.iter().map(|pane| self.running.get(pane)).collect::<Vec<_>>());
                }
                Request::Close { pane: Some(pane) } => {
                    state.take_out(pane);
                    state.panes.remove(&pane);
                }
                Request::CloseTab { tab } => {
                    let panes = state.tab(tab).unwrap().layout.panes();
                    panes.iter().for_each(|pane| drop(state.panes.remove(pane)));
                    state.remove_tab(tab);
                }
                Request::CloseSession { session } => state.remove_session(session),
                Request::Remote | Request::RemoteOn { .. } => {
                    if request != Request::Remote {
                        self.turned_on.push(request);
                    }
                    let is_on = !self.turned_on.is_empty();
                    let code: &[&str] = if is_on { &["1"] } else { &[] };
                    return json!({ "on": is_on, "code": code, "tailscale": self.has_tailscale });
                }
                Request::Reply { pane, .. } => {
                    self.replied.push(pane);
                    if let Some(agent) = &mut state.panes.get_mut(&pane).unwrap().agent {
                        agent.ask = None;
                    }
                }
                Request::Shows { pane, content, title } => {
                    let pane = state.panes.get_mut(&pane).unwrap();
                    (pane.content, pane.title) = (content, title);
                }
                Request::Data { action, .. } => return database(&action),
                Request::Test { .. } => self.tried.push(request),
                Request::Exchange { action: Exchanging::Send { .. }, .. } => self.tried.push(request),
                Request::Debug { action: Debugging::Break { path, line, condition, log }, .. } => {
                    self.breakpoints.retain(|it| it.line != line);
                    let words = String::new();
                    self.breakpoints.push(Breakpoint { path, line, words, condition, log, verified: true });
                    let state = DebuggerState { breakpoints: self.breakpoints.clone(), ..DebuggerState::default() };
                    let event = Box::new(Event::Debugger(state));
                    self.says.send(FromDaemon::Reply(Reply::Event { event })).unwrap();
                }
                Request::OpenSession { path, new, .. } => {
                    if let Some(known) = state.sessions.iter().find(|session| !new && session.root == path) {
                        return json!({ "session": known.id });
                    }
                    let (id, pane) = (state.next_id(), state.next_id());
                    let session = Session {
                        id,
                        name: "new".into(),
                        root: path,
                        mark: Default::default(),
                        tabs: Vec::new(),
                        active_tab: 0,
                        been: Vec::new(),
                        branch: None,
                    };
                    state.sessions.push(session);
                    add_pane(state, pane, PaneContent::Debug);
                    state.add_tab(id, None, None, pane).unwrap();
                    state.focus(pane).unwrap();
                    return json!({ "session": id });
                }
                _ => {}
            }
            Value::Null
        }

        /// Does something as the user or an agent, and lets everybody take note of it.
        fn act_as(&mut self, act: impl FnOnce(&mut App)) {
            self.cx.update(act);
            self.settle();
        }

        /// Lets time pass, with what moves in it.
        fn pass(&mut self, time: Duration) {
            const FRAME: Duration = Duration::from_millis(16);
            for _ in 0..time.div_duration_f32(FRAME) as usize {
                self.cx.executor().advance_clock(FRAME);
                for window in self.windows() {
                    let _ = self.cx.update(|cx| window.update(cx, |_, window, cx| window.simulate_next_frame(cx)));
                }
                self.settle();
            }
        }

        fn change(&mut self, change: impl FnOnce(&mut State)) {
            change(&mut self.state);
            self.tell();
            self.settle();
        }

        fn windows(&self) -> Vec<AnyWindowHandle> {
            self.cx.windows()
        }

        /// Presses keys in the window the user is in.
        fn press(&mut self, keys: &str) {
            let window = self.windows()[self.users()];
            self.cx.simulate_keystrokes(window, keys);
            self.settle();
        }

        /// Moves the pointer to a place in the first window, and rests there.
        fn point(&mut self, at: Point<Pixels>) {
            let mut cx = VisualTestContext::from_window(self.windows()[0], &self.cx);
            cx.simulate_mouse_move(at, None, Modifiers::default());
            self.pass(Duration::from_secs(1));
        }

        fn click(&mut self, at: Point<Pixels>) {
            self.click_with(Modifiers::default(), at);
        }

        fn click_with(&mut self, held: Modifiers, at: Point<Pixels>) {
            VisualTestContext::from_window(self.windows()[0], &self.cx).simulate_click(at, held);
            self.settle();
        }

        /// Takes what is at a place in the first window along to others, and holds it there.
        fn pull(&mut self, from: Point<Pixels>, to: &[Point<Pixels>]) {
            let (window, none) = (self.windows()[0], Modifiers::default());
            VisualTestContext::from_window(window, &self.cx).simulate_mouse_down(from, MouseButton::Left, none);
            for at in to {
                // As a hand does, which gets there in more than one step.
                [0.02, 0.9, 1.0].into_iter().for_each(|by| self.pull_on(from + (*at - from) * by));
            }
        }

        /// Moves what is held in the first window to another place.
        fn pull_on(&mut self, at: Point<Pixels>) {
            let mut cx = VisualTestContext::from_window(self.windows()[0], &self.cx);
            cx.simulate_mouse_move(at, MouseButton::Left, Modifiers::default());
            self.settle();
        }

        fn let_go(&mut self, at: Point<Pixels>) {
            let mut cx = VisualTestContext::from_window(self.windows()[0], &self.cx);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            self.settle();
        }

        /// Where something with an id is in the first window, once nothing moves there.
        fn bounds(&mut self, id: impl Into<ElementId>) -> Bounds<Pixels> {
            self.bounds_in(0, id)
        }

        fn bounds_in(&mut self, window: usize, id: impl Into<ElementId>) -> Bounds<Pixels> {
            self.pass(Duration::from_secs(1));
            let id = id.into();
            self.within(window, |_, window, _| window.find(id).bounds())
        }

        /// The panes of each tab of a session.
        fn panes(&self, session: u64) -> Vec<Vec<PaneId>> {
            self.state.session(session).unwrap().tabs.iter().map(|tab| tab.layout.panes()).collect()
        }

        /// Presses keys that close something, and says that this is meant.
        fn close(&mut self, keys: &str) {
            self.press(keys);
            self.agree();
        }

        /// Takes the first answer to a question, once it can have been read.
        fn agree(&mut self) {
            assert!(self.asks(), "nothing is asked");
            self.pass(Duration::from_secs(1));
            self.press("enter");
        }

        /// Whether the user is asked something, or has opened something else in the island, in the window they are in.
        fn asks(&mut self) -> bool {
            let users = self.users();
            self.within(users, |it, _, cx| it.island.read(cx).is_open())
        }

        fn activate(&mut self, window: usize) {
            let window = self.windows()[window];
            self.act_as(|cx| window.update(cx, |_, window, _| window.activate_window()).unwrap());
        }

        /// The tab each window shows, in the order they opened.
        fn tabs(&self) -> Vec<TabId> {
            self.windows().into_iter().map(|window| self.cx.read(|cx| tab_of(window, cx)).unwrap()).collect()
        }

        /// The tabs that are in a window.
        fn own(&self, window: usize) -> Vec<TabId> {
            let window = self.windows()[window];
            self.cx.read(|cx| tabs_of(window, cx).to_vec())
        }

        /// The window the user is in, by the order they opened in.
        fn users(&self) -> usize {
            let active = self.cx.read(App::active_window).unwrap();
            assert_eq!(self.cx.read(|cx| users(cx).unwrap().window), active);
            self.windows().iter().position(|window| *window == active).unwrap()
        }

        /// Does something with a window's root.
        fn within<T>(
            &mut self,
            window: usize,
            act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> T,
        ) -> T {
            let window = self.windows()[window];
            let done = self.cx.update(|cx| {
                let shown = cx.global::<Windows>().open.iter().find(|shown| shown.window == window).cloned();
                shown.unwrap().update(cx, act).unwrap()
            });
            self.settle();
            done
        }

        fn editor(&mut self, window: usize, pane: PaneId) -> Entity<EditorPane> {
            self.within(window, |it, window, cx| it.pane_view(pane, window, cx).unwrap().as_a().unwrap())
        }
    }

    fn add_pane(state: &mut State, id: PaneId, content: PaneContent) {
        let pane = Pane { id, content, title: format!("pane {id}"), cwd: "/".into(), agent: None, exited: None };
        state.panes.insert(id, pane);
    }

    /// What a database answers that has one table with one row.
    fn database(action: &Data) -> Value {
        let database = Database {
            name: "shop".into(),
            engine: Engine::Sqlite,
            address: "shop.db".into(),
            from: vec!["shop.db".into()],
            is_open_to_agents: false,
        };
        let column = |name: &str, is_key| Column {
            name: name.into(),
            kind: "text".into(),
            is_nullable: false,
            is_key,
            is_given: false,
            refers_to: None,
        };
        let (schema, name) = ("main".to_owned(), "users".to_owned());
        let shown = |name: &str| RowColumn { name: name.into(), kind: "text".into() };
        match action {
            Data::List => json!([database]),
            Data::Tables { .. } => {
                let columns = vec![column("id", true), column("name", false)];
                json!([Table { schema, name, is_view: false, columns }])
            }
            Data::Run { .. } => json!(Rows {
                columns: vec![shown("id"), shown("name")],
                rows: vec![vec![Cell::Text("1".into()), Cell::Text("Ana".into())]],
                source: Some(Source { schema, table: name, columns: vec![Some("id".into()), Some("name".into())] }),
                ..Rows::default()
            }),
            _ => Value::Null,
        }
    }

    /// An agent that waits for a yes or a no.
    fn asks(question: &str) -> Agent {
        Agent {
            name: "claude".into(),
            state: AgentState::Blocked,
            message: None,
            ask: Some(Ask { question: question.into(), detail: None, answers: vec!["Yes".into(), "No".into()] }),
            progress: None,
            since: 0,
            resume: None,
        }
    }

    #[test]
    fn the_app_opens_on_a_project_and_nothing_else() {
        let desk = Desk::open(State::default(), tempfile::tempdir().unwrap(), Some("/project".into()));
        let roots: Vec<_> = desk.state.sessions.iter().map(|session| session.root.clone()).collect();
        assert_eq!(roots, [Path::new("/project")]);
        let desk = Desk::open(State::default(), tempfile::tempdir().unwrap(), None);
        assert_eq!(desk.state.sessions.len(), 1);
        // One that is not there leaves the user at home.
        let desk = Desk::open(State::default(), tempfile::tempdir().unwrap(), Some("/gone".into()));
        assert_eq!(desk.state.sessions.len(), 1);
        assert_ne!(desk.state.sessions[0].root, Path::new("/gone"));
    }

    #[test]
    fn a_title_and_a_question_of_several_lines_are_drawn() {
        let mut desk = Desk::new();
        desk.change(|state| {
            for id in [110, 210] {
                let pane = state.panes.get_mut(&id).unwrap();
                pane.title = "claude 'Fix the menu\n\nIt jumps on a phone'".into();
                pane.agent = Some(asks("Run this?\nIt takes a while"));
            }
        });
        desk.press("cmd-\\");
        assert_eq!(desk.windows().len(), 1);
    }

    #[test]
    fn a_new_session_at_home_is_new_though_one_is_there() {
        let mut desk = Desk::new();
        desk.press("cmd-alt-o enter");
        let first = desk.tabs();
        desk.press("cmd-alt-1 cmd-alt-o enter");
        let at_home = desk.state.sessions.iter().filter(|session| session.root == paths::user_home());
        assert_eq!(at_home.count(), 2);
        assert_ne!(desk.tabs(), first);
        assert_eq!(desk.tabs(), [desk.state.last_id]);

        // A project has one session, which choosing it goes to.
        for _ in 0..2 {
            desk.press("cmd-alt-o");
            desk.cx.simulate_input(desk.windows()[0], "/usr");
            desk.settle();
            desk.press("enter");
        }
        assert_eq!(desk.state.sessions.iter().filter(|session| session.root == Path::new("/usr")).count(), 1);
    }

    #[test]
    fn a_new_window_has_a_new_tab_alone_and_closes_with_its_last() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        let (pane, own) = (desk.state.last_id - 1, desk.state.last_id);
        assert_eq!((desk.own(0), desk.own(1)), (vec![11, 12, 21], vec![own]));
        assert_eq!(desk.tabs(), [11, own]);
        assert_eq!(desk.within(1, |it, _, cx| it.sessions(&super::state(cx), cx).len()), 1);
        desk.activate(1);
        assert_eq!((desk.state.focused(), desk.users()), (Some(pane), 1));

        // Its tabs are counted and gone around by themselves, and so are the other window's.
        desk.press("ctrl-tab");
        assert_eq!(desk.tabs(), [11, own]);
        desk.press("cmd-t");
        let second = desk.state.last_id;
        assert_eq!((desk.own(1), desk.tabs()), (vec![own, second], vec![11, second]));
        desk.press("cmd-1");
        assert_eq!(desk.tabs(), [11, own]);
        desk.press("ctrl-tab ctrl-tab ctrl-tab");
        assert_eq!(desk.tabs(), [11, second]);
        desk.activate(0);
        desk.press("cmd-2");
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![12, second], Some(120)));
        desk.press("ctrl-tab");
        assert_eq!(desk.tabs(), [11, second]);

        // The daemon goes on to a tab of the other window, which stays where it is.
        desk.activate(1);
        desk.close("cmd-w");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, own], 1));
        desk.close("cmd-w");
        assert_eq!(desk.tabs(), [11]);
        // The last window stays, and goes on to what there is.
        desk.activate(0);
        desk.close("cmd-w");
        desk.close("cmd-w");
        assert_eq!(desk.tabs(), [21]);
    }

    #[test]
    fn a_new_window_gets_its_tab_though_the_state_has_it_before() {
        let mut desk = Desk::new();
        desk.state_first = true;
        desk.press("cmd-n");
        assert_eq!((desk.own(0), desk.own(1)), (vec![11, 12, 21], vec![desk.state.last_id]));
    }

    #[test]
    fn the_user_goes_to_the_window_that_has_a_pane() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let own = desk.tabs()[1];
        desk.act_as(|cx| go_to(210, cx));
        assert_eq!((desk.tabs(), desk.users(), desk.state.focused()), (vec![21, own], 0, Some(210)));
        // A session that is in both windows is gone to in the one the user is in.
        desk.press("cmd-alt-1");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, own], 0));
        desk.activate(1);
        desk.press("cmd-alt-2 cmd-alt-]");
        assert_eq!((desk.tabs(), desk.users()), (vec![11, own], 1));
    }

    #[test]
    fn closing_a_window_leaves_its_tabs_to_the_other_one() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let (window, own) = (desk.windows()[1], desk.tabs()[1]);
        desk.act_as(|cx| close(window, cx));
        assert_eq!((desk.tabs(), desk.own(0)), (vec![11], vec![11, own, 12, 21]));
    }

    #[test]
    fn the_windows_come_back_as_they_were() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        desk.press("cmd-t");
        desk.press("cmd-1");
        let (tabs, own) = (desk.tabs(), desk.own(1));
        desk.press("cmd-\\");
        let small = size(px(700.0), px(500.0));
        desk.within(1, |_, window, _| window.resize(small));
        // The other one is the one the user is in last, and so opens last.
        desk.activate(0);
        let sizes = |desk: &mut Desk| [0, 1].map(|at| desk.within(at, |_, window, _| window.bounds().size));
        let were = sizes(&mut desk);
        assert_eq!(were[1], small);

        let mut desk = desk.reopen(|_| ());
        assert_eq!((desk.tabs(), desk.own(0)), (vec![tabs[1], tabs[0]], own.clone()));
        assert_eq!(sizes(&mut desk), [were[1], were[0]]);
        let sessions = |desk: &mut Desk, at| desk.within(at, |it, _, _| it.sidebars.bars.is_open(Bar::Sessions));
        assert_eq!([0, 1].map(|at| sessions(&mut desk, at)), [true, false]);
        desk.activate(1);
        assert_eq!((desk.users(), desk.state.focused()), (1, Some(110)));

        // Of what changed while the app was closed, each window takes its part, and one with nothing left stays away.
        let mut desk = desk.reopen(|state| {
            own.iter().for_each(|tab| state.remove_tab(*tab));
            state.remove_tab(11);
            add_pane(state, 220, PaneContent::Debug);
            state.add_tab(2, None, None, 220).unwrap();
        });
        assert_eq!((desk.tabs(), desk.own(0)), (vec![12], vec![12, 21, desk.state.last_id]));
        assert!(!sessions(&mut desk, 0));
    }

    #[test]
    fn closing_a_session_leaves_what_another_window_has_of_it() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let (window, own) = (desk.windows()[0], desk.tabs()[1]);
        desk.activate(0);
        desk.cx.dispatch_action(window, commands::CloseSession);
        desk.settle();
        desk.agree();
        assert_eq!((desk.own(0), desk.own(1)), (vec![21], vec![own]));
    }

    #[test]
    fn nothing_closes_that_the_user_does_not_mean_to_close() {
        let mut desk = Desk::new();
        let shell = PaneContent::Terminal { command: Vec::new(), run: None, env: Default::default() };
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = shell);
        desk.running.insert(120, "cargo".into());
        let close = |desk: &mut Desk| {
            desk.within(0, |it, _, cx| it.close(Request::CloseTab { tab: 12 }, cx));
            desk.settle();
        };
        close(&mut desk);
        assert!(desk.asks());
        desk.press("escape");
        assert_eq!((desk.asks(), desk.own(0)), (false, vec![11, 12, 21]));

        // Whoever goes on typing into what was there has not read the question.
        close(&mut desk);
        desk.pass(Duration::from_secs(1));
        desk.press("l s enter enter");
        assert_eq!((desk.asks(), desk.own(0)), (true, vec![11, 12, 21]));
        desk.agree();
        assert_eq!((desk.asks(), desk.own(0)), (false, vec![11, 21]));

        // A tool is asked about too, by whichever way it closes.
        for keys in ["cmd-w", "cmd-shift-w"] {
            desk.press(keys);
            assert_eq!((desk.asks(), desk.own(0)), (true, vec![11, 21]), "{keys}");
            desk.press("escape");
        }
    }

    #[test]
    fn enter_leaves_what_would_be_gone_for_good() {
        let mut desk = Desk::new();
        let mut answer = |keys: &str| {
            let said = Rc::new(std::cell::Cell::new(None));
            let heard = said.clone();
            desk.within(0, |_, window, cx| {
                let asked = ask_before_loss("Delete it?".into(), String::new(), &["Delete for good"], window, cx);
                cx.spawn(async move |_, _| heard.set(Some(asked.await))).detach();
            });
            desk.pass(Duration::from_secs(1));
            desk.press(keys);
            said.get()
        };
        assert_eq!(
            [answer("enter"), answer("tab enter"), answer("left enter")],
            [Some(None), Some(Some(0)), Some(Some(0))]
        );
    }

    #[test]
    fn a_terminal_at_rest_closes_at_once() {
        let mut desk = Desk::new();
        let shell = PaneContent::Terminal { command: Vec::new(), run: None, env: Default::default() };
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = shell);
        desk.within(0, |it, _, cx| it.close(Request::CloseTab { tab: 12 }, cx));
        desk.settle();
        assert_eq!((desk.asks(), desk.own(0)), (false, vec![11, 21]));
    }

    #[test]
    fn the_last_file_of_an_editor_closes_its_pane_and_is_asked_about() {
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (folder.path().join("one.txt"), folder.path().join("two.txt"));
        std::fs::write(&one, "one\n").unwrap();
        std::fs::write(&two, "two\n").unwrap();
        let mut desk = Desk::new();
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = PaneContent::Editor { path: one.clone() });
        desk.press("cmd-2");
        let editor = desk.editor(0, 120);
        desk.within(0, |_, window, cx| editor.update(cx, |editor, cx| editor.show(&two, window, cx)));
        desk.press("cmd-w");
        assert_eq!((desk.asks(), desk.own(0)), (false, vec![11, 12, 21]));
        assert_eq!(desk.cx.read(|cx| editor.read(cx).texts(cx).len()), 1);
        desk.close("cmd-w");
        assert_eq!(desk.own(0), [11, 21]);
    }

    #[test]
    fn the_files_take_the_keyboard_and_give_it_back() {
        let mut desk = Desk::new();
        let focused = |desk: &mut Desk| desk.within(0, |_, window, cx| window.focused(cx));
        let files = |desk: &mut Desk| desk.within(0, |it, _, _| it.sidebars.bars.is_open(Bar::Files));
        let before = focused(&mut desk);
        assert!(!files(&mut desk));
        // What closes a pane closes only them while the keyboard is there.
        for (closes, stays) in [("cmd-shift-e", false), ("cmd-w", false), ("escape", true)] {
            desk.press("cmd-shift-e");
            assert!(files(&mut desk) && focused(&mut desk) != before, "{closes}");
            desk.pass(Duration::from_secs(1));
            assert_ne!(focused(&mut desk), before, "{closes}");
            desk.press(closes);
            assert_eq!((files(&mut desk), desk.asks(), focused(&mut desk) == before), (stays, false, true), "{closes}");
        }
        assert_eq!(desk.own(0), [11, 12, 21]);
    }

    #[test]
    fn the_files_keep_the_keyboard_unless_the_user_goes_to_a_pane() {
        let mut desk = Desk::new();
        let focused = |desk: &mut Desk| desk.within(0, |_, window, cx| window.focused(cx));
        let in_pane = focused(&mut desk);
        desk.press("cmd-shift-e");
        let in_files = focused(&mut desk);
        assert_ne!(in_files, in_pane);
        desk.press("cmd-k escape");
        assert_eq!(focused(&mut desk), in_files);
        // Also to the one they are in already.
        let pane = desk.state.focused().unwrap();
        desk.act_as(|cx| super::go_to(pane, cx));
        assert_eq!(focused(&mut desk), in_pane);
    }

    #[test]
    fn another_window_has_its_sidebars_where_the_user_put_them() {
        let mut desk = Desk::new();
        desk.within(0, |it, _, cx| it.move_bar(Bar::Files, cx));
        desk.press("cmd-n");
        let bars = [0, 1].map(|at| desk.within(at, |it, _, _| it.sidebars.bars));
        assert_eq!(
            bars.map(|bars| (bars.edge(Bar::Files), bars.is_open(Bar::Files))),
            [(Edge::Left, true), (Edge::Left, false)]
        );
    }

    #[test]
    fn a_key_answers_only_what_the_user_can_have_read() {
        let mut desk = Desk::new();
        desk.change(|state| {
            state.panes.get_mut(&120).unwrap().agent = Some(asks("Run it?"));
            state.panes.get_mut(&210).unwrap().agent = Some(Agent { since: 1, ..asks("Delete it?") });
        });
        desk.press("cmd-enter");
        assert!(desk.replied.is_empty());
        desk.pass(Duration::from_secs(1));
        // One that is held, or pressed again at once, does not go on to the next agent.
        desk.press("cmd-enter cmd-enter cmd-enter");
        assert_eq!(desk.replied, [120]);
        desk.press("cmd-enter");
        assert_eq!(desk.replied, [120]);
        desk.pass(Duration::from_secs(1));
        desk.press("cmd-enter");
        assert_eq!(desk.replied, [120, 210]);
    }

    #[test]
    fn an_answer_stays_for_who_points_at_it_and_the_question_opens_for_who_points_at_that() {
        let mut desk = Desk::new();
        desk.change(|state| state.panes.get_mut(&210).unwrap().agent = Some(asks("Delete it?")));
        desk.pass(Duration::from_secs(1));
        let yes = |desk: &mut Desk| desk.within(0, |_, window, _| window.find(("answer", 0usize)).bounds());
        let in_line = yes(&mut desk);
        desk.point(in_line.center());
        assert_eq!(yes(&mut desk), in_line);
        desk.point(in_line.origin - point(px(20.0), px(0.0)));
        assert!(yes(&mut desk).top() > in_line.bottom());
        desk.point(point(px(300.0), px(500.0)));
        assert_eq!(yes(&mut desk), in_line);
        desk.point(in_line.center());
        desk.click(in_line.center());
        assert_eq!(desk.replied, [210]);
    }

    #[test]
    fn what_is_opened_in_the_island_gives_the_keyboard_back() {
        let mut desk = Desk::new();
        let focused = |desk: &mut Desk| desk.within(0, |_, window, cx| window.focused(cx));
        let before = focused(&mut desk);
        assert!(before.is_some());
        for (keys, closes) in
            [("cmd-k", "escape"), ("cmd-k n e w", "escape escape"), ("cmd-o", "cmd-o"), ("cmd-p", "cmd-p")]
        {
            desk.press(keys);
            assert!(desk.within(0, |it, _, cx| it.island.read(cx).is_open()) && focused(&mut desk) != before, "{keys}");
            desk.press(closes);
            assert!(
                !desk.within(0, |it, _, cx| it.island.read(cx).is_open()) && focused(&mut desk) == before,
                "{keys}"
            );
        }
    }

    #[test]
    fn a_phone_comes_over_tailscale_or_else_only_when_the_user_says_so() {
        let mut desk = Desk::new();
        desk.within(0, |it, window, cx| it.island.update(cx, |island, cx| island.show_remote(window, cx)));
        desk.pass(Duration::from_secs(3));
        assert!(desk.asks() && desk.turned_on.is_empty());
        // Tailscale is connected while the user looks at what there is to choose from.
        desk.has_tailscale = true;
        desk.pass(Duration::from_secs(2));
        assert_eq!(desk.turned_on, [Request::RemoteOn { bind: None, tailscale: false, new_code: false }]);
        // Somebody turns it off, as in another window. That stays so.
        desk.turned_on.clear();
        desk.pass(Duration::from_secs(3));
        assert!(desk.asks() && desk.turned_on.is_empty());
        desk.press("escape");
        assert!(!desk.asks());
    }

    #[test]
    fn from_above_the_user_goes_to_what_they_choose_or_back() {
        let mut desk = Desk::new();
        let is_above = |desk: &mut Desk| desk.within(0, |it, _, _| it.above.is_open);
        desk.press("cmd-e");
        assert!(is_above(&mut desk));
        desk.press("right down enter");
        assert_eq!((is_above(&mut desk), desk.tabs(), desk.state.focused()), (false, vec![21], Some(210)));
        desk.press("cmd-e up escape");
        assert_eq!((is_above(&mut desk), desk.tabs()), (false, vec![21]));
        // Whatever else takes them somewhere does so too.
        desk.press("cmd-e cmd-alt-1");
        assert_eq!((is_above(&mut desk), desk.tabs()), (false, vec![11]));
        // The keyboard is back in the pane.
        desk.press("cmd-d");
        assert_eq!(desk.state.tab(11).unwrap().layout.panes().len(), 2);
        // Below the last session is room for a new one.
        desk.press("cmd-e down down down enter");
        assert!(desk.within(0, |it, _, cx| it.island.read(cx).is_open()));
    }

    #[test]
    fn from_above_tabs_are_closed_and_gone_to() {
        let mut desk = Desk::new();
        let is_above = |desk: &mut Desk| desk.within(0, |it, _, _| it.above.is_open);
        // The chosen one closes, not the one the user came from, and they stay above.
        desk.close("cmd-e right cmd-w");
        assert_eq!((is_above(&mut desk), desk.own(0), desk.tabs()), (true, vec![11, 21], vec![11]));
        // So they do as that one closes too, and what is chosen is there.
        desk.close("cmd-w");
        assert_eq!((is_above(&mut desk), desk.own(0), desk.tabs()), (true, vec![21], vec![21]));
        desk.press("enter");
        assert_eq!((is_above(&mut desk), desk.tabs()), (false, vec![21]));
        // The tab the user is in can be gone to like any other.
        desk.press("cmd-e cmd-1");
        assert!(!is_above(&mut desk));
    }

    #[test]
    fn stepping_back_closes_what_was_open_in_the_island() {
        let mut desk = Desk::new();
        desk.press("cmd-k cmd-e");
        assert!(!desk.within(0, |it, _, cx| it.island.read(cx).is_open()));
        desk.press("escape cmd-d");
        assert_eq!(desk.state.tab(11).unwrap().layout.panes().len(), 2);
    }

    #[test]
    fn keys_do_not_wait_until_the_user_has_stepped_in() {
        let mut desk = Desk::new();
        desk.press("cmd-e");
        // All the way out, so that the way back takes a while.
        desk.pass(Duration::from_secs(2));
        desk.press("escape cmd-d");
        assert_eq!(desk.state.tab(11).unwrap().layout.panes().len(), 2);
    }

    #[test]
    fn a_new_tab_shows_in_the_window_it_was_asked_for_in() {
        let mut desk = Desk::new();
        desk.press("cmd-d");
        let (window, pane) = (desk.windows()[0], desk.state.focused());
        // The user stays in the pane, which goes to another tab.
        desk.cx.dispatch_action(window, commands::PaneToTab);
        desk.settle();
        let first = desk.state.last_id;
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![first], pane));

        desk.press("cmd-n");
        desk.activate(1);
        desk.press("cmd-t");
        assert_eq!((desk.tabs(), desk.users()), (vec![first, desk.state.last_id], 1));
    }

    #[test]
    fn a_tab_put_down_beside_a_pane_is_panes_and_a_pane_among_the_tabs_a_tab() {
        let mut desk = Desk::new();
        let (first, left, right) = (desk.bounds(("tab", 11u64)), point(px(300.0), px(450.0)), px(800.0));
        let tab = desk.bounds(("tab", 12u64)).center();
        desk.pull(tab, &[left]);
        desk.let_go(left);
        assert_eq!((desk.panes(1), desk.state.focused()), (vec![vec![120, 110]], Some(120)));

        // Up among the tabs again, to be the first of them, and then to be the last, from elsewhere in the top.
        let header = desk.bounds(("header", 110u64)).center();
        desk.pull(header, &[first.origin]);
        assert!(desk.within(0, |it, _, _| it.held().is_some_and(|held| held.is_at_pointer)));
        desk.let_go(first.origin);
        assert_eq!((desk.panes(1), desk.state.focused()), (vec![vec![110], vec![120]], Some(110)));
        desk.press("cmd-d");
        let new = desk.state.focused().unwrap();
        let (header, top) = (desk.bounds(("header", new)).center(), point(right, px(10.0)));
        desk.pull(header, &[top]);
        assert!(desk.within(0, |it, _, _| it.held().is_some_and(|held| !held.is_at_pointer)));
        desk.let_go(top);
        assert_eq!(desk.panes(1), [vec![110], vec![120], vec![new]]);

        // From above nobody sees where it would go.
        desk.press("cmd-1");
        let tab = desk.bounds(("tab", desk.own(0)[1])).center();
        desk.pull(tab, &[left]);
        desk.press("cmd-e");
        desk.pull_on(left - point(px(9.0), px(9.0)));
        desk.let_go(left);
        assert_eq!(desk.panes(1).len(), 3);
    }

    #[test]
    fn a_tab_is_carried_out_of_its_window_and_into_another_one() {
        let (mut desk, there) = Desk::with_two();
        let holds = |desk: &mut Desk, at| desk.within(at, |it, _, _| it.held().is_some_and(|held| held.is_at_pointer));
        let theirs = desk.bounds_in(1, ("tab", 12u64));
        let over = there.origin + point(theirs.right() + px(80.0), theirs.center().y);
        let tab = desk.bounds(("tab", 11u64)).center();

        desk.pull(tab, &[over]);
        assert_eq!((holds(&mut desk, 0), holds(&mut desk, 1)), (false, true));
        desk.press("escape");
        assert!(!holds(&mut desk, 1), "it is put back");
        desk.let_go(over);
        assert_eq!((desk.own(0), desk.own(1)), (vec![11, 21], vec![12]));

        desk.pull(tab, &[over]);
        desk.let_go(over);
        assert_eq!((desk.own(0), desk.own(1), desk.users()), (vec![21], vec![12, 11], 1));
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![21, 11], Some(110)));
    }

    #[test]
    fn the_last_tab_of_a_window_stays_there_unless_another_window_takes_it() {
        let (mut desk, there) = Desk::with_two();
        desk.change(|state| state.remove_tab(11));
        let (tab, out) = (desk.bounds(("tab", 21u64)).center(), point(px(100.0), px(700.0)));
        desk.pull(tab, &[out]);
        desk.let_go(out);
        assert_eq!((desk.windows().len(), desk.own(0)), (2, vec![21]));

        // The other window shows another session, which it leaves for the tab's.
        let top = there.origin + point(there.size.width - px(200.0), px(27.0));
        desk.pull(tab, &[top]);
        assert!(desk.within(1, |it, _, _| it.lands_here()));
        desk.let_go(top);
        assert_eq!((desk.windows().len(), desk.own(0), desk.tabs()), (1, vec![12, 21], vec![21]));
        assert_eq!(desk.state.session(2).unwrap().tabs.len(), 1, "it is still of its session");
    }

    #[test]
    fn a_pane_is_carried_into_another_window_beside_a_pane_or_as_a_tab() {
        let (mut desk, there) = Desk::with_two();
        desk.press("cmd-d");
        let first = desk.state.focused().unwrap();
        desk.press("cmd-d");
        let second = desk.state.focused().unwrap();

        let header = desk.bounds(("header", second)).center();
        let beside = there.origin + point(there.size.width - px(100.0), px(300.0));
        desk.pull(header, &[beside]);
        desk.let_go(beside);
        assert_eq!(desk.state.tab(12).unwrap().layout.panes(), [120, second]);
        assert_eq!((desk.users(), desk.state.focused()), (1, Some(second)));

        desk.activate(0);
        let header = desk.bounds(("header", first)).center();
        let theirs = desk.bounds_in(1, ("tab", 12u64));
        let over = there.origin + point(theirs.right() + px(80.0), theirs.center().y);
        desk.pull(header, &[over]);
        desk.let_go(over);
        let new = desk.state.last_id;
        assert_eq!((desk.own(0), desk.own(1)), (vec![11, 21], vec![12, new]));
        assert_eq!((desk.state.tab(new).unwrap().layout.panes(), desk.users()), (vec![first], 1));

        // The commands do the same with a tab.
        desk.activate(0);
        let window = desk.windows()[0];
        desk.cx.dispatch_action(window, commands::TabToOtherWindow);
        desk.settle();
        assert_eq!((desk.own(0), desk.own(1).contains(&11), desk.users()), (vec![21], true, 1));
        let window = desk.windows()[1];
        desk.cx.dispatch_action(window, commands::TabToWindow);
        desk.settle();
        assert_eq!((desk.own(1), desk.own(2)), (vec![12, new], vec![11]));
    }

    #[test]
    fn what_hides_the_window_from_the_pointer_takes_nothing_from_its_hand() {
        let mut desk = Desk::new();
        desk.press("cmd-shift-d");
        let new = desk.state.focused().unwrap();
        let top = |desk: &mut Desk| desk.bounds(("header", new)).top();
        let (header, was) = (desk.bounds(("header", new)), top(&mut desk));
        let (gap, up) = (point(header.center().x, was - px(5.0)), point(px(0.0), px(100.0)));

        // An open island hides all that is behind it, as a web page does.
        desk.pull(gap, &[gap]);
        desk.press("cmd-k");
        desk.pull_on(gap - up);
        assert!((top(&mut desk) - (was - up.y)).abs() < GAP);
        desk.let_go(gap - up);
        assert!(desk.within(0, |it, _, _| it.resizing.is_none()));
        desk.press("escape");

        let tab = desk.bounds(("tab", 12u64)).center();
        desk.pull(tab, &[header.center()]);
        desk.press("cmd-k");
        desk.pull_on(header.center() + point(px(9.0), px(9.0)));
        desk.let_go(header.center());
        assert_eq!(desk.panes(1).len(), 1);
    }

    #[test]
    fn the_open_tab_goes_into_the_one_that_was_open_before_it() {
        let mut desk = Desk::new();
        desk.press("cmd-t");
        desk.press("cmd-1 cmd-3 cmd-2");
        let shown = |desk: &mut Desk| desk.within(0, |it, _, cx| it.shown(&super::state(cx), cx).unwrap().1.id);
        let (open, third) = (desk.own(0)[1], desk.own(0)[2]);
        let (tab, before) = (desk.bounds(("tab", open)).center(), desk.panes(1));
        let (left, aside) = (point(px(300.0), px(450.0)), point(px(5.0), px(200.0)));
        assert_eq!((shown(&mut desk), third), (open, 12));

        // Put back, or put down where it cannot go, it is where it was.
        desk.pull(tab, &[left]);
        assert_eq!(shown(&mut desk), third);
        desk.press("escape");
        desk.let_go(left);
        assert_eq!((shown(&mut desk), desk.panes(1)), (open, before.clone()));
        desk.pull(tab, &[left, aside]);
        desk.let_go(aside);
        assert_eq!((shown(&mut desk), desk.panes(1)), (open, before.clone()));
        // Among the others it is one of them.
        desk.pull(tab, &[left, tab]);
        assert_eq!(shown(&mut desk), open);
        desk.let_go(tab);
        assert_eq!(desk.panes(1), before);

        desk.pull(tab, &[left]);
        desk.let_go(left);
        assert_eq!((desk.tabs(), desk.panes(1).len()), (vec![third], 2));
        assert_eq!(desk.state.tab(third).unwrap().layout.panes().len(), 2);
    }

    #[test]
    fn the_window_is_taken_by_its_top_and_by_nothing_that_is_in_it() {
        let mut desk = Desk::new();
        let takes = |desk: &mut Desk, at| {
            VisualTestContext::from_window(desk.windows()[0], &desk.cx).simulate_mouse_down(
                at,
                MouseButton::Left,
                Modifiers::default(),
            );
            let takes = desk.within(0, |it, _, _| it.has_window);
            desk.let_go(at);
            assert!(!desk.within(0, |it, _, _| it.has_window));
            takes
        };
        let (tab, name) = (desk.bounds(("tab", 11u64)), desk.bounds("session"));
        // The system has the upper half of a tab in its title bar.
        for at in [tab.center(), tab.origin + point(px(8.0), px(2.0)), name.center()] {
            assert!(!takes(&mut desk, at), "{at:?}");
        }
        assert!(takes(&mut desk, point(tab.left(), px(5.0))));
    }

    #[test]
    fn a_state_from_before_the_user_went_somewhere_does_not_take_them_back() {
        let mut desk = Desk::new();
        let window = desk.windows()[0];
        desk.cx.simulate_keystrokes(window, "cmd-2");
        assert_eq!(desk.tabs(), [12]);
        desk.tell();
        desk.cx.run_until_parked();
        assert_eq!(desk.tabs(), [12]);
        desk.settle();
        assert_eq!((desk.tabs(), desk.state.focused()), (vec![12], Some(120)));
    }

    #[test]
    fn what_an_agent_opens_in_a_window_leaves_the_user_in_theirs() {
        let mut desk = Desk::new();
        desk.press("cmd-n");
        desk.activate(1);
        let (tabs, pane) = (desk.tabs(), desk.state.focused());
        desk.change(|state| {
            add_pane(state, 111, PaneContent::Debug);
            state.put_beside(110, Side::Right, 111).unwrap().active_pane = 111;
            state.focus(111).unwrap();
        });
        assert_eq!((desk.tabs(), desk.users(), desk.state.focused()), (tabs.clone(), 1, pane));
        assert_eq!(desk.within(0, |it, _, cx| it.pane(cx)), Some(111));

        // One in another tab of that window shows there.
        desk.change(|state| state.focus(210).unwrap());
        assert_eq!((desk.tabs(), desk.users(), desk.state.focused()), (vec![21, tabs[1]], 1, pane));

        // A window goes with the session that all of its tabs were in.
        desk.change(|state| {
            state.remove_session(1);
            state.panes.retain(|pane, _| *pane == 210);
        });
        assert_eq!(desk.tabs(), [21]);
    }

    #[test]
    fn text_that_is_not_saved_goes_from_window_to_window() {
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (folder.path().join("one.txt"), folder.path().join("two.txt"));
        std::fs::write(&one, "one\n").unwrap();
        std::fs::write(&two, "two\n").unwrap();
        let mut desk = Desk::new();
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = PaneContent::Editor { path: one.clone() });
        desk.press("cmd-2");
        let show = |desk: &mut Desk, window, path: &Path| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, window, cx| editor.update(cx, |editor, cx| editor.show(path, window, cx)));
        };
        show(&mut desk, 0, &two);
        // The user and an agent change the same line, so nothing is saved without a word from the user.
        let write = |desk: &mut Desk, window, text: &'static str| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, window, cx| editor.update(cx, |editor, cx| editor.write(text, window, cx)));
        };
        write(&mut desk, 0, "mine\n");
        std::fs::write(&two, "theirs\n").unwrap();

        desk.press("cmd-1");
        desk.press("cmd-n");
        desk.activate(1);
        let pane = desk.state.focused().unwrap();
        desk.change(|state| state.move_pane(120, pane, Side::Right).unwrap());
        assert!(!desk.within(0, |it, _, _| it.has(120)) && desk.within(1, |it, _, _| it.has(120)));
        let has = |desk: &mut Desk, window| {
            let editor = desk.editor(window, 120);
            desk.within(window, |_, _, cx| editor.read(cx).texts(cx))
        };
        let expected = [(one, "one\n".to_owned(), false), (two.clone(), "mine\n".to_owned(), true)];
        assert_eq!(has(&mut desk, 1), expected);

        // Closing a window asks nothing, since the text goes on in the other one.
        let window = desk.windows()[1];
        desk.act_as(|cx| close(window, cx));
        assert_eq!((desk.tabs(), has(&mut desk, 0)), (vec![11], expected.to_vec()));
        assert_eq!(std::fs::read_to_string(two).unwrap(), "theirs\n");
        // Quitting would lose it.
        desk.activate(0);
        desk.press("cmd-q");
        assert!(desk.within(0, |it, _, cx| it.island.read(cx).is_open()));
    }

    /// A desk whose user is in an editor on a file with a text.
    fn at_text(folder: &tempfile::TempDir, name: &str, text: &str) -> (Desk, PathBuf) {
        let file = folder.path().join(name);
        std::fs::write(&file, text).unwrap();
        let mut desk = Desk::new();
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = PaneContent::Editor { path: file.clone() });
        desk.press("cmd-2");
        // Tests are looked for once nobody types.
        desk.pass(Duration::from_secs(1));
        (desk, file)
    }

    #[test]
    fn the_request_at_the_cursor_is_sent_once_the_user_said_what_it_asks_for() {
        let folder = tempfile::tempdir().unwrap();
        let text = "### One\nGET http://a.io\n### Two\n# @prompt code\nGET http://a.io/{{code}}\n";
        let (mut desk, file) = at_text(&folder, "a.http", text);
        let sent = |desk: &mut Desk| match desk.tried.pop() {
            Some(Request::Exchange {
                action: Exchanging::Send { which: Which::One { path, key }, given, beside },
                ..
            }) => {
                assert_eq!((path, beside), (file.clone(), Some(120)));
                Some((key, given.into_iter().collect::<Vec<_>>()))
            }
            None => None,
            other => panic!("no request was sent, but {other:?}"),
        };
        desk.press("down cmd-enter");
        assert_eq!(sent(&mut desk), Some(("One".into(), Vec::new())));
        desk.press("down down cmd-enter");
        assert_eq!(sent(&mut desk), None, "it asks for a code first");
        desk.press("4 2 enter");
        assert_eq!(sent(&mut desk), Some(("Two".into(), vec![("code".into(), "42".into())])));
        desk.press("shift-down cmd-enter");
        assert_eq!(sent(&mut desk), None, "what is selected is for the agent");
        // What was typed last is in the file by the time it goes out.
        desk.press("cmd-up down end / b cmd-enter");
        assert!(sent(&mut desk).is_some());
        assert!(std::fs::read_to_string(&file).unwrap().starts_with("### One\nGET http://a.io/b\n"));
    }

    #[test]
    fn a_key_runs_the_test_at_the_cursor_and_another_the_last_ones_again() {
        let folder = tempfile::tempdir().unwrap();
        let text = "describe('Cart', () => {\n  it('adds', () => {\n  });\n});\ntest('alone', () => {});\n\n";
        let (mut desk, file) = at_text(&folder, "cart.test.ts", text);
        let tried = |desk: &mut Desk| match desk.tried.pop() {
            Some(Request::Test { tests, debug, again, .. }) => {
                let names = tests.into_iter().map(|tests| {
                    assert_eq!(tests.path, file);
                    tests.names.join(" > ")
                });
                (names.collect::<Vec<_>>().join(", "), debug, again)
            }
            other => panic!("no test was run, but {other:?}"),
        };
        desk.press("ctrl-shift-r");
        assert_eq!(tried(&mut desk), ("Cart".into(), false, false));
        desk.press("down down ctrl-shift-d");
        assert_eq!(tried(&mut desk), ("Cart > adds".into(), true, false));
        desk.press("down down ctrl-shift-r");
        assert_eq!(tried(&mut desk), ("alone".into(), false, false));
        desk.press("down down ctrl-shift-r");
        assert_eq!(tried(&mut desk), (String::new(), false, false), "outside of any it is the whole file");
        desk.press("cmd-alt-r");
        assert_eq!(tried(&mut desk), (String::new(), false, true));
    }

    #[test]
    fn a_click_with_command_goes_to_the_definition_of_a_name_in_whatever_file_that_is() {
        let folder = tempfile::tempdir().unwrap();
        let (mut desk, file) = at_text(&folder, "popup.cs", "using Core;\n\nclass Popup : Base {}\n");
        let written = |name: &str, text: &str| {
            let file = folder.path().join(name);
            std::fs::write(&file, text).unwrap();
            file
        };
        let base = written("base.cs", "\npartial class Base {}\n");
        let more = written("more.cs", "partial class Base {}\n");
        let at = |path: &Path, line: u32| {
            let place = json!({ "line": line, "character": 14 });
            json!({ "uri": casterm_lang::uri(path), "range": { "start": place, "end": place } })
        };
        let is_at = |desk: &mut Desk| desk.editor(0, 120).read_with(&desk.cx, |editor, cx| editor.is_at(cx));
        // The pointer rests on the name already, as it does when one goes from name to name.
        let click = |desk: &mut Desk, word: &str| {
            let word = desk.editor(0, 120).read_with(&desk.cx, |editor, cx| editor.bounds_of(word, cx));
            let command = desk.cx.update(|cx| Modifiers::secondary_key(cx));
            desk.click_with(command, word.center());
        };

        desk.defined = Ok(json!([at(&base, 1)]));
        click(&mut desk, "Base");
        assert_eq!(is_at(&mut desk), (base.clone(), 2));
        desk.press("cmd-[");
        assert_eq!(is_at(&mut desk), (file.clone(), 3), "the way back is to the name that was clicked");

        desk.defined = Ok(json!([at(&base, 1), at(&more, 0)]));
        click(&mut desk, "Base");
        assert!(desk.asks(), "which of its parts is the user's to say");
        desk.press("escape");

        for (defined, status, says) in [
            (Ok(json!([])), None, "No definition of Base is known"),
            (Ok(json!([])), Some("Loading 40%"), "No definition of Base is known yet. roslyn: Loading 40%"),
            (Err("roslyn did not load Core.csproj".to_owned()), None, "roslyn did not load Core.csproj"),
        ] {
            desk.defined = defined;
            let (name, status) = ("roslyn".to_owned(), status.map(str::to_owned));
            let server = Event::LanguageServer { name, languages: vec!["csharp".into()], status, install: None };
            desk.says.send(FromDaemon::Reply(Reply::Event { event: Box::new(server) })).unwrap();
            desk.settle();
            click(&mut desk, "Base");
            let said = desk.within(0, |it, _, cx| it.island.read(cx).last_words());
            assert_eq!(said.as_deref(), Some(says));
            assert_eq!(is_at(&mut desk), (file.clone(), 3));
        }
    }

    #[test]
    fn a_file_that_nobody_may_write_is_only_read_and_still_follows_the_disk() {
        let folder = tempfile::tempdir().unwrap();
        let (mut desk, file) = at_text(&folder, "a.cs", "one\n");
        let allow = |is_only_read: bool| {
            let mut rights = std::fs::metadata(&file).unwrap().permissions();
            rights.set_readonly(is_only_read);
            std::fs::set_permissions(&file, rights).unwrap();
        };
        let text = |desk: &mut Desk| {
            let texts = desk.editor(0, 120).read_with(&desk.cx, |editor, cx| editor.texts(cx));
            texts.into_iter().map(|(_, text, is_unsaved)| (text, is_unsaved)).next().unwrap()
        };
        // To save looks at the disk first, as the editor does whenever that changes.
        allow(true);
        desk.press("cmd-s x");
        assert_eq!(text(&mut desk), ("one\n".into(), false));
        allow(false);
        std::fs::write(&file, "two\n").unwrap();
        allow(true);
        desk.press("cmd-s x");
        assert_eq!(text(&mut desk), ("two\n".into(), false));
        allow(false);
        desk.press("cmd-s cmd-up x");
        assert_eq!(text(&mut desk).0, "xtwo\n");
    }

    #[test]
    fn a_breakpoint_gets_a_condition_and_a_line_to_write_and_loses_them_again() {
        let folder = tempfile::tempdir().unwrap();
        let (mut desk, _) = at_text(&folder, "a.py", "a = 1\nb = 2\n");
        let has = |desk: &Desk| {
            let has: Vec<_> =
                desk.breakpoints.iter().map(|it| (it.line, it.condition.clone(), it.log.clone())).collect();
            has
        };
        desk.press("down cmd-shift-f8");
        assert!(desk.asks());
        desk.press("a > 1 enter");
        assert_eq!(has(&desk), [(2, Some("a>1".into()), None)]);
        // What is there already is there to be changed, and goes with what is typed instead.
        desk.press("cmd-shift-f8 right 0 enter");
        assert_eq!(has(&desk), [(2, Some("a>10".into()), None)]);
        desk.press("cmd-shift-f8 b enter");
        assert_eq!(has(&desk), [(2, Some("b".into()), None)]);
        desk.press("cmd-shift-f8 backspace enter");
        assert_eq!(has(&desk), [(2, None, None)]);
    }

    #[test]
    fn changes_to_rows_go_from_window_to_window_and_are_lost_only_when_the_user_says_so() {
        let mut desk = Desk::new();
        let content = PaneContent::Database { on: None, table: Some(("main".into(), "users".into())) };
        desk.change(|state| state.panes.get_mut(&120).unwrap().content = content);
        desk.press("cmd-2");
        desk.press("right enter");
        desk.cx.simulate_input(desk.windows()[0], "Eva");
        desk.settle();
        desk.press("enter");
        let changed = |desk: &mut Desk, window| desk.within(window, |it, _, cx| it.unapplied(&|_| true, cx));
        assert_eq!(changed(&mut desk, 0), 1);

        desk.press("cmd-1 cmd-n");
        desk.activate(1);
        let pane = desk.state.focused().unwrap();
        desk.change(|state| state.move_pane(120, pane, Side::Right).unwrap());
        assert_eq!([0, 1].map(|window| changed(&mut desk, window)), [0, 1]);
        let window = desk.windows()[1];
        desk.act_as(|cx| close(window, cx));
        assert_eq!((desk.windows().len(), changed(&mut desk, 0)), (1, 1));

        desk.activate(0);
        desk.press("cmd-q");
        assert!(desk.asks());
        desk.press("escape");
        assert_eq!(changed(&mut desk, 0), 1);
    }
}
