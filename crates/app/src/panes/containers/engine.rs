//! Docker's engine, which all panes that show it share: what is on it, looked at again as soon as it tells of a change,
//! and what the user has it do.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use casterm_containers::{
    Act, Container, Endpoint, Events, Kept, Of, Part, Result, Starter, Trouble, containers, kept,
};
use gpui_kit::*;

use crate::window::hub::fail;

pub struct Engine {
    endpoint: Option<Endpoint>,
    containers: Option<Rc<Vec<Container>>>,
    /// Why nothing was heard of it the last time.
    trouble: Option<Trouble>,
    /// What can start it where it does not run, and what was told to and is not there yet.
    starter: Option<Starter>,
    starts: Option<Starter>,
    kept: Option<Rc<Kept>>,
    /// What it does for the user now, as that takes a while.
    doing: HashMap<Of, Doing>,
    looks: Looks,
    looks_at_kept: Looks,
    is_listening: bool,
    _look: Task<()>,
    _look_kept: Task<()>,
    _listen: Task<()>,
    _start: Task<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    Act(Act),
    Remove,
}

/// When something is looked at: once it changed, and once at a time. What changes meanwhile is looked at after that.
#[derive(Default)]
struct Looks {
    is_current: bool,
    is_looking: bool,
}

impl Looks {
    /// Whether a look is to begin now.
    fn begin(&mut self) -> bool {
        let begins = !self.is_current && !self.is_looking;
        if begins {
            (self.is_current, self.is_looking) = (true, true);
        }
        begins
    }
}

/// The engine for whoever opens a pane, as long as one shows it.
struct Shared(WeakEntity<Engine>);

impl Global for Shared {}

/// Compose changes several containers at a time.
const SETTLES: Duration = Duration::from_millis(150);
/// How long an engine that still answers may tell of nothing until it is listened to again.
const LISTENS_AGAIN: Duration = Duration::from_secs(3);
/// How often one that was told to start is asked whether it is there, and for how long.
const ASKS_AGAIN: Duration = Duration::from_secs(1);
const STARTS_WITHIN: u32 = 180;

/// What is found out about the engine at once.
struct Found {
    endpoint: Result<Endpoint>,
    containers: Result<Vec<Container>>,
    starter: Option<Starter>,
}

fn find() -> Found {
    let (endpoint, containers) = (Endpoint::current(), containers());
    let is_off = containers.as_ref().is_err_and(|trouble| *trouble == Trouble::Off);
    let starter = endpoint.as_ref().ok().filter(|_| is_off).and_then(Endpoint::starter);
    Found { endpoint, containers, starter }
}

impl Engine {
    pub fn of(cx: &mut App) -> Entity<Self> {
        if let Some(engine) = cx.try_global::<Shared>().and_then(|shared| shared.0.upgrade()) {
            return engine;
        }
        let engine = cx.new(|_| Self {
            endpoint: None,
            containers: None,
            trouble: None,
            starter: None,
            starts: None,
            kept: None,
            doing: HashMap::new(),
            looks: Looks::default(),
            looks_at_kept: Looks::default(),
            is_listening: false,
            _look: Task::ready(()),
            _look_kept: Task::ready(()),
            _listen: Task::ready(()),
            _start: Task::ready(()),
        });
        cx.set_global(Shared(engine.downgrade()));
        engine
    }

    pub fn containers(&self) -> Option<&Rc<Vec<Container>>> {
        self.containers.as_ref()
    }

    pub fn kept(&self) -> Option<&Rc<Kept>> {
        self.kept.as_ref()
    }

    pub fn trouble(&self) -> Option<&Trouble> {
        self.trouble.as_ref()
    }

    pub fn starter(&self) -> Option<Starter> {
        self.starter
    }

    pub fn starts(&self) -> Option<Starter> {
        self.starts
    }

    pub fn endpoint(&self) -> Option<&Endpoint> {
        self.endpoint.as_ref()
    }

    /// The computer on which the ports of its containers are.
    pub fn host(&self) -> String {
        self.endpoint.as_ref().map_or_else(|| "localhost".into(), Endpoint::host)
    }

    pub fn doing(&self, of: &Of) -> Option<Doing> {
        self.doing.get(of).copied()
    }

    /// What it does with a container, or with all of its project.
    pub fn doing_with(&self, container: &Container) -> Option<Doing> {
        let project = |part: &Part| self.doing(&Of::Project(part.project.clone()));
        self.doing(&Of::Container(container.id.clone())).or_else(|| container.part.as_ref().and_then(project))
    }

    /// To be called where its containers are drawn. What changed is only looked at while somebody sees it.
    pub fn seen(&mut self, cx: &mut Context<Self>) {
        if !self.looks.begin() {
            return;
        }
        let looking = cx.background_spawn(async { find() });
        self._look = cx.spawn(async move |this, cx| {
            let found = looking.await;
            let _ = this.update(cx, |this, cx| this.take(found, cx));
        });
    }

    /// To be called where what it keeps is drawn.
    pub fn kept_seen(&mut self, cx: &mut Context<Self>) {
        if self.containers.is_none() || !self.looks_at_kept.begin() {
            return;
        }
        let looking = cx.background_spawn(async { kept() });
        self._look_kept = cx.spawn(async move |this, cx| {
            let kept = looking.await;
            let _ = this.update(cx, |this, cx| {
                this.looks_at_kept.is_looking = false;
                match kept {
                    Ok(kept) => this.kept = Some(Rc::new(kept)),
                    Err(trouble) => fail(trouble, cx),
                }
                cx.notify();
            });
        });
    }

    /// Has it looked at again, as something changed or may have.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        self.looks.is_current = false;
        cx.notify();
    }

    /// Has what it keeps looked at again, for which it goes through all of that.
    pub fn kept_changed(&mut self, cx: &mut Context<Self>) {
        self.looks_at_kept.is_current = false;
        cx.notify();
    }

    fn take(&mut self, found: Found, cx: &mut Context<Self>) {
        self.looks.is_looking = false;
        self.starter = found.starter;
        let endpoint = found.endpoint.ok();
        if self.endpoint != endpoint {
            // What another one tells of is nothing that shows any more.
            (self.is_listening, self._listen) = (false, Task::ready(()));
            self.endpoint = endpoint;
        }
        match found.containers {
            Ok(containers) => {
                (self.trouble, self.starts) = (None, None);
                let ids = |of: &[Container]| of.iter().map(|container| container.id.clone()).collect::<HashSet<_>>();
                if self.containers.as_ref().is_some_and(|before| ids(before) != ids(&containers)) {
                    // They may have been the only ones that use something.
                    self.kept_changed(cx);
                }
                self.containers = Some(Rc::new(containers));
                self.listen(cx);
            }
            // Until it is there it has all kinds of excuses.
            Err(_) if self.starts.is_some() => {}
            Err(trouble) => {
                self.trouble = Some(trouble);
                (self.containers, self.kept) = (None, None);
            }
        }
        cx.notify();
    }

    /// Hears from the engine what changes, until it is gone.
    fn listen(&mut self, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_listening, true) {
            return;
        }
        self._listen = cx.spawn(async move |this, cx| {
            if let Ok(events) = cx.background_spawn(async { Events::listen() }).await {
                while events.changed.recv_async().await.is_ok() {
                    cx.background_executor().timer(SETTLES).await;
                    let _ = events.changed.try_recv();
                    if this.update(cx, |this, cx| this.changed(cx)).is_err() {
                        return;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| this.changed(cx));
            cx.background_executor().timer(LISTENS_AGAIN).await;
            let _ = this.update(cx, |this, cx| {
                this.is_listening = false;
                this.changed(cx);
            });
        });
    }

    /// Has an app or a command start it, and waits until it is there.
    pub fn start(&mut self, starter: Starter, cx: &mut Context<Self>) {
        self.starts = Some(starter);
        let starting = cx.background_spawn(async move { starter.start() });
        self._start = cx.spawn(async move |this, cx| {
            let mut started = starting.await;
            for _ in 0..STARTS_WITHIN {
                if started.is_err() {
                    break;
                }
                cx.background_executor().timer(ASKS_AGAIN).await;
                let goes_on = this.update(cx, |this, cx| {
                    let goes_on = this.starts.is_some();
                    if goes_on {
                        this.looks.is_current = false;
                        this.seen(cx);
                    }
                    goes_on
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
            if started.is_ok() {
                started = Err(Trouble::Said(format!("{} takes longer than it should to start", starter.name)));
            }
            let _ = this.update(cx, |this, cx| {
                this.starts = None;
                started.unwrap_or_else(|trouble| fail(trouble, cx));
                this.changed(cx);
            });
        });
        cx.notify();
    }

    pub fn act(&mut self, act: Act, of: Of, cx: &mut Context<Self>) {
        let on = of.clone();
        self.have(Some((of, Doing::Act(act))), move || act.on(&on), cx);
    }

    /// Has it do something, which shows at what it is done with until it is done.
    pub fn have(
        &mut self,
        with: Option<(Of, Doing)>,
        work: impl FnOnce() -> Result<()> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let of = with.as_ref().map(|(of, _)| of.clone());
        self.doing.extend(with);
        let working = cx.background_spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let done = working.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(of) = &of {
                    this.doing.remove(of);
                }
                done.unwrap_or_else(|trouble| fail(trouble, cx));
                this.changed(cx);
                this.kept_changed(cx);
            });
        })
        .detach();
        cx.notify();
    }
}
