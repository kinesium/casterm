//! A file that grows by whole lines, as an agent's conversation does, read as it grows.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc::{Receiver, channel};
use tokio::time::sleep;

/// Lines that come within a moment of each other are read together.
const SETTLE: Duration = Duration::from_millis(30);

pub(crate) struct Growing {
    path: PathBuf,
    /// As far as it was read.
    at: u64,
    changes: Receiver<()>,
    _watcher: RecommendedWatcher,
}

/// Whole lines, and where in the file the first of them begins, which is its start when it was read anew.
#[derive(Debug, PartialEq)]
pub(crate) struct Lines {
    pub at: u64,
    pub text: Vec<u8>,
}

impl Growing {
    /// Watches a file, which may not be there yet, in a folder that is.
    pub fn watch(path: &Path) -> notify::Result<Self> {
        // The system tells of changes by paths without links.
        let folder = path.parent().unwrap_or(path).canonicalize()?;
        let path = folder.join(path.file_name().unwrap_or_default());
        let (send, changes) = channel(1);
        let own = path.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if let Ok(event) = event
                && !matches!(event.kind, EventKind::Access(_))
                && event.paths.contains(&own)
            {
                // One that waits already says it.
                let _ = send.try_send(());
            }
        })?;
        watcher.watch(&folder, RecursiveMode::NonRecursive)?;
        Ok(Self { path, at: 0, changes, _watcher: watcher })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Waits until the file changed.
    pub async fn changed(&mut self) {
        if self.changes.recv().await.is_none() {
            // Nobody watches any more, so nothing is ever told again.
            std::future::pending::<()>().await;
        }
        sleep(SETTLE).await;
        let _ = self.changes.try_recv();
    }

    /// Has it read from its start the next time.
    pub fn start_over(&mut self) {
        self.at = 0;
    }

    /// The lines that came since it was last read, or all of them where it is shorter than it was.
    pub fn read(&mut self) -> io::Result<Lines> {
        let mut file = match File::open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Lines { at: self.at, text: Vec::new() });
            }
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() < self.at {
            self.at = 0;
        }
        let at = self.at;
        file.seek(SeekFrom::Start(at))?;
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        // What comes after the last line is only the beginning of one.
        text.truncate(text.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1));
        self.at += text.len() as u64;
        Ok(Lines { at, text })
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{OpenOptions, write};
    use std::io::Write;

    use tokio::time::timeout;

    use super::*;

    fn text(lines: Lines) -> (u64, String) {
        (lines.at, String::from_utf8(lines.text).unwrap())
    }

    #[tokio::test]
    async fn it_is_read_line_by_line_as_it_grows() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("talk.jsonl");
        let mut growing = Growing::watch(&path).unwrap();
        assert_eq!(text(growing.read().unwrap()), (0, String::new()), "it is not there yet");

        let grow = |more: &str| {
            let mut file = OpenOptions::new().append(true).create(true).open(&path).unwrap();
            file.write_all(more.as_bytes()).unwrap();
        };
        grow("one\ntw");
        timeout(Duration::from_secs(10), growing.changed()).await.expect("told");
        assert_eq!(text(growing.read().unwrap()), (0, "one\n".into()));
        grow("o\nthree\n");
        assert_eq!(text(growing.read().unwrap()), (4, "two\nthree\n".into()));
        assert_eq!(text(growing.read().unwrap()), (14, String::new()));

        write(&path, "anew\n").unwrap();
        assert_eq!(text(growing.read().unwrap()), (0, "anew\n".into()));
    }
}
