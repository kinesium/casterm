//! What a test's sign says: that it runs, or what became of it the last time. It is the same beside its line in the
//! editor and in the list of all tests.

use std::path::Path;

use crate::window::theme::ActiveTones;
use casterm_proto::testing::{Outcome, TestState, Tested, Tests};
use gpui_kit::assets::IconName;
use gpui_kit::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    Runs,
    Became(Outcome),
}

impl Sign {
    /// The sign of a test, or of a group or a file by the worst that is in it. `results` are those of its file.
    pub fn of<'a>(
        path: &Path,
        names: &[String],
        state: &TestState,
        results: impl IntoIterator<Item = &'a Tested>,
    ) -> Option<Self> {
        let own = Tests { path: path.to_owned(), names: names.to_vec() };
        if state.running.iter().any(|tests| tests.has(path, names) || own.has(&tests.path, &tests.names)) {
            return Some(Self::Runs);
        }
        let results = results.into_iter().filter(|it| it.names.starts_with(names));
        results.map(|it| it.outcome).max().map(Self::Became)
    }

    pub fn icon(self) -> IconName {
        match self {
            Self::Runs => IconName::LoaderCircle,
            Self::Became(Outcome::Passed) => IconName::CircleCheck,
            Self::Became(Outcome::Failed) => IconName::CircleX,
            Self::Became(Outcome::Skipped) => IconName::CircleMinus,
        }
    }

    pub fn color(self, cx: &App) -> Hsla {
        let tones = cx.tones();
        match self {
            Self::Runs => tones.works.ink,
            Self::Became(Outcome::Passed) => tones.done.ink,
            Self::Became(Outcome::Failed) => tones.failed.ink,
            Self::Became(Outcome::Skipped) => tones.ink.faint,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use casterm_proto::testing::{Outcome, TestState, Tested, Tests};

    use super::Sign;

    #[test]
    fn a_group_is_as_bad_as_the_worst_in_it_and_runs_while_one_does() {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        let tested = |own: &[&str], outcome| Tested {
            path: "/a.ts".into(),
            names: names(own),
            case: None,
            outcome,
            took: None,
            message: None,
            line: None,
            at: 0,
        };
        let results = [tested(&["Cart", "a"], Outcome::Passed), tested(&["Cart", "b"], Outcome::Failed)];
        let mut state = TestState::default();
        let sign = |state: &TestState, own: &[&str]| Sign::of(Path::new("/a.ts"), &names(own), state, &results);
        assert_eq!(sign(&state, &["Cart"]), Some(Sign::Became(Outcome::Failed)));
        assert_eq!(sign(&state, &["Cart", "a"]), Some(Sign::Became(Outcome::Passed)));
        assert_eq!(sign(&state, &["Cart", "c"]), None);
        state.running.push(Tests { path: "/a.ts".into(), names: names(&["Cart", "a"]) });
        assert_eq!(sign(&state, &["Cart"]), Some(Sign::Runs));
        assert_eq!(sign(&state, &["Cart", "b"]), Some(Sign::Became(Outcome::Failed)));
        state.running = vec![Tests::in_path("/")];
        assert_eq!(sign(&state, &["Cart", "b"]), Some(Sign::Runs));
    }
}
