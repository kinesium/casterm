//! What came back, as text: for whoever shows it, and as agents read it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use casterm_proto::http::{Details, Exchange, Of, Outcome};
use encoding_rs::{Encoding, UTF_8};

use crate::curl::Answer;
use crate::parse::File;
use crate::values::{Secret, without};

/// A longer body is for a program and not to be read.
const LONGEST: u64 = 20 << 20;
/// How much of a body and of the headers an agent is told, in letters. The rest is in a file.
const TOLD: usize = 12_000;
const TOLD_HEADERS: usize = 3_000;
/// Headers that say nothing an agent would ask for, or say again what it is told anyway.
const IDLE: [&str; 5] = ["connection", "content-length", "date", "keep-alive", "transfer-encoding"];
/// More requests than this are counted rather than listed.
const LISTED: usize = 200;

/// The body of an answer, if it is text.
pub fn body(answer: &Details) -> Result<String> {
    let path = answer.body.as_ref().context("the answer has no body")?;
    let length = std::fs::metadata(path).context("the answer is not kept any more")?.len();
    ensure!(length <= LONGEST, "the answer is too long to be read");
    text_of(&std::fs::read(path)?, answer.header("Content-Type")).context("the answer is no text")
}

/// Bytes as text, in the encoding their kind names. Nothing for what is no text.
pub fn text_of(bytes: &[u8], kind: Option<&str>) -> Option<String> {
    let label = kind.and_then(|kind| kind.split(';').find_map(|part| part.trim().strip_prefix("charset=")));
    let encoding = label.and_then(|label| Encoding::for_label(label.trim_matches('"').as_bytes()));
    let (text, _, is_wrong) = encoding.unwrap_or(UTF_8).decode(bytes);
    let is_text = encoding.is_some() || !is_wrong && !bytes.contains(&0);
    is_text.then(|| text.into_owned())
}

/// A size as people read it.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

/// A time as people read it.
pub fn time(millis: u64) -> String {
    if millis < 1000 { format!("{millis} ms") } else { format!("{:.1} s", millis as f64 / 1000.0) }
}

/// An answer for an agent. What the server repeats of the request's secrets stays out of it.
pub fn told(answer: &Answer, secrets: &[Secret]) -> String {
    let details = &answer.details;
    let mut lines: Vec<String> = details.redirects.iter().map(|(status, to)| format!("{status}, on to {to}")).collect();
    let reason = if details.reason.is_empty() { String::new() } else { format!(" {}", details.reason) };
    lines.push(format!("{}{reason}, {}, {}", answer.status, time(answer.took), size(answer.size)));
    lines.extend(details.notes.iter().map(|note| format!("({note})")));
    let mut length = 0;
    let headers = details.headers.iter().filter(|(name, _)| !IDLE.contains(&name.to_ascii_lowercase().as_str()));
    let headers = headers.map(|(name, value)| format!("{name}: {value}"));
    lines.extend(headers.take_while(|header| {
        length += header.len();
        length < TOLD_HEADERS
    }));
    let mut told = lines.join("\n");
    if answer.size > 0 {
        let path = details.body.as_deref().unwrap_or(Path::new("")).display();
        told += "\n\n";
        told += &match body(details) {
            Ok(body) if body.len() > TOLD => {
                let start = &body[..body.floor_char_boundary(TOLD)];
                format!("{start}…\n(the first {} of {}; all of it is in {path})", size(TOLD as u64), size(answer.size))
            }
            Ok(body) => body,
            Err(why) => format!("({why}; it is in {path})"),
        };
    }
    without(secrets, &told)
}

/// The requests of a project as an agent reads them, each with the line of its file and what became of it last.
pub fn listed(
    files: &BTreeMap<PathBuf, File>,
    root: &Path,
    sent: &[Exchange],
    environments: &[String],
    chosen: Option<&str>,
    like: &str,
) -> String {
    let (mut lines, mut left) = (Vec::new(), 0);
    for (path, file) in files {
        let shown = path.strip_prefix(root).unwrap_or(path).display().to_string();
        let mut own = Vec::new();
        for request in &file.requests {
            let name = request.name.as_ref().map(|name| format!("{name}, ")).unwrap_or_default();
            let line = format!("{name}{} {}", request.method, request.url);
            if !shown.to_lowercase().contains(like) && !line.to_lowercase().contains(like) {
                continue;
            }
            let is_it =
                |it: &&Exchange| matches!(&it.of, Of::File { path: own, key } if own == path && *key == request.key);
            let became = sent.iter().rev().find(is_it).map(|last| format!(", {}", words(&last.outcome)));
            own.push(format!("  {}: {line}{}", request.line, became.unwrap_or_default()));
        }
        if lines.len() + own.len() > LISTED {
            left += own.len();
        } else if !own.is_empty() {
            lines.push(shown);
            lines.extend(own);
        }
    }
    if left > 0 {
        lines.push(format!("and {left} more; say what is in their names or files"));
    }
    if lines.is_empty() {
        lines.push(
            if like.is_empty() { "No `.http` file here has a request" } else { "No such requests were found" }.into(),
        );
    }
    if !environments.is_empty() {
        let used = chosen.map_or("the user has chosen none".to_owned(), |chosen| format!("the user is in {chosen}"));
        lines.push(format!("Environments: {}; {used}", environments.join(", ")));
    }
    lines.join("\n")
}

/// What became of a request, in a few words.
pub fn words(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Waits => "waits for the user".into(),
        Outcome::Runs { .. } => "on its way".into(),
        Outcome::Answered { status, took, size: length } => format!("{status}, {}, {}", time(*took), size(*length)),
        Outcome::Failed { why } => why.clone(),
        Outcome::Stopped => "stopped".into(),
        Outcome::Refused { by_user: true } => "refused by the user".into(),
        Outcome::Refused { .. } => "not sent, as nobody waited for it any more".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse;

    #[test]
    fn a_body_is_read_in_its_encoding() {
        assert_eq!(text_of(b"caf\xe9", Some("text/plain; charset=ISO-8859-1")).as_deref(), Some("café"));
        assert_eq!(text_of("café".as_bytes(), None).as_deref(), Some("café"));
        assert_eq!((text_of(b"caf\xe9", None), text_of(b"a\0b", Some("image/png"))), (None, None));
    }

    #[test]
    fn an_agent_is_told_as_much_of_an_answer_as_it_reads() {
        let folder = tempfile::tempdir().unwrap();
        let body = folder.path().join("body");
        let headers = vec![("Content-Type".to_owned(), "text/plain".to_owned())];
        let details = |text: &str| {
            std::fs::write(&body, text).unwrap();
            Details { reason: "OK".into(), headers: headers.clone(), body: Some(body.clone()), ..Details::default() }
        };
        let of = |text: &str| Answer { status: 200, took: 1234, size: text.len() as u64, details: details(text) };
        assert_eq!(told(&of("it is so"), &[]), "200 OK, 1.2 s, 8 B\nContent-Type: text/plain\n\nit is so");
        let long = told(&of(&"é".repeat(20_000)), &[]);
        assert!(
            long.len() < TOLD + 300
                && long.ends_with(&format!("(the first 12.0 KB of 40.0 KB; all of it is in {})", body.display()))
        );
        assert_eq!(told(&of(""), &[]), "200 OK, 1.2 s, 0 B\nContent-Type: text/plain");
    }

    #[test]
    fn requests_are_lines_with_what_became_of_them() {
        let file = parse("### Sign in\nPOST {{host}}/login\n###\nGET {{host}}/orders");
        let files = BTreeMap::from([(PathBuf::from("/p/api/shop.http"), file)]);
        let sent = [Exchange {
            id: 1,
            of: Of::File { path: "/p/api/shop.http".into(), key: "Sign in".into() },
            method: "POST".into(),
            url: String::new(),
            environment: None,
            by_agent: false,
            agent: None,
            since: 0,
            outcome: Outcome::Answered { status: 401, took: 12, size: 1500 },
        }];
        let listed = |like: &str| listed(&files, Path::new("/p"), &sent, &["dev".into()], Some("dev"), like);
        let all = "api/shop.http\n  2: Sign in, POST {{host}}/login, 401, 12 ms, 1.5 KB\n  4: GET {{host}}/orders\nEnvironments: dev; the user is in dev";
        assert_eq!(listed(""), all);
        assert!(
            listed("orders").starts_with("api/shop.http\n  4: ") && listed("nothing").starts_with("No such requests")
        );
    }
}
