//! The user's environment, for a program that was not started from a shell.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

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
