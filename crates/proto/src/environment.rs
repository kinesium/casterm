//! The user's environment, for a program that was not started from a shell, and what `.env` files add to it.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

pub type Variables = BTreeMap<String, String>;

/// A program of the user's, with the variables it has in their shell, such as where it is and where a git hook's tools
/// are.
pub fn program(name: &str) -> Command {
    let mut program = Command::new(name);
    program.envs(of_user().iter().map(|(name, value)| (name, value)));
    program
}

/// Longer than any shell takes to start that is not waiting for something.
const PATIENCE: Duration = Duration::from_secs(10);

/// What the user's login shell sets, read once. An app opened from the Finder has none of it, such as the path to their
/// tools. Empty where this program was started from a shell, and so has it already.
pub fn of_user() -> &'static [(String, String)] {
    static VARIABLES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    VARIABLES.get_or_init(|| if std::env::var_os("SHLVL").is_some() { Vec::new() } else { read().unwrap_or_default() })
}

fn read() -> Option<Vec<(String, String)>> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    // Marked, since a shell's files may print anything before.
    let mut shell = Command::new(shell)
        .args(["-l", "-i", "-c", "printf CASTERM-ENV; env -0"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let (mut output, (written, read)) = (shell.stdout.take()?, mpsc::channel());
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = output.read_to_end(&mut text);
        let _ = written.send(text);
    });
    let text = read.recv_timeout(PATIENCE);
    let _ = shell.kill();
    let _ = shell.wait();
    let text = String::from_utf8_lossy(&text.ok()?).into_owned();
    let (_, variables) = text.split_once("CASTERM-ENV")?;
    let variables = variables.split('\0').filter_map(|variable| variable.split_once('='));
    let of_the_user = variables.filter(|(name, _)| !["_", "SHLVL", "PWD", "OLDPWD"].contains(name));
    Some(of_the_user.map(|(name, value)| (name.to_owned(), value.to_owned())).collect())
}

/// What a `.env` file sets. None where there is no such file.
pub fn variables_of(file: &Path) -> Variables {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let mut variables = Variables::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches("export ");
        let Some((name, value)) = line.split_once('=').filter(|_| !line.starts_with('#')) else { continue };
        let value = value.trim();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'' | '`')) => {
                let inside = &value[1..];
                let inside = &inside[..inside.find(quote).unwrap_or(inside.len())];
                if quote == '\'' { inside.to_owned() } else { expand(inside, &variables) }
            }
            // A comment comes after a space, or it is a part of a password.
            _ => expand(value.split(" #").next().unwrap_or_default().trim(), &variables),
        };
        variables.insert(name.trim().to_owned(), value);
    }
    variables
}

/// A text with the variables it names, as `$NAME`, `${NAME}` or `${NAME:-otherwise}`.
pub fn expand(text: &str, variables: &Variables) -> String {
    let mut expanded = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        expanded.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            expanded.push('$');
            rest = after;
        } else if let Some(end) = rest.strip_prefix('{').and_then(closing) {
            let inside = &rest[1..=end];
            let name = inside.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(inside.len());
            let (name, otherwise) = inside.split_at(name);
            let value = variables.get(name).filter(|value| !(value.is_empty() && otherwise.starts_with(':')));
            let otherwise = otherwise.trim_start_matches(':').strip_prefix('-');
            expanded.push_str(&value.cloned().or_else(|| Some(expand(otherwise?, variables))).unwrap_or_default());
            rest = &rest[end + 2..];
        } else {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            let name = &rest[..end];
            match variables.get(name) {
                Some(value) => expanded.push_str(value),
                // Whoever has a dollar in a password rarely thinks of variables.
                None => {
                    expanded.push('$');
                    expanded.push_str(name);
                }
            }
            rest = &rest[end..];
        }
    }
    expanded.push_str(rest);
    expanded
}

/// Where the brace closes that was opened right before a text.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 1;
    text.char_indices()
        .find(|(_, c)| {
            depth += match c {
                '{' => 1,
                '}' => -1,
                _ => 0,
            };
            depth == 0
        })
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::Variables;

    #[test]
    fn variables_are_expanded_as_compose_does() {
        let variables = Variables::from([("A".into(), "1".into()), ("EMPTY".into(), String::new())]);
        let expand = |text: &str| super::expand(text, &variables);
        assert_eq!(expand("$A-${A}-${B:-x${A}}-${B-y}-${EMPTY:-z}-${EMPTY-z}-$$A-${B:?no}"), "1-1-x1-y-z--$A-");
        assert_eq!((expand("pa$$word$"), expand("a$b")), ("pa$word$".into(), "a$b".into()));
    }
}
