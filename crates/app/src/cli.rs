//! The command line: every [`Request`] is a command, beside the few that are not requests.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use casterm_proto::client::Connection;
use casterm_proto::request::{Browse, Debugging, NewAgent, NewReview, Open};
use casterm_proto::{PaneId, Request, paths};
use clap::{Parser, Subcommand};
use serde_json::Value;

/// A terminal for working with agents.
///
/// Without a command it opens the window. Every other command talks to the running Casterm, from any pane or shell.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// The folder to open as a session.
    folder: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Runs the daemon, which starts by itself when it is needed.
    Serve {
        #[arg(long, hide = true)]
        handover: Option<PathBuf>,
    },
    /// Speaks the Model Context Protocol on standard input and output, for agents that take their tools that way.
    Mcp,
    /// Prints what agents should know about Casterm.
    Skill {
        /// Puts it where agents share their skills instead, for those that take no MCP server from their terminal.
        #[arg(long)]
        install: bool,
    },
    /// Answers what kalfa asks of whoever has the sessions: a JSON document on standard input, and one on standard output.
    Kalfa { verb: crate::kalfa::Verb },
    #[command(flatten)]
    Request(Box<Request>),
}

pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Serve { handover }) => casterm_server::serve(handover),
        Some(Command::Mcp) => crate::mcp::serve(),
        Some(Command::Skill { install }) => skill(install),
        Some(Command::Kalfa { verb }) => crate::kalfa::answer(verb),
        Some(Command::Request(request)) => ask(*request),
        // A command that is not one is taken for a folder, so what is neither opens no window.
        None => match cli.folder {
            Some(folder) if !folder.is_dir() => bail!("{} is neither a command nor a folder", folder.display()),
            folder => {
                let folder = folder.map(|folder| folder.canonicalize().unwrap_or(folder));
                // A build that is being worked on has a window of its own beside that of the installed one.
                if !cfg!(debug_assertions) && shows_in_open_window(folder.as_deref()) {
                    return Ok(());
                }
                crate::window::open(folder)
            }
        },
    }
}

/// Brings the window that is open to the front, on a folder's session when one is given, and says whether there is one.
fn shows_in_open_window(folder: Option<&Path>) -> bool {
    // Where no daemon runs, no window does.
    let Ok(mut daemon) = Connection::open(&paths::socket()) else { return false };
    if daemon.ask(Request::Raise).is_err() {
        return false;
    }
    if let Some(path) = folder.map(Path::to_owned) {
        let _ = daemon.ask(Request::OpenSession { path, name: None, new: false, command: Vec::new() });
    }
    true
}

const SKILL: &str = include_str!("../assets/SKILL.md");

fn skill(install: bool) -> Result<()> {
    if !install {
        println!("{SKILL}");
        return Ok(());
    }
    // Where agents share theirs. Claude Code, which does not look there, has the MCP server in every pane.
    let file = paths::user_home().join(".agents/skills/casterm/SKILL.md");
    paths::write(&file, SKILL)?;
    println!("{}", paths::short(&file));
    Ok(())
}

fn ask(request: Request) -> Result<()> {
    let is_last = request == Request::Shutdown;
    let runs_tests = matches!(request, Request::Test { debug: false, .. });
    // Whose answer goes to a program was asked by one, such as an agent, which takes nobody's keyboard or view.
    let request = if std::io::stdout().is_terminal() { request } else { request.in_background() };
    match Connection::open_or_start(&paths::socket())?.ask(in_this_folder(request)?) {
        Ok(answer) => {
            print(&answer)?;
            let count = |outcome: &str| answer[outcome].as_u64().unwrap_or(0);
            // For what comes after it in a shell, only where they pass.
            if runs_tests && (count("failed") > 0 || count("passed") + count("skipped") == 0) {
                std::process::exit(1);
            }
            Ok(())
        }
        // A daemon that is gone before its answer arrives has ended as well.
        Err(_) if is_last => Ok(()),
        Err(error) => Err(error),
    }
}

/// The pane this runs in.
fn own_pane() -> Option<PaneId> {
    std::env::var(paths::PANE_VAR).ok().and_then(|pane| pane.parse().ok())
}

/// Fills in the current folder, which the daemon cannot know, and makes paths whole.
pub fn in_this_folder(mut request: Request) -> Result<Request> {
    let here = std::env::current_dir()?;
    let whole = |path: &mut PathBuf| {
        *path = if path.as_os_str().is_empty() { here.clone() } else { here.join(&*path) };
    };
    match &mut request {
        Request::NewTab { open: Open { cwd, .. }, .. }
        | Request::Split { open: Open { cwd, .. }, .. }
        | Request::Open { cwd, .. }
        | Request::NewAgent(NewAgent { cwd, .. })
        | Request::Review(NewReview { cwd, .. })
        | Request::Runs { cwd }
        | Request::Run { cwd, .. }
        | Request::StopRun { cwd, .. }
        | Request::Symbols { cwd, .. }
        | Request::Tests { cwd, .. }
        | Request::Variables { cwd, .. }
        | Request::Note { cwd, .. } => whole(cwd.get_or_insert_default()),
        Request::Board { paper }
        | Request::AddCard { paper, .. }
        | Request::MoveCard { paper, .. }
        | Request::Canvas { paper }
        | Request::Draw { paper, .. }
        | Request::CanvasImage { paper } => {
            whole(paper.cwd.get_or_insert_default());
            paper.path.iter_mut().for_each(whole);
        }
        Request::OpenSession { path, .. } => whole(path),
        Request::Definition { symbol, .. }
        | Request::Implementations { symbol, .. }
        | Request::Usages { symbol, .. }
        | Request::Hover { symbol, .. }
        | Request::Rename { symbol, .. } => whole(&mut symbol.path),
        Request::Diagnostics { paths, .. } => paths.iter_mut().for_each(whole),
        Request::Propose { path, text, .. } => [path, text].into_iter().for_each(whole),
        Request::Database { cwd, pane, .. } | Request::Http { cwd, pane, .. } | Request::Test { cwd, pane, .. } => {
            whole(cwd.get_or_insert_default());
            *pane = own_pane();
        }
        Request::Debug { cwd, pane, action } => {
            whole(cwd.get_or_insert_default());
            *pane = own_pane();
            if let Debugging::Break { path, .. } | Debugging::Clear { path, .. } = action {
                whole(path);
            }
        }
        Request::Browser { action: Browse::Upload { files, .. }, .. } => files.iter_mut().for_each(whole),
        Request::Browser { action: Browse::Open { address }, .. } if here.join(&*address).is_file() => {
            *address = format!("file://{}", here.join(&*address).display());
        }
        _ => {}
    }
    Ok(request)
}

/// An answer as people and agents read it, where it has such a text beside what is in it for programs.
pub fn as_text(answer: &Value) -> Option<&str> {
    answer.as_str().or(answer["text"].as_str())
}

/// Prints an answer: a text as it is, and anything else as JSON for the next program.
fn print(answer: &Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    if let Some(text) = as_text(answer) {
        return Ok(writeln!(out, "{text}")?);
    }
    match answer {
        Value::Null => {}
        Value::Object(fields)
            if fields.len() == 1 && fields.values().all(|value| !value.is_object() && !value.is_array()) =>
        {
            let value = fields.values().next().unwrap_or(&Value::Null);
            writeln!(out, "{}", value.as_str().map_or_else(|| value.to_string(), str::to_owned))?;
        }
        value if value["code"].is_array() => {
            let rows: Vec<&str> = value["code"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let words = |name: &str| value[name].as_str().unwrap_or_default();
            writeln!(out, "{}\n{}\n{}", qr_code(&rows), words("url"), words("works"))?;
        }
        value => writeln!(out, "{}", serde_json::to_string_pretty(value)?)?,
    }
    Ok(())
}

/// A code to point a phone at, two of its rows to a line, light on dark so every terminal shows it right.
fn qr_code(rows: &[&str]) -> String {
    let width = rows.first().map_or(0, |row| row.len());
    let light = |row: Option<&&str>, col: usize| row.is_none_or(|row| row.as_bytes().get(col) != Some(&b'1'));
    let edge = format!("\x1b[30;107m{}\x1b[0m", " ".repeat(width + 4));
    let line = |pair: &[&str]| {
        let cells: String = (0..width)
            .map(|col| match (light(pair.first(), col), light(pair.get(1), col)) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            })
            .collect();
        format!("\x1b[30;107m  {cells}  \x1b[0m")
    };
    let lines: Vec<String> = rows.chunks(2).map(line).collect();
    format!("{edge}\n{}\n{edge}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::CommandFactory;

    #[test]
    fn every_command_can_be_parsed() {
        Cli::command().debug_assert();
    }
}
