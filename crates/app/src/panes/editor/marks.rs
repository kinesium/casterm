//! What the gutter shows beside lines: breakpoints, where the debugger stopped, what became of tests, and what changed
//! since the last commit.

use std::ops::Range;
use std::path::Path;

use casterm_git::{Origin, Repo, parse_diff};
use casterm_lang::text;
use casterm_proto::debugger::{Breakpoint, DebuggerState, Program};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{LineDecoration, LineDecorationProvider};
use gpui_kit::*;

use crate::panes::{requests, testing};

/// What has a sign beside its line, of which there is room for one.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    pub debugger: DebugMarks,
    /// The rows with what can be started from them.
    pub starts: Vec<(usize, Start)>,
}

/// A test or a request, with what became of it the last time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Test(Option<testing::Sign>),
    Request(Option<requests::Sign>),
}

impl Start {
    fn sign(self, cx: &App) -> (IconName, Hsla) {
        let sign = match self {
            Self::Test(sign) => sign.map(|sign| (sign.icon(), sign.color(cx))),
            Self::Request(sign) => sign.map(|sign| (sign.icon(), sign.color(cx))),
        };
        sign.unwrap_or_else(|| (IconName::Play, cx.theme().muted_foreground.opacity(0.75)))
    }
}

impl Marks {
    /// Moves them along with their lines at once, before whoever knows says where they are now.
    pub fn moved(&mut self, before: &str, now: &str) {
        let Self { debugger: DebugMarks { breakpoints, stopped }, starts } = self;
        let rows: Vec<&mut usize> = breakpoints
            .iter_mut()
            .map(|(row, ..)| row)
            .chain(starts.iter_mut().map(|(row, _)| row))
            .chain(stopped.as_mut())
            .collect();
        let known: Vec<usize> = rows.iter().map(|row| **row).collect();
        rows.into_iter().zip(text::moved(before, now, &known)).for_each(|(row, to)| *row = to);
    }

    pub fn is_empty(&self) -> bool {
        let DebugMarks { breakpoints, stopped } = &self.debugger;
        breakpoints.is_empty() && stopped.is_none() && self.starts.is_empty()
    }
}

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let mut marks = self.debugger.marks(&rows, cx);
        let starts = self.starts.iter().filter(|(row, _)| rows.contains(row));
        let starts = starts.filter(|(row, _)| !marks.iter().any(|mark| mark.row() == *row));
        let starts = starts.map(|(row, start)| {
            let (icon, color) = start.sign(cx);
            LineDecoration::new(*row).with_gutter_icon(icon.path(), color)
        });
        let starts: Vec<LineDecoration> = starts.collect();
        marks.extend(starts);
        marks.sort_by_key(LineDecoration::row);
        marks
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

/// Breakpoints and the stopped line of one file, by rows from 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DebugMarks {
    /// Each with whether the debugger could set it.
    breakpoints: Vec<(usize, Does, bool)>,
    stopped: Option<usize>,
}

/// What a breakpoint does once a program comes to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Does {
    Stop,
    /// Stops where its condition holds.
    StopWhere,
    /// Writes something and goes on.
    Write,
}

impl Does {
    fn of(breakpoint: &Breakpoint) -> Self {
        match breakpoint {
            Breakpoint { log: Some(_), .. } => Self::Write,
            Breakpoint { condition: Some(_), .. } => Self::StopWhere,
            _ => Self::Stop,
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Stop => IconName::CircleDot,
            Self::StopWhere => IconName::CircleEqual,
            Self::Write => IconName::Diamond,
        }
    }
}

impl DebugMarks {
    pub fn of(path: &Path, state: &DebuggerState) -> Self {
        let row = |line: u32| line.saturating_sub(1) as usize;
        let own = state.breakpoints.iter().filter(|it| it.path == path);
        let mut breakpoints: Vec<_> = own.map(|it| (row(it.line), Does::of(it), it.verified)).collect();
        breakpoints.sort_unstable();
        let mut places = state.programs.iter().filter_map(Program::place);
        let stopped = places.find(|(file, _)| *file == path).map(|(_, line)| row(line));
        Self { breakpoints, stopped }
    }

    fn marks(&self, rows: &Range<usize>, cx: &App) -> Vec<LineDecoration> {
        let theme = cx.theme();
        let mut marks: Vec<LineDecoration> = self
            .breakpoints
            .iter()
            .filter(|(row, ..)| rows.contains(row) && self.stopped != Some(*row))
            .map(|(row, does, verified)| {
                let color = match does {
                    _ if !verified => theme.muted_foreground,
                    Does::Write => theme.info,
                    Does::Stop | Does::StopWhere => theme.danger,
                };
                LineDecoration::new(*row)
                    .with_background(color.opacity(0.09))
                    .with_gutter_icon(does.icon().path(), color)
            })
            .collect();
        if let Some(row) = self.stopped.filter(|row| rows.contains(row)) {
            marks.push(
                LineDecoration::new(row)
                    .with_background(theme.warning.opacity(0.2))
                    .with_gutter_icon(IconName::ArrowRight.path(), theme.warning),
            );
        }
        marks
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Removed,
}

/// The rows of a file that differ from the last commit; a row before which lines were removed is an empty range.
pub fn changes(path: &Path) -> Vec<(Range<usize>, Change)> {
    let Ok(repo) = Repo::at(path) else { return Vec::new() };
    let relative = path.strip_prefix(&repo.root).unwrap_or(path).to_string_lossy().into_owned();
    let Ok(diff) = repo.run(&["diff", "--no-ext-diff", "-U0", "HEAD", "--", &relative]) else { return Vec::new() };
    let hunks = parse_diff(&diff).into_iter().flat_map(|file| file.hunks);
    hunks
        .map(|hunk| {
            let count = |origin| hunk.lines.iter().filter(|line| line.origin == origin).count();
            let (added, removed) = (count(Origin::Added), count(Origin::Removed));
            // Without context, git gives the line before a removal.
            let start = if added == 0 { hunk.new_start } else { hunk.new_start.saturating_sub(1) };
            let change = match (added, removed) {
                (0, _) => Change::Removed,
                (_, 0) => Change::Added,
                _ => Change::Modified,
            };
            (start..start + added, change)
        })
        .collect()
}
