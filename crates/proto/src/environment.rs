//! The user's environment, for a program that was not started from a shell.

use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// What the user's login shell sets, read once. An app opened from the Finder has none of it, such as the path to their
/// tools. Empty where this program was started from a shell, and so has it already.
pub fn of_user() -> &'static [(String, String)] {
    static VARIABLES: OnceLock<Vec<(String, String)>> = OnceLock::new();
    VARIABLES.get_or_init(|| if std::env::var_os("SHLVL").is_some() { Vec::new() } else { read() })
}

fn read() -> Vec<(String, String)> {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
    // Marked, since a shell's files may print anything before.
    let read = Command::new(shell)
        .args(["-l", "-i", "-c", "printf CASTERM-ENV; env -0"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = read else { return Vec::new() };
    let text = String::from_utf8_lossy(&output.stdout);
    let Some((_, variables)) = text.split_once("CASTERM-ENV") else { return Vec::new() };
    let variables = variables.split('\0').filter_map(|variable| variable.split_once('='));
    let of_the_user = variables.filter(|(name, _)| !["_", "SHLVL", "PWD", "OLDPWD"].contains(name));
    of_the_user.map(|(name, value)| (name.to_owned(), value.to_owned())).collect()
}
