//! The signs of pull requests, of what others think of them, and of checks.

use casterm_git::github::{CheckState, OpinionState, PullState};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::*;

use crate::window::theme::ActiveTones;

/// How large a sign is beside words.
const SIGN: Pixels = px(14.0);

fn sign(icon: IconName, color: Hsla) -> Icon {
    Icon::new(icon).flex_none().size(SIGN).text_color(color)
}

pub fn of_pull(state: PullState, is_draft: bool, cx: &App) -> Icon {
    let theme = cx.theme();
    match state {
        PullState::Open if is_draft => sign(IconName::GitPullRequestDraft, cx.tones().ink.faint),
        PullState::Open => sign(IconName::GitPullRequest, theme.success),
        PullState::Merged => sign(IconName::GitMerge, theme.magenta),
        PullState::Closed => sign(IconName::GitPullRequestClosed, theme.danger),
    }
}

pub fn of_check(state: CheckState, cx: &App) -> Icon {
    let (theme, faint) = (cx.theme(), cx.tones().ink.faint);
    match state {
        CheckState::Passed => sign(IconName::CircleCheck, theme.success),
        CheckState::Failed => sign(IconName::CircleX, theme.danger),
        CheckState::Cancelled => sign(IconName::CircleSlash, theme.danger),
        CheckState::Runs => sign(IconName::LoaderCircle, theme.info),
        CheckState::Waits => sign(IconName::CircleDashed, faint),
        CheckState::Skipped => sign(IconName::CircleMinus, faint),
    }
}

/// What someone thinks of a pull request; nothing where that decides nothing.
pub fn of_opinion(state: OpinionState, cx: &App) -> Option<Icon> {
    match state {
        OpinionState::Approved => Some(sign(IconName::ThumbsUp, cx.theme().success)),
        OpinionState::ChangesRequested => Some(sign(IconName::FilePen, cx.theme().danger)),
        _ => None,
    }
}

fn now() -> u64 {
    std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs()
}

/// How many seconds ago something was.
pub fn since(time: Option<u64>) -> Option<u64> {
    Some(now().saturating_sub(time?))
}

/// How long something took, or takes so far.
pub fn took(started: Option<u64>, ended: Option<u64>) -> Option<String> {
    let seconds = ended.unwrap_or_else(now).checked_sub(started?)?;
    Some(match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{}:{:02} min", seconds / 60, seconds % 60),
        _ => format!("{}:{:02} h", seconds / 3600, seconds / 60 % 60),
    })
}

/// When something was, as one says it.
pub fn ago(time: u64) -> String {
    match crate::ui::elapsed(time).as_str() {
        "now" => "just now".to_owned(),
        time => format!("{time} ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::took;

    #[test]
    fn what_took_long_is_told_in_larger_units() {
        assert_eq!(took(None, Some(9)), None);
        assert_eq!(took(Some(5), Some(9)).as_deref(), Some("4 s"));
        assert_eq!(took(Some(0), Some(125)).as_deref(), Some("2:05 min"));
        assert_eq!(took(Some(0), Some(3_900)).as_deref(), Some("1:05 h"));
        assert_eq!(took(Some(9), Some(5)), None);
    }
}
