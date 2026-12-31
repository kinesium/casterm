//! What the daemon does for each request: every one of them is here, and what takes more than a line is in the module
//! its method names. What takes its time runs beside the core.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use casterm_proto::event::protocol;
use casterm_proto::request::Open;
use casterm_proto::{PaneId, Request, State};
use serde::Serialize;
use serde_json::{Value, json};

use crate::boards;
use crate::core::{Answer, Core};
use crate::runs::project;
use crate::terminals::Terminal;
use crate::testing::Which;

enum Outcome {
    Now(Result<Value>),
    Later(Pin<Box<dyn Future<Output = Result<Value>> + Send>>),
}

const DONE: Outcome = Outcome::Now(Ok(Value::Null));

fn now(result: Result<impl Serialize>) -> Outcome {
    Outcome::Now(result.and_then(|value| Ok(serde_json::to_value(value)?)))
}

fn later<T: Serialize>(work: impl Future<Output = Result<T>> + Send + 'static) -> Outcome {
    Outcome::Later(Box::pin(async move { Ok(serde_json::to_value(work.await?)?) }))
}

/// An answer that is about a new pane.
fn opened(pane: Result<PaneId>) -> Outcome {
    now(pane.map(|pane| json!({ "pane": pane })))
}

impl Core {
    pub(crate) fn request(&mut self, request: Request, answer: Answer) {
        let (languages, debugger) = (self.languages.clone(), self.debugger.clone());
        let outcome = match request {
            Request::State => now(Ok(&self.state)),
            Request::Panes { all, pane } => now(Ok(json!({ "text": self.overview(pane, all) }))),

            Request::OpenSession { path, name, new, command } => {
                let open = Open { command, ..Open::default() };
                now(self.open_session(&path, name, new, open).map(|session| json!({ "session": session })))
            }
            Request::CloseSession { session } => now(self.close_session(session)),
            Request::RenameSession { session, name } => now(self.arrange(|state| {
                state.session_mut(session).context("no such session")?.name = name;
                Ok(())
            })),
            Request::MoveSession { session, index } => now(self.arrange(|state| state.move_session(session, index))),

            Request::NewTab { session, name, pane, open } => opened(self.open_tab(session, pane, name, open)),
            Request::CloseTab { tab } => now(self.close_tab(tab)),
            Request::RenameTab { tab, name } => now(self.arrange(|state| {
                state.tab_mut(tab).context("no such tab")?.name = name.filter(|name| !name.trim().is_empty());
                Ok(())
            })),
            Request::MoveTab { tab, index, session } => now(self.arrange(|state| state.move_tab(tab, index, session))),

            Request::Split { pane, side, whole, open } => opened(self.split(pane, side, whole, open)),
            Request::MovePane { pane, target, side } => now(self.arrange(|state| state.move_pane(pane, target, side))),
            Request::PaneToTab { pane, index } => now(self.arrange(|state| state.pane_to_tab(pane, index))),
            Request::TabToPane { tab, target, side } => now(self.arrange(|state| state.tab_to_pane(tab, target, side))),
            Request::SwapPanes { a, b } => now(self.arrange(|state| state.swap_panes(a, b))),
            Request::Running { panes } => now(Ok(panes.into_iter().map(|pane| self.runs_in(pane)).collect::<Vec<_>>())),
            // The user's pane is no stand-in for one that is gone.
            Request::Close { pane: Some(gone) } if !self.state.panes.contains_key(&gone) => {
                now(Err::<(), _>(anyhow!("no such pane")))
            }
            Request::Close { pane } => now(self.pane_or_focused(pane).map(|pane| self.close_pane(pane))),
            Request::CloseAfterTurn { pane, result } => now(self.close_after_turn(pane, result)),
            Request::Restart { pane } => now(self.restart(pane).map(|()| self.tests_run_again(pane))),
            Request::Clear { pane } => now(self.terminal(pane).map(Terminal::clear_to_prompt)),
            Request::Focus { pane } => now(self.arrange(|state| state.focus(pane))),
            Request::Zoom { pane } => {
                let pane = self.pane_or_focused(pane);
                now(pane.and_then(|pane| self.arrange(|state| state.zoom(pane))))
            }
            Request::Resize { tab, path, index, share } => now(self.arrange(|state| {
                state.tab_mut(tab).context("no such tab")?.layout.resize(&path, index, share);
                Ok(())
            })),
            Request::Balance { tab } => now(self.arrange(|state| {
                state.tab_mut(tab).context("no such tab")?.layout.balance();
                Ok(())
            })),
            Request::Open { target, line, pane, cwd, background } => {
                let opened = self.open_target(&target, line, pane, cwd, background);
                now(opened.map(|pane| pane.map(|pane| json!({ "pane": pane }))))
            }

            Request::Location { pane } => now(Ok(match self.location(pane) {
                Some(location) => {
                    let mut answer = json!(location);
                    answer["text"] = json!(location.to_string());
                    answer
                }
                None => json!({ "text": "No editor is open beside you." }),
            })),
            Request::Review(review) => later(self.review(review)),
            Request::Reverted { conversation, pane } => now(Ok(self.take_reverted(conversation, pane))),
            Request::Propose { path, text, pane } => return self.propose(path, text, pane, answer),

            Request::Send { pane, text, enter } => return self.type_into(pane, &text, enter, answer),
            Request::Prompt { pane, text, now: at_once } => now(self.prompt(pane, text, at_once)),
            Request::Press { pane, keys } => return self.press(pane, &keys, answer),
            Request::Read { pane, lines, ansi } => {
                now(self.terminal(pane).and_then(|terminal| Ok(json!({ "text": terminal.engine.text(lines, ansi)? }))))
            }
            Request::Wait { pane, until, text, timeout } => return self.wait(pane, until, text, timeout, answer),
            Request::Report { pane, report } => now(pane.context("which pane?").map(|pane| self.report(pane, report))),
            Request::Reply { pane, answer } => now(self.reply(pane, answer)),
            Request::Notify { title, body, pane } => {
                self.notify(pane, title, body);
                DONE
            }
            Request::NewAgent(agent) => {
                let started = self.new_agent(agent);
                later(async move { Ok(json!({ "pane": started.await? })) })
            }

            Request::Definition { symbol, patience } => {
                later(async move { languages.definition(&symbol, patience.time()).await })
            }
            Request::Implementations { symbol, patience } => {
                later(async move { languages.implementations(&symbol, patience.time()).await })
            }
            Request::Usages { symbol, patience } => {
                later(async move { languages.usages(&symbol, patience.time()).await })
            }
            Request::Symbols { name, cwd, ready, patience } => {
                let folder = self.folder(cwd, None);
                let wait = (!ready).then(|| patience.time());
                later(async move { languages.symbols(&project(folder), &name, wait).await })
            }
            Request::Hover { symbol, patience } => {
                later(async move { languages.hover(&symbol, patience.time()).await })
            }
            Request::Rename { symbol, to, patience } => {
                later(async move { languages.rename(&symbol, &to, patience.time()).await })
            }
            Request::Diagnostics { paths, patience } => {
                later(async move { languages.diagnostics(&paths, patience.time()).await })
            }
            Request::Lsp { path, lsp, params } => later(async move { languages.ask(&path, &lsp, params).await }),
            Request::LspText { path, text: None, .. } => {
                languages.release(Some(&path));
                DONE
            }
            Request::LspText { path, text: Some(text), saved } => {
                // Here and not in the work, so that what is asked next is about this text.
                let text = Arc::from(text);
                let before = languages.hold(&path, Arc::clone(&text));
                debugger.keep_with_lines(&path, before.as_deref(), &text);
                later(async move {
                    languages.tell(&path, saved).await;
                    if saved {
                        debugger.saved(&path).await;
                    }
                    Ok(())
                })
            }
            Request::Format { path } => later(async move { Ok(json!({ "text": languages.format(&path).await? })) }),

            Request::Runs { cwd } => later(self.runs(cwd)),
            Request::Run { name, cwd } => later(self.start(name, cwd)),
            Request::StopRun { name, cwd } => now(self.stop(&name, cwd).map(|_| ())),

            Request::Tests { like, failed, cwd } => later(self.tests(cwd, like, failed)),
            Request::Test { at, failed, again, debug, cwd, tests, pane } => {
                let which = match (failed, again) {
                    (true, _) => Which::Failed,
                    (_, true) => Which::Again,
                    _ => Which::These { at, tests },
                };
                later(self.test(cwd, pane, which, debug))
            }
            Request::Tested { cwd } => later(self.tell_tests(cwd)),

            Request::Debug { cwd, pane, action } => later(self.debug(cwd, pane, action)),
            Request::Variables { cwd, reference } => {
                let folder = self.folder(cwd, None);
                later(async move { debugger.variables(&folder, reference).await })
            }

            Request::Database { on, cwd, pane, action } => return self.database(on, cwd, pane, action, answer),
            Request::Data { root, on, action } => later(self.data(root, on, action)),

            Request::Http { cwd, pane, action } => return self.http(cwd, pane, action, answer),
            Request::Exchange { root, action } => later(self.exchange(root, action)),

            Request::Board { paper } => later(self.board_of(paper).ask(boards::show)),
            Request::AddCard { text, column, paper } => {
                later(self.board_of(paper).ask(move |board| boards::add(board, &text, column.as_deref())))
            }
            Request::MoveCard { card, column, paper } => {
                later(self.board_of(paper).ask(move |board| boards::move_card(board, &card, &column)))
            }
            Request::Note { name, text, cwd } => now(self.note(&name, &text, cwd)),
            Request::Canvas { paper } => now(self.canvas(paper)),
            Request::Draw { elements, erase, paper } => now(self.draw(elements, &erase, paper)),
            Request::CanvasImage { paper } => now(self.canvas_image(paper)),

            Request::Browser { pane, dialog, action } => return self.browse(pane, dialog, action, answer),

            Request::RemoteOn { bind, tailscale, new_code } => now(self.remote_on(bind, tailscale, new_code)),
            Request::RemoteOff => {
                self.remote_off();
                DONE
            }
            Request::Remote => now(Ok(self.remote())),

            Request::Protocol => now(Ok(json!(protocol()))),
            Request::Upgrade { program } => {
                // Answered first: a daemon that becomes another one has nothing left to say.
                let _ = answer.send(Ok(Value::Null));
                let core = self.messages.clone();
                self.runtime.spawn(async move {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    // Unlike the terminals' programs, these are not handed over.
                    debugger.end_all().await;
                    languages.end().await;
                    Self::then(&core, move |core| {
                        if let Err(error) = core.upgrade(program) {
                            core.notify(None, "Casterm is not upgraded".into(), format!("{error:#}"));
                        }
                    })
                    .await
                });
                return;
            }
            Request::Raise => return self.ask_window(Request::Raise, answer),
            Request::Shutdown => {
                let core = self.messages.clone();
                self.runtime.spawn(async move {
                    // They would outlive their debuggers.
                    debugger.end_all().await;
                    Self::then(&core, |core| {
                        core.shut_down();
                        let _ = answer.send(Ok(Value::Null));
                    })
                    .await
                });
                return;
            }

            Request::Shows { pane, content, title } => now(self.arrange(|state| {
                let pane = state.panes.get_mut(&pane).context("no such pane")?;
                (pane.content, pane.title) = (content, title);
                Ok(())
            })),
            Request::Editing { pane, location } => {
                self.editing(pane, location);
                DONE
            }
            Request::Reverts { pane, path, changes, undone } => now(self.note_revert(pane, path, changes, undone)),
            Request::Decide { pane, accepted, reason } => now(self.decide(pane, accepted, reason.trim())),
            Request::Colors(colors) => {
                let are_others = self.colors != colors;
                let told = self.terminals.values_mut().try_for_each(|terminal| {
                    terminal.engine.set_colors(&colors)?;
                    if let Some(report) = terminal.engine.encode_colors(colors.dark).filter(|_| are_others) {
                        terminal.pty.write(report);
                    }
                    Ok(())
                });
                self.colors = colors;
                now(told)
            }
            Request::Page { dark, light } => {
                self.page_colors = [dark, light];
                DONE
            }
            Request::Answer { id, result } => {
                self.window_answered(id, result);
                DONE
            }
            Request::Subscribe { .. } | Request::Attach { .. } => {
                Outcome::Now(Err(anyhow!("only a connection of its own can ask this")))
            }
        };
        match outcome {
            Outcome::Now(result) => drop(answer.send(result.map_err(|error| format!("{error:#}")))),
            Outcome::Later(work) => {
                self.runtime.spawn(async move { answer.send(work.await.map_err(|error| format!("{error:#}"))) });
            }
        }
    }

    /// Changes the arrangement, which every window is told of.
    pub(crate) fn arrange(&mut self, change: impl FnOnce(&mut State) -> Result<()>) -> Result<()> {
        self.changed();
        change(&mut self.state)
    }
}
