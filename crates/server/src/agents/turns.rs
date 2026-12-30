//! What waits until an agent's turn has ended: its next prompt, or that its pane closes. Whoever sends an agent a prompt
//! this way types into nobody's sentence and into no question, which [`Core::type_into`] would.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use casterm_proto::{AfterTurn, AgentState, PaneId, Then};
use casterm_term::{Key, KeyAction, KeyPress, Mods};
use serde_json::{Value, json};

use crate::agents::STATUS_LINES;
use crate::core::Core;

/// How long a program has to take in what was pasted before Enter comes.
const TAKES_PASTE: Duration = Duration::from_millis(120);
/// An agent that has not begun to work on a prompt after this long will not, as one that only prints an answer.
const BEGINS_WITHIN: Duration = Duration::from_secs(5);
/// The same for its first one, which it gets as it starts.
const STARTS_WITHIN: Duration = Duration::from_secs(60);

impl Core {
    /// Gives an agent its next prompt: at once if it can take it, and otherwise after its turn, unless it is to have it
    /// now or never.
    pub(crate) fn prompt(&mut self, pane: PaneId, text: String, now: bool) -> Result<Value> {
        let next = self.state.after_turns.iter().find(|next| next.pane == pane).map(|next| match next.then {
            Then::Begin => "it was given a prompt just now",
            Then::Prompt(_) => "another prompt waits for it",
            Then::Close { .. } => "it closes after its turn",
        });
        let busy = self.busy(pane)?;
        let why = next.or(busy);
        Ok(match why {
            None => {
                self.give(pane, &text)?;
                json!({ "taken": true, "text": "The agent has it." })
            }
            Some(why) if now => json!({ "taken": false, "why": why, "text": format!("Not taken: {why}.") }),
            Some(why) => {
                wait_with(&mut self.state.after_turns, AfterTurn { pane, then: Then::Prompt(text) });
                self.changed();
                // Only its close may have been in the way.
                self.turn_may_have_ended(pane);
                json!({ "taken": true, "text": format!("The agent gets it once it can take it: {why}.") })
            }
        })
    }

    pub(crate) fn close_after_turn(&mut self, pane: PaneId, result: Option<String>) -> Result<()> {
        ensure!(self.state.panes.contains_key(&pane), "there is no pane {pane}");
        wait_with(&mut self.state.after_turns, AfterTurn { pane, then: Then::Close { result } });
        self.changed();
        self.turn_may_have_ended(pane);
        Ok(())
    }

    /// Does what waits first in a pane, if its agent's turn has ended.
    pub(crate) fn turn_may_have_ended(&mut self, pane: PaneId) {
        let Some(at) = self.state.after_turns.iter().position(|next| next.pane == pane) else { return };
        let is_closing = match self.state.after_turns[at].then {
            Then::Begin => return,
            Then::Prompt(_) => false,
            Then::Close { .. } => true,
        };
        let is_free = match self.busy(pane) {
            Ok(why) => why.is_none(),
            // Nothing works there that a close would cut off.
            Err(_) => is_closing,
        };
        // Nothing closes under the user's eyes.
        let is_looked_at = is_closing && self.terminals.get(&pane).is_some_and(|terminal| terminal.focused());
        if !is_free || is_looked_at {
            return;
        }
        match self.state.after_turns.remove(at).then {
            Then::Begin => {}
            Then::Prompt(text) => drop(self.give(pane, &text)),
            Then::Close { result } => {
                let title = self.state.panes.get(&pane).map(|pane| pane.title.clone()).unwrap_or_default();
                self.close_pane(pane);
                if let Some(result) = result {
                    self.notify(None, format!("{title} is done"), result);
                }
            }
        }
        self.changed();
    }

    /// Why an agent cannot take a prompt now; nothing when it can.
    fn busy(&self, id: PaneId) -> Result<Option<&'static str>> {
        let pane = self.state.panes.get(&id).with_context(|| format!("there is no pane {id}"))?;
        let terminal = self.terminals.get(&id).with_context(|| format!("pane {id} has no terminal"))?;
        let Some(state) = pane.agent_state() else {
            ensure!(!pane.content.is_shell() && pane.exited.is_none(), "no agent runs in pane {id}");
            return Ok(Some("it is starting"));
        };
        let screen = terminal.engine.text(Some(STATUS_LINES), true).unwrap_or_default();
        Ok(match state {
            AgentState::Working => Some("its turn has not ended"),
            AgentState::Blocked => Some("it asks the user something"),
            _ if is_written(&screen) => Some("the user is writing in its input"),
            _ => None,
        })
    }

    pub(crate) fn started_with_prompt(&mut self, pane: PaneId) {
        self.begins(pane, STARTS_WITHIN);
    }

    /// Types a prompt into an agent's input, and Enter after it.
    fn give(&mut self, pane: PaneId, text: &str) -> Result<()> {
        let terminal = self.terminal(pane)?;
        let enter =
            KeyPress { key: Key::Enter, mods: Mods::empty(), text: None, unshifted: None, action: KeyAction::Press };
        let (paste, enter) = (terminal.engine.encode_paste(text)?, terminal.engine.encode_key(&enter)?);
        let input = terminal.pty.input();
        self.runtime.spawn(async move {
            let _ = input.send_async(paste).await;
            tokio::time::sleep(TAKES_PASTE).await;
            let _ = input.send_async(enter).await;
        });
        self.begins(pane, BEGINS_WITHIN);
        Ok(())
    }

    /// Has an agent count as busy until it works on the prompt it got, or so long at most.
    fn begins(&mut self, pane: PaneId, within: Duration) {
        if let Some(terminal) = self.terminals.get_mut(&pane) {
            terminal.begins_by = Some(Instant::now() + within);
            self.state.after_turns.insert(0, AfterTurn { pane, then: Then::Begin });
            self.changed();
        }
    }

    pub(crate) fn begun(&mut self, pane: PaneId) {
        if let Some(terminal) = self.terminals.get_mut(&pane) {
            terminal.begins_by = None;
        }
        self.state.after_turns.retain(|next| next.pane != pane || next.then != Then::Begin);
    }
}

/// Puts something among what waits: last, but a prompt before its pane closes, which would take it along.
fn wait_with(waits: &mut Vec<AfterTurn>, next: AfterTurn) {
    let closes = |it: &AfterTurn| it.pane == next.pane && matches!(it.then, Then::Close { .. });
    let at = matches!(next.then, Then::Prompt(_)).then(|| waits.iter().position(closes)).flatten();
    waits.insert(at.unwrap_or(waits.len()), next);
}

/// Whether something the user typed stands in an agent's input, which is the last line of its screen that has the mark
/// of one. What it suggests there itself is dim.
fn is_written(screen: &str) -> bool {
    let inputs = screen.lines().rev().map(without_dim).filter_map(|line| {
        let inside = line.trim_start().trim_start_matches(['│', '┃', '║', '|']).trim_start();
        let input = inside.strip_prefix(['❯', '›', '>'])?;
        input.is_empty().then_some("").or(input.strip_prefix([' ', '\u{a0}'])).map(str::to_owned)
    });
    let typed = |input: String| !input.trim_matches(|c: char| c.is_whitespace() || "│┃║|█".contains(c)).is_empty();
    inputs.map(typed).next().unwrap_or(false)
}

/// A line's text without escape codes, and without what is dim in it.
fn without_dim(line: &str) -> String {
    let (mut text, mut dim) = (String::new(), false);
    let mut rest = line;
    while let Some(at) = rest.find('\u{1b}') {
        if !dim {
            text.push_str(&rest[..at]);
        }
        let code = rest[at + 1..].strip_prefix('[');
        let Some((code, end)) = code.and_then(|code| Some((code, code.find(|c: char| c.is_ascii_alphabetic())?)))
        else {
            rest = &rest[at + 1..];
            continue;
        };
        if code[end..].starts_with('m') {
            // A color has numbers of its own, which say nothing of this.
            let mut numbers = code[..end].split(';');
            while let Some(number) = numbers.next() {
                match number {
                    "2" => dim = true,
                    "" | "0" | "22" => dim = false,
                    "38" | "48" | "58" => {
                        let more = if numbers.next() == Some("2") { 3 } else { 1 };
                        numbers.by_ref().take(more).for_each(drop);
                    }
                    _ => {}
                }
            }
        }
        rest = &code[end + 1..];
    }
    if !dim {
        text.push_str(rest);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_that_comes_after_a_close_is_given_before_it() {
        let prompt = |pane, text: &str| AfterTurn { pane, then: Then::Prompt(text.into()) };
        let close = |pane| AfterTurn { pane, then: Then::Close { result: None } };
        let mut waits = Vec::new();
        for next in [close(1), prompt(2, "a"), close(2), prompt(2, "b"), prompt(1, "c"), prompt(3, "d")] {
            wait_with(&mut waits, next);
        }
        assert_eq!(waits, [prompt(1, "c"), close(1), prompt(2, "a"), prompt(2, "b"), close(2), prompt(3, "d")]);
    }

    #[test]
    fn what_the_user_typed_is_told_from_an_empty_input() {
        let claude = |input: &str| format!("● All tests pass.\n\n──────\n{input}\n──────\n  ? for shortcuts");
        assert!(!is_written(&claude("❯ ")));
        assert!(!is_written(&claude("❯")));
        assert!(is_written(&claude("❯ and then the")));
        assert!(!is_written(&claude("❯ \u{1b}[2mTry \"fix the tests\"\u{1b}[0m")));
        assert!(is_written(&claude("\u{1b}[38;2;2;2;2m❯\u{1b}[0m also")));
        let castro = |input: &str| format!("> a quote\n╭────────╮\n│ {input}   │\n╰─ / commands ──╯\n  work  main");
        assert!(!is_written(&castro("❯ █")));
        assert!(is_written(&castro("❯ carry on█")));
        // An agent whose input has no mark that is known is taken at its word.
        assert!(!is_written("Ready.\n$"));
    }
}
