//! What a job of GitHub Actions wrote, by its steps.

use super::checks::{CheckState, Step};
use super::read::seconds;

/// A line of a log, without the signs in it that are for programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    pub text: String,
    pub mark: Mark,
}

/// What a line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Plain,
    /// What the lines after it are about.
    Title,
    /// A command that ran.
    Command,
    Warning,
    Error,
}

/// How the first line of a step begins.
const STARTS: [&str; 5] = [
    "##[group]Run ",
    "##[group]Pull down action image",
    "##[group]Build container for action use",
    "Post job cleanup.",
    "Cleaning up orphan processes",
];

/// The lines that each step wrote. A log has the time of each line and no word on its step, and of the steps only the
/// second is known in which they started: one that did so while the step before it still wrote begins where the runner
/// says what it runs.
pub fn by_step(log: &str, steps: &[Step]) -> Vec<Vec<LogLine>> {
    let mut lines = vec![Vec::new(); steps.len().max(1)];
    let mut at = 0;
    for line in log.lines() {
        let line = line.trim_start_matches('\u{feff}');
        let timed = line.split_once(' ').and_then(|(time, text)| Some((seconds(time)?, text)));
        let text = timed.map_or(line, |(_, text)| text);
        let begins = STARTS.iter().any(|start| text.starts_with(start));
        while let Some((time, _)) = timed
            && let Some((next, started)) = after(steps, at)
            && (started < time || started == time && begins)
        {
            at = next;
            if started == time {
                break;
            }
        }
        lines[at].extend(marked(text));
    }
    lines
}

/// The step after one that has something to say, and when it started.
fn after(steps: &[Step], at: usize) -> Option<(usize, u64)> {
    let ran = |(_, step): &(usize, &Step)| step.state != CheckState::Skipped;
    steps.iter().enumerate().skip(at + 1).find(ran).and_then(|(next, step)| Some((next, step.started?)))
}

/// A line as it is read, or none where it only ends others.
fn marked(text: &str) -> Option<LogLine> {
    let marks = [
        ("##[group]", Mark::Title),
        ("##[error]", Mark::Error),
        ("##[warning]", Mark::Warning),
        ("##[notice]", Mark::Plain),
        ("##[debug]", Mark::Plain),
        ("##[command]", Mark::Command),
        ("[command]", Mark::Command),
    ];
    if text.starts_with("##[endgroup]") {
        return None;
    }
    let marked = marks.into_iter().find_map(|(sign, mark)| Some((text.strip_prefix(sign)?, mark)));
    let (text, mark) = marked.unwrap_or((text, Mark::Plain));
    Some(LogLine { text: plain(text), mark })
}

/// A text without what colors it, and of a line that was written over again and again how it was in the end.
fn plain(text: &str) -> String {
    let (mut plain, mut chars) = (String::with_capacity(text.len()), text.chars());
    while let Some(char) = chars.next() {
        match char {
            '\u{1b}' => match chars.next() {
                // A sequence ends with the first character that is no parameter.
                Some('[') => drop(chars.find(|char| ('@'..='~').contains(char))),
                Some(']') => drop(chars.find(|char| matches!(char, '\u{7}' | '\\'))),
                _ => {}
            },
            '\r' => plain.clear(),
            '\t' => plain.push_str("    "),
            char if char.is_control() => {}
            char => plain.push(char),
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::{Mark, by_step};
    use crate::github::{CheckState, Step};

    #[test]
    fn a_log_is_told_apart_by_the_steps_that_wrote_it() {
        let step = |name: &str, state, started| Step { name: name.into(), state, started, ended: started };
        let started = |second| super::seconds(&format!("2026-12-27T14:00:{second:02}Z"));
        let steps = [
            step("Set up job", CheckState::Passed, started(1)),
            step("Test", CheckState::Failed, started(1)),
            step("Upload", CheckState::Skipped, started(5)),
            step("Post checkout", CheckState::Passed, started(5)),
            step("Complete job", CheckState::Passed, started(5)),
        ];
        let log = "\u{feff}2026-12-27T14:00:01.10Z Current runner version: '2.338.2'\n\
            2026-12-27T14:00:01.20Z ##[group]Runner Image\n\
            2026-12-27T14:00:01.20Z ##[endgroup]\n\
            2026-12-27T14:00:01.90Z ##[group]Run cargo test\n\
            2026-12-27T14:00:04.00Z \u{1b}[31mfailed\u{1b}[0m: 1\t2\r3 of 4\n\
            without a time\n\
            2026-12-27T14:00:05.10Z ##[error]Process completed with exit code 1.\n\
            2026-12-27T14:00:05.20Z Post job cleanup.\n\
            2026-12-27T14:00:05.30Z [command]/usr/bin/git version\n\
            2026-12-27T14:00:05.40Z Cleaning up orphan processes\n";
        let lines = by_step(log, &steps);
        let texts = |at: usize| lines[at].iter().map(|line| line.text.as_str()).collect::<Vec<_>>();
        assert_eq!(texts(0), ["Current runner version: '2.338.2'", "Runner Image"]);
        assert_eq!(texts(1), ["Run cargo test", "3 of 4", "without a time", "Process completed with exit code 1."]);
        assert!(lines[2].is_empty());
        assert_eq!(texts(3), ["Post job cleanup.", "/usr/bin/git version"]);
        assert_eq!(texts(4), ["Cleaning up orphan processes"]);
        assert_eq!([lines[1][0].mark, lines[1][3].mark, lines[3][1].mark], [Mark::Title, Mark::Error, Mark::Command]);
        assert_eq!(by_step(log, &[])[0].len(), 9, "one without steps has all of it");
    }
}
