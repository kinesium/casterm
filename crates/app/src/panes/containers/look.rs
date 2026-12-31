//! The signs of containers, and what is said of how they are.

use casterm_containers::{Act, Container, State};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use super::engine::Doing;
use crate::ui::elapsed;
use crate::window::theme::ActiveTones;

/// How large a sign is beside words.
const SIGN: Pixels = px(14.0);

/// How a container is, or that something is done with it.
pub fn sign(state: State, doing: Option<Doing>, cx: &App) -> Icon {
    let (tones, faint) = (cx.tones(), cx.tones().ink.faint);
    let (icon, color) = match state {
        _ if doing.is_some() => (IconName::LoaderCircle, tones.works.ink),
        State::Healthy => (IconName::CircleCheck, tones.done.ink),
        State::Up => (IconName::CircleDot, tones.done.ink),
        State::Starting => (IconName::LoaderCircle, tones.works.ink),
        State::Paused => (IconName::CirclePause, faint),
        State::Unhealthy | State::Refused => (IconName::CircleAlert, tones.failed.ink),
        State::OutOfMemory | State::Failed(_) => (IconName::CircleX, tones.failed.ink),
        State::Restarting(_) => (IconName::RotateCw, if state.is_bad() { tones.failed.ink } else { tones.works.ink }),
        State::Done => (IconName::CircleCheck, faint),
        State::Stopped => (IconName::CircleStop, faint),
        State::New => (IconName::CircleDashed, faint),
    };
    Icon::new(icon).flex_none().size(SIGN).text_color(color)
}

/// How a container is, in words, and since when.
pub fn words(container: &Container) -> String {
    let words = match container.state {
        State::New => "Not started yet".to_owned(),
        State::Refused => "Could not be started".to_owned(),
        State::Up => "Runs".to_owned(),
        State::Starting => "Not healthy yet".to_owned(),
        State::Healthy => "Healthy".to_owned(),
        State::Unhealthy => "Unhealthy".to_owned(),
        State::Paused => "Paused".to_owned(),
        State::Restarting(code) => format!("Ended with exit code {code}, and is started again"),
        State::Done => "Done".to_owned(),
        State::Stopped => "Stopped".to_owned(),
        State::OutOfMemory => "Ran out of memory".to_owned(),
        State::Failed(code) => format!("Failed with exit code {code}"),
    };
    let since = container.since.map(|since| match (elapsed(since).as_str(), container.state.is_up()) {
        ("now", true) => ", just started".to_owned(),
        ("now", false) => ", just now".to_owned(),
        (time, true) => format!(", up for {time}"),
        (time, false) => format!(", {time} ago"),
    });
    let again = match container.restarts {
        0 => String::new(),
        1 => ", started again once".to_owned(),
        times => format!(", started again {times} times"),
    };
    words + &since.unwrap_or_default() + &again
}

/// What is done now, for as long as it is.
pub fn doing_words(doing: Doing) -> &'static str {
    match doing {
        Doing::Act(Act::Start | Act::Resume) => "Starting…",
        Doing::Act(Act::Stop) => "Stopping…",
        Doing::Act(Act::Restart) => "Restarting…",
        Doing::Remove => "Removing…",
    }
}

/// Some names as one says them.
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [name] => name.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::listed;

    #[test]
    fn names_are_said_in_a_sentence() {
        let said = |names: &[&str]| listed(&names.iter().map(|name| name.to_string()).collect::<Vec<_>>());
        assert_eq!(
            [said(&[]), said(&["a"]), said(&["a", "b"]), said(&["a", "b", "c"])],
            ["", "a", "a and b", "a, b and c"]
        );
    }
}
