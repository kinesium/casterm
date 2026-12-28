//! What containers write, followed as it comes.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, PipeReader, Read as _};
use std::sync::{Arc, Mutex, PoisonError};

use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::act::Of;
use crate::engine::Result;
use crate::paint::{Ink, Parts, painted};
use crate::stream::Stream;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// When it was written; none where docker itself says something.
    pub time: Option<Timestamp>,
    /// The container that wrote it, where the log is of several.
    pub of: Option<String>,
    pub text: String,
    pub parts: Parts,
}

/// A log that is followed until it is let go of, or its containers have ended.
pub struct Log {
    lines: Arc<Mutex<VecDeque<Line>>>,
    /// More was read; closed at the end.
    pub grows: flume::Receiver<()>,
    _stream: Stream,
}

/// As many lines are kept, and as many of what was written before are read.
pub const MOST: usize = 5000;
const BEFORE: &str = "1000";
/// No line that people read is longer.
const LONGEST: u64 = 32 << 10;
/// Docker keeps a longer line in pieces of as many bytes, and has a time before each.
const PIECE: usize = 16 << 10;

impl Log {
    /// Follows a log from its last lines on, or from a time on for whoever has what was before.
    pub fn follow(of: &Of, since: Option<Timestamp>) -> Result<Self> {
        let since = since.map(|time| time.to_string());
        let start = since.as_deref().map_or(["--tail", BEFORE], |since| ["--since", since]);
        let follow = ["logs", "--follow", "--timestamps", start[0], start[1]];
        let (stream, from) = match of {
            Of::Container(id) => Stream::start(&[&["container"], &follow[..], &[id]].concat()),
            Of::Project(name) => {
                Stream::start(&[&["compose", "--project-name", name], &follow[..], &["--no-color"]].concat())
            }
        }?;
        let (lines, is_of_many) = (Arc::default(), matches!(of, Of::Project(_)));
        let (tell, grows) = flume::bounded(1);
        let read = Arc::clone(&lines);
        std::thread::spawn(move || read_lines(from, is_of_many, &read, &tell));
        Ok(Self { lines, grows, _stream: stream })
    }

    /// The lines that came since this was asked last, or the last of them.
    pub fn take(&self) -> VecDeque<Line> {
        std::mem::take(&mut *self.lines.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn read_lines(from: PipeReader, is_of_many: bool, lines: &Mutex<VecDeque<Line>>, tell: &flume::Sender<()>) {
    let (mut from, mut inks) = (BufReader::new(from), HashMap::new());
    let mut line = Vec::new();
    while from.by_ref().take(LONGEST).read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
        if !line.ends_with(b"\n") && from.skip_until(b'\n').is_err() {
            break;
        }
        let read = Line::read(&line, is_of_many, &mut inks);
        line.clear();
        let mut lines = lines.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == MOST {
            lines.pop_front();
        }
        lines.push_back(read);
        // One that waits already says it.
        let _ = tell.try_send(());
    }
}

impl Line {
    /// Reads a line, given how those that write into the same log left their colors.
    fn read(line: &[u8], is_of_many: bool, inks: &mut HashMap<String, Ink>) -> Self {
        let named = is_of_many.then(|| named(line)).flatten();
        let (of, line) = named.map_or((None, line), |(of, line)| (Some(of), line));
        let (time, line) = timed(line);
        let ink = inks.entry(of.clone().unwrap_or_default()).or_default();
        let (text, parts) = painted(&String::from_utf8_lossy(&line), ink);
        Self { time, of, text, parts }
    }

    /// When it was written, by the clock of this computer.
    pub fn clock(&self) -> Option<String> {
        Some(self.time?.to_zoned_datetime(TimeZone::system()).strftime("%H:%M:%S").to_string())
    }
}

/// The container that Compose names before a line, and the line.
fn named(line: &[u8]) -> Option<(String, &[u8])> {
    const BETWEEN: &[u8] = b" | ";
    let at = line.windows(BETWEEN.len()).position(|part| part == BETWEEN)?;
    // Its own words about containers have no time.
    let rest = &line[at + BETWEEN.len()..];
    time_before(rest)?;
    Some((String::from_utf8_lossy(&line[..at]).trim().to_owned(), rest))
}

/// When a line was written, and the line without the times that docker has in it.
fn timed(line: &[u8]) -> (Option<Timestamp>, Vec<u8>) {
    let Some((time, mut rest)) = time_before(line) else { return (None, line.to_owned()) };
    let mut whole = Vec::with_capacity(rest.len());
    while let Some((piece, after)) = rest.split_at_checked(PIECE)
        && let Some((_, after)) = time_before(after)
    {
        whole.extend_from_slice(piece);
        rest = after;
    }
    whole.extend_from_slice(rest);
    (Some(time), whole)
}

fn time_before(line: &[u8]) -> Option<(Timestamp, &[u8])> {
    // As long as `2026-12-28T03:07:20.259403467Z`, whatever the time is.
    const LENGTH: usize = 30;
    let (time, rest) = line.split_at_checked(LENGTH)?;
    Some((std::str::from_utf8(time).ok()?.parse().ok()?, rest.strip_prefix(b" ")?))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Line, PIECE};

    const TIME: &str = "2026-12-28T03:07:20.259403467Z";

    fn read(line: &str, is_of_many: bool) -> Line {
        Line::read(line.as_bytes(), is_of_many, &mut HashMap::new())
    }

    #[test]
    fn a_line_comes_with_when_and_by_whom_it_was_written() {
        let one = read(&format!("{TIME} a | b\r\n"), false);
        assert_eq!((one.of, one.text.as_str()), (None, "a | b"));
        assert_eq!(one.time.unwrap().to_string(), TIME);
        let of_many = read(&format!("store-1    | {TIME} up\n"), true);
        assert_eq!((of_many.of.as_deref(), of_many.text.as_str()), (Some("store-1"), "up"));
        let own = read("\r\u{1b}[Kstore-1 exited with code 137 | restarting\n", true);
        assert_eq!((own.of, own.time, own.text.as_str()), (None, None, "store-1 exited with code 137 | restarting"));
        assert_eq!(read(&format!("{TIME} \n"), false).text, "");
    }

    #[test]
    fn a_line_that_is_kept_in_pieces_is_one() {
        let piece = "x".repeat(PIECE);
        assert_eq!(read(&format!("{TIME} {piece}{TIME} end\n"), false).text, format!("{piece}end"));
        assert_eq!(read(&format!("{TIME} {piece}y{TIME} end\n"), false).text, format!("{piece}y{TIME} end"));
    }

    #[test]
    fn colors_are_kept_apart_by_who_left_them_on() {
        let mut inks = HashMap::new();
        let mut parts = |of: &str, text: &str| {
            Line::read(format!("{of} | {TIME} {text}\n").as_bytes(), true, &mut inks).parts.len()
        };
        assert_eq!([parts("a", "\u{1b}[31mred"), parts("b", "plain"), parts("a", "still red")], [1, 0, 1]);
    }
}
