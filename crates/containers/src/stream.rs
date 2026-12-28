//! Docker commands that go on until they are let go of, as those do that tell of what happens.

use std::io::PipeReader;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Stdio};

use casterm_proto::environment::program;

use crate::engine::{Result, not_run, ready};

pub(crate) struct Stream(Child);

/// Runs a command, and ends it with all that it started once the input closes. That happens however the program ends
/// that holds the other end, also where it has no time left to end anything itself.
const UNTIL_LET_GO: &str = r#""$@" & exec >&- 2>&-; read -r _; kill -TERM -$$"#;

impl Stream {
    /// Starts docker, and gives what it writes: what goes wrong as well, in its place among the rest.
    pub fn start(arguments: &[&str]) -> Result<(Self, PipeReader)> {
        Self::of("docker", arguments)
    }

    fn of(command: &str, arguments: &[&str]) -> Result<(Self, PipeReader)> {
        let (from, to) = std::io::pipe().map_err(not_run)?;
        let mut shell = ready(program("sh"));
        shell.args(["-c", UNTIL_LET_GO, "sh", command]).args(arguments).stdin(Stdio::piped());
        // A group of its own, as Compose is a program that docker starts.
        shell.stdout(to.try_clone().map_err(not_run)?).stderr(to).process_group(0);
        Ok((Self(shell.spawn().map_err(not_run)?), from))
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: a signal to a group whose first process this one has started and not waited for yet.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read};
    use std::time::{Duration, Instant};

    use super::Stream;

    #[test]
    fn a_command_ends_with_all_it_started_as_soon_as_nobody_holds_it() {
        let (mut stream, from) = Stream::of("sh", &["-c", "sleep 60 & echo runs; wait"]).unwrap();
        let (mut from, mut runs, mut rest) = (BufReader::new(from), String::new(), Vec::new());
        from.read_line(&mut runs).unwrap();
        // As when the program is killed that has started it.
        drop(stream.0.stdin.take());
        let since = Instant::now();
        // Its end is only there once nobody is left who could write.
        from.read_to_end(&mut rest).unwrap();
        assert!(runs == "runs\n" && since.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn what_a_command_writes_ends_with_it() {
        let (_stream, mut from) = Stream::of("sh", &["-c", "echo out; echo wrong >&2"]).unwrap();
        let mut said = String::new();
        from.read_to_string(&mut said).unwrap();
        assert_eq!(said, "out\nwrong\n");
    }
}
