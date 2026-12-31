//! How the pull requests of the sessions' branches stand, which the row of each session shows. GitHub tells nobody of
//! what changes there, so it is asked once in a while, and soon again while checks run, of whose end the user hears
//! wherever they are.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use casterm_git::Repo;
use casterm_git::github::{CheckState, GitHub, Listed, PullState, Trouble};
use casterm_proto::{Session, State};
use gpui_kit::*;

use super::hub::{judged, state};

/// How long it is until GitHub is asked again: while checks run, while the user is here, and while they are in another app.
const SOON: Duration = Duration::from_secs(20);
const LATER: Duration = Duration::from_secs(60);
const AWAY: Duration = Duration::from_secs(300);
/// How long after a pull request changed its checks are thought to run. Ones that go on for longer wait for somebody.
const RUN_FOR: Duration = Duration::from_secs(60 * 60);
/// How often is looked whether there is another branch to ask for.
const LOOKS: Duration = Duration::from_secs(4);
/// How long a folder is left alone that has no repository on GitHub, or where gh cannot ask for it.
const RESTS: Duration = Duration::from_secs(600);
/// Branches that others are merged into, and that rarely are themselves.
const TRUNKS: [&str; 4] = ["main", "master", "develop", "trunk"];

/// The folder of a checkout and its branch.
type Place = (PathBuf, String);
/// The pull request of each place that was asked for, if it has one.
type Known = HashMap<Place, Option<Listed>>;
/// The repository of each folder, or since when it is known to have none.
type Repositories = HashMap<PathBuf, Result<GitHub, Instant>>;

#[derive(Default)]
struct Standings {
    known: Known,
    repositories: Repositories,
    /// What was asked for last, and when.
    asked: Option<(HashSet<Place>, Instant)>,
}

struct TheStandings(Entity<Standings>);

impl Global for TheStandings {}

/// Keeps up with the pull requests of all sessions from now on.
pub fn start(cx: &mut App) {
    let standings = cx.new(|_| Standings::default());
    cx.set_global(TheStandings(standings.clone()));
    cx.spawn(async move |cx| {
        loop {
            let due = standings.update(cx, |standings, cx| standings.due(cx));
            if let Some((places, repositories)) = due {
                let answer = cx.background_spawn(async move { ask(places, repositories) }).await;
                standings.update(cx, |standings, cx| standings.hear(answer, cx));
            }
            cx.background_executor().timer(LOOKS).await;
        }
    })
    .detach();
}

/// The pull request of a session's branch, as far as is known.
pub fn pull_of(session: &Session, cx: &App) -> Option<Listed> {
    let standings = cx.try_global::<TheStandings>()?.0.read(cx);
    standings.known.get(&(session.root.clone(), session.branch.clone()?))?.clone()
}

/// How a pull request stands, in words.
pub fn words(pull: &Listed) -> &'static str {
    match (pull.state, pull.checks) {
        (PullState::Merged, _) => "merged",
        (PullState::Closed, _) => "closed",
        (_, Some(checks)) if !checks.is_over() => "checks run",
        (_, Some(checks)) if checks.is_bad() => "a check failed",
        (_, Some(CheckState::Passed)) => "checks passed",
        _ if pull.draft => "a draft",
        _ => "open",
    }
}

impl Standings {
    /// What to ask for now, if it is time or there is something else to ask for.
    fn due(&mut self, cx: &App) -> Option<(HashSet<Place>, Repositories)> {
        let places = places(&state(cx));
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let is_soon_over = |pull: &Listed| runs(pull) && now < Duration::from_secs(pull.updated) + RUN_FOR;
        let wait = match (self.known.values().flatten().any(is_soon_over), cx.active_window()) {
            (true, _) => SOON,
            (false, Some(_)) => LATER,
            (false, None) => AWAY,
        };
        if self.asked.as_ref().is_some_and(|(asked, at)| *asked == places && at.elapsed() < wait) {
            return None;
        }
        self.asked = Some((places.clone(), Instant::now()));
        (!places.is_empty()).then(|| (places, self.repositories.clone()))
    }

    fn hear(&mut self, (mut known, repositories): (Known, Repositories), cx: &mut Context<Self>) {
        self.repositories = repositories;
        let asked = self.asked.iter().flat_map(|(places, _)| places);
        // Of what it could not say this time, the last word counts.
        for place in asked.filter(|place| !known.contains_key(place)).cloned().collect::<Vec<_>>() {
            if let Some(pull) = self.known.remove(&place) {
                known.insert(place, pull);
            }
        }
        if known == self.known {
            return;
        }
        let state = state(cx);
        for (place, pull) in &known {
            let of = |session: &&Session| session.root == place.0 && session.branch.as_ref() == Some(&place.1);
            if let (Some(pull), Some(session)) = (pull, state.sessions.iter().find(of)) {
                judged(session, pull, ran(self.known.get(place), pull), cx);
            }
        }
        self.known = known;
        cx.notify();
    }
}

/// Whether the checks of a pull request go on.
fn runs(pull: &Listed) -> bool {
    pull.state == PullState::Open && pull.checks.is_some_and(|checks| !checks.is_over())
}

/// Whether the checks of a pull request ran since its branch was last asked for, or did so then.
fn ran(before: Option<&Option<Listed>>, now: &Listed) -> bool {
    match before {
        // What it was before Casterm looked is no news.
        None => false,
        Some(None) => true,
        Some(Some(before)) => runs(before) || (&before.commit, before.checks) != (&now.commit, now.checks),
    }
}

/// The checkouts of the sessions whose branches may have a pull request.
fn places(state: &State) -> HashSet<Place> {
    let of = |session: &Session| Some((session.root.clone(), session.branch.clone()?));
    state.sessions.iter().filter_map(of).filter(|(_, branch)| !TRUNKS.contains(&branch.as_str())).collect()
}

/// Asks GitHub for all branches of a repository at once, whichever checkouts they are in. A place it says nothing of now
/// is not in the answer.
fn ask(places: HashSet<Place>, mut repositories: Repositories) -> (Known, Repositories) {
    let mut of_each: Vec<(GitHub, Vec<(Place, String)>)> = Vec::new();
    for place in places {
        let repo = Repo { root: place.0.clone() };
        let rests = |since: &Instant| since.elapsed() < RESTS;
        if repositories.get(&place.0).is_none_or(|known| known.as_ref().is_err_and(|since| !rests(since))) {
            match GitHub::of(&repo) {
                Ok(github) => drop(repositories.insert(place.0.clone(), Ok(github))),
                // Such as that there is no network, which may be over the next time.
                Err(Trouble::Said(_)) => drop(repositories.remove(&place.0)),
                Err(_) => drop(repositories.insert(place.0.clone(), Err(Instant::now()))),
            }
        }
        let Some(Ok(github)) = repositories.get(&place.0) else { continue };
        let at_github = repo.destination(&place.1).branch;
        match of_each.iter_mut().find(|(known, _)| known.is_same(github)) {
            Some((_, branches)) => branches.push((place, at_github)),
            None => of_each.push((github.clone(), vec![(place, at_github)])),
        }
    }
    let mut known = Known::new();
    for (github, places) in of_each {
        let branches: HashSet<String> = places.iter().map(|(_, branch)| branch.clone()).collect();
        if let Ok(pulls) = github.of_branches(&branches.into_iter().collect::<Vec<_>>()) {
            known.extend(places.into_iter().map(|(place, branch)| (place, pulls.get(&branch).cloned())));
        }
    }
    (known, repositories)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use casterm_git::github::Listed;
    use casterm_proto::{Session, State};
    use serde_json::json;

    use super::{places, ran, words};

    fn pull(commit: &str, state: &str, checks: Option<&str>) -> Listed {
        let pull = json!({
            "number": 7, "url": "https://github.com/ana/shop/pull/7", "title": "Tides", "state": state, "draft": false,
            "author": { "login": "ana" }, "head": "tides", "commit": commit, "base": "main", "fork": false,
            "updated": "2026-12-31T03:00:00Z", "own": true, "comments": 0,
            "checks": checks.map(|state| json!({ "state": state })), "opinions": { "nodes": [] },
        });
        serde_json::from_value(pull).unwrap()
    }

    #[test]
    fn checks_ran_where_they_are_not_what_they_were_as_the_branch_was_last_asked_for() {
        let passed = pull("a", "OPEN", Some("SUCCESS"));
        assert!(!ran(None, &passed), "as the window opens, all of it is old");
        assert!(!ran(Some(&Some(passed.clone())), &passed));
        assert!(ran(Some(&None), &passed), "it was opened, and they were quick");
        assert!(ran(Some(&Some(pull("a", "OPEN", Some("PENDING")))), &passed));
        assert!(ran(Some(&Some(pull("a", "OPEN", Some("FAILURE")))), &passed), "they were run again");
        assert!(ran(Some(&Some(pull("b", "OPEN", Some("SUCCESS")))), &passed), "it was pushed to");
    }

    #[test]
    fn a_pull_request_that_is_over_is_so_whatever_its_checks_say() {
        assert_eq!(words(&pull("a", "MERGED", Some("FAILURE"))), "merged");
        assert_eq!(words(&pull("a", "OPEN", Some("FAILURE"))), "a check failed");
        assert_eq!(words(&pull("a", "OPEN", Some("EXPECTED"))), "checks run");
        assert_eq!(words(&pull("a", "OPEN", None)), "open");
    }

    #[test]
    fn only_branches_that_are_merged_somewhere_are_asked_for() {
        let session = |id, root: &str, branch: Option<&str>| {
            serde_json::from_value::<Session>(json!({
                "id": id, "name": "shop", "root": root, "tabs": [], "active_tab": 1, "branch": branch,
            }))
            .unwrap()
        };
        let sessions = vec![
            session(1, "/shop", Some("main")),
            session(2, "/shop.worktrees/tides", Some("tides")),
            session(3, "/letters", None),
        ];
        let state = State { sessions, ..State::default() };
        assert_eq!(places(&state), HashSet::from([("/shop.worktrees/tides".into(), "tides".into())]));
    }
}
