//! Passwords of databases the user added, in the system's keychain.
//!
//! They go through the system's own tool: a keychain gives what an app has stored to that very build of it, so with
//! each new version of Casterm the user would be asked for every password again.

use std::io::Write;
use std::process::{Command, Stdio};

use anyhow::{Result, ensure};

use crate::Secret;

const TOOL: &str = "/usr/bin/security";
const SERVICE: &str = "Casterm";

/// Keeps a password for an address, in place of the one it has.
pub fn keep(address: &str, password: &Secret) -> Result<()> {
    ensure!(
        cfg!(target_os = "macos"),
        "a password can only be kept in a Mac's keychain; name the address in .env instead"
    );
    // Written into the tool, and not on its command line, which every program sees.
    let bytes: String = password.reveal().bytes().map(|byte| format!("{byte:02x}")).collect();
    let mut tool =
        Command::new(TOOL).arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let wanted = format!("add-generic-password -U -s {SERVICE} -a {} -X {bytes}\n", quoted(address));
    if let Some(mut stdin) = tool.stdin.take() {
        stdin.write_all(wanted.as_bytes())?;
    }
    let done = tool.wait_with_output()?;
    ensure!(done.status.success(), "the keychain does not take it: {}", String::from_utf8_lossy(&done.stderr).trim());
    Ok(())
}

pub fn password(address: &str) -> Option<Secret> {
    let asked = Command::new(TOOL).args(["find-generic-password", "-g", "-s", SERVICE, "-a", address]).output().ok()?;
    // It is told with what went wrong, for people to read.
    let told = String::from_utf8_lossy(&asked.stderr).into_owned();
    read(told.lines().find_map(|line| line.strip_prefix("password: "))?).map(Secret::new)
}

pub fn forget(address: &str) {
    let forgetting = ["delete-generic-password", "-s", SERVICE, "-a", address];
    let _ = Command::new(TOOL).args(forgetting).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// A password as the tool tells it: in quotes, or in hexadecimal where it has more than letters.
fn read(told: &str) -> Option<String> {
    if let Some(hexadecimal) = told.strip_prefix("0x") {
        let digits = hexadecimal.split_whitespace().next()?;
        let bytes = (0..digits.len()).step_by(2).map(|at| u8::from_str_radix(digits.get(at..at + 2)?, 16).ok());
        return String::from_utf8(bytes.collect::<Option<_>>()?).ok();
    }
    Some(told.strip_prefix('"')?.strip_suffix('"')?.to_owned())
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn a_password_is_read_as_the_tool_tells_it() {
        assert_eq!(read(r#""pl"ain""#).as_deref(), Some(r#"pl"ain"#));
        assert_eq!(read(r#"0x68C3A9  "h\303\251""#).as_deref(), Some("hé"));
        assert_eq!(read("").as_deref(), None);
    }
}
