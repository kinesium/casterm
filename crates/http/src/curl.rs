//! Sending a request with the system's curl. It is told what to send on its standard input, since every program can read
//! what is on a command line, and says on its standard error what goes over the connection.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use casterm_proto::environment;
use casterm_proto::http::{Details, Times};
use serde_json::Value;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdout, Command};
use tokio::sync::watch;
use url::Url;

use crate::ready::{Ready, is_local};
use crate::values::{Filled, without};

/// What came back.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    /// How long it took, in milliseconds.
    pub took: u64,
    pub size: u64,
    pub details: Details,
}

/// The files an exchange has to itself: the cookies it is sent with, which get those that come back, and its answer's
/// body.
pub struct Files<'a> {
    pub cookies: &'a Path,
    pub body: &'a Path,
}

/// What curl says of a transfer comes after this, on a line of its own.
const MARK: &str = "CASTERM-TRANSFER ";
const MOST_REDIRECTS: usize = 10;
/// More than anyone waits for a server that does not even take the call.
const CONNECTS_WITHIN: f64 = 30.0;
/// An answer without an end would fill the disk.
const LARGEST: u64 = 512 << 20;
/// How often it is told how much has come.
const TELLS_EVERY: Duration = Duration::from_millis(150);

/// Sends a request, wherever it is sent on to, and gives what came back in the end. `tell` hears what came so far: the
/// status, and the size of the body.
pub async fn send(ready: &Ready, files: &Files<'_>, tell: impl Fn(Option<u16>, u64)) -> Result<Answer> {
    let (mut ready, mut redirects, mut took) = (ready.clone(), Vec::new(), 0);
    loop {
        let mut answer = transfer(&ready, files, &tell).await?;
        took += answer.took;
        let to = answer.details.header("Location").filter(|_| !ready.options.stays_at_redirects);
        let to = to.filter(|_| matches!(answer.status, 301 | 302 | 303 | 307 | 308));
        let to = to.and_then(|to| Url::parse(&ready.url.real).ok()?.join(to).ok());
        let Some(to) = to.filter(|to| matches!(to.scheme(), "http" | "https")) else {
            (answer.took, answer.details.redirects) = (took, redirects);
            return Ok(answer);
        };
        if redirects.len() == MOST_REDIRECTS {
            bail!("it was sent on {MOST_REDIRECTS} times, the last time to {to}");
        }
        // It may well have the query with it that the user sent.
        redirects.push((answer.status, without(&ready.secrets, to.as_str())));
        follow(&mut ready, answer.status, &to);
    }
}

/// Makes a request the one that a redirect asks for, as browsers do.
fn follow(ready: &mut Ready, status: u16, to: &Url) {
    let is_post = ready.method == "POST";
    if status == 303 && ready.method != "HEAD" || matches!(status, 301 | 302) && is_post {
        (ready.method, ready.body) = ("GET".into(), None);
        ready.headers.retain(|(name, _)| !name.to_ascii_lowercase().starts_with("content-"));
    }
    // What lets one in at a server is none of another one's business.
    if Url::parse(&ready.url.real).is_ok_and(|from| from.origin() != to.origin()) {
        let lets_in = |name: &str| ["authorization", "cookie", "host"].contains(&name.to_ascii_lowercase().as_str());
        ready.headers.retain(|(name, value)| !lets_in(name) && !value.has_secrets());
        ready.digest = None;
    }
    ready.url = Filled::plain(to.as_str());
}

async fn transfer(ready: &Ready, files: &Files<'_>, tell: &impl Fn(Option<u16>, u64)) -> Result<Answer> {
    // A body may be anything, and long, so it goes by a file, which nobody else can read.
    let body = tempfile::NamedTempFile::new()?;
    if let Some(sent) = &ready.body {
        std::fs::write(body.path(), &sent.bytes)?;
    }
    let mut curl = Command::new(if Path::new("/usr/bin/curl").exists() { "/usr/bin/curl" } else { "curl" });
    // Without the user's own settings for it, which may change what it writes. Its proxies are among their variables.
    let mut child = curl
        .args(["-q", "-K", "-"])
        .envs(environment::of_user().iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("curl does not start")?;
    let (mut told, out) = (child.stdin.take().context("no input")?, child.stdout.take().context("no output")?);
    let mut said = BufReader::new(child.stderr.take().context("no output for errors")?);
    told.write_all(asked(ready, files, body.path()).as_bytes()).await?;
    drop(told);

    let (heard, status) = watch::channel(None);
    let listen = async {
        let (mut heard_so_far, mut line) = (Heard::default(), Vec::new());
        while said.read_until(b'\n', &mut line).await? > 0 {
            heard_so_far.hear(String::from_utf8_lossy(&line).trim_end_matches(['\n', '\r']));
            line.clear();
            heard.send_replace(heard_so_far.answers.then_some(heard_so_far.status));
        }
        anyhow::Ok(heard_so_far)
    };
    let (heard, size) = tokio::join!(listen, receive(out, files.body, status, tell));
    let (heard, size) = (heard?, size?);
    let ended = child.wait().await?;
    let transfer = heard.transfer.clone().with_context(|| format!("curl ended with {ended} and without a word"))?;
    let code = transfer["exitcode"].as_u64().unwrap_or_default();
    let why = || transfer["errormsg"].as_str().unwrap_or("nothing is known of why").to_owned();
    // An answer that breaks off is one still.
    if code != 0 && !heard.answers {
        return Err(refused(ready, code, &why()));
    }
    let mut answer = heard.into_answer(ready, &transfer, files.body);
    answer.size = size.unwrap_or(LARGEST);
    if size.is_none() {
        answer.details.notes.push(format!("It is longer than {} MB, and the rest was not read", LARGEST >> 20));
    } else if code != 0 {
        answer.details.notes.push(format!("It broke off: {}", why()));
    }
    Ok(answer)
}

/// Writes what comes to a file, and gives how much it was, or nothing where it was too much.
async fn receive(
    mut out: ChildStdout,
    into: &Path,
    mut status: watch::Receiver<Option<u16>>,
    tell: &impl Fn(Option<u16>, u64),
) -> Result<Option<u64>> {
    let (mut file, mut size, mut bytes) = (File::create(into).await?, 0, vec![0; 64 << 10]);
    let mut told: Option<Instant> = None;
    loop {
        let read = tokio::select! {
            read = out.read(&mut bytes) => read?,
            Ok(()) = status.changed() => {
                tell(*status.borrow_and_update(), size);
                continue;
            }
        };
        if read == 0 {
            file.flush().await?;
            return Ok(Some(size));
        }
        file.write_all(&bytes[..read]).await?;
        size += read as u64;
        if size > LARGEST {
            return Ok(None);
        }
        if told.is_none_or(|told| told.elapsed() > TELLS_EVERY) {
            file.flush().await?;
            told = Some(Instant::now());
            tell(*status.borrow(), size);
        }
    }
}

/// What curl is to do, as its files of settings have it.
fn asked(ready: &Ready, files: &Files, body: &Path) -> String {
    let mut asked = String::new();
    let mut set = |name: &str, value: &str| {
        let value = value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
        let _ = writeln!(asked, "{name} = \"{value}\"");
    };
    set("url", &ready.url.real);
    set("write-out", &format!("%{{stderr}}\n{MARK}%{{json}}\n"));
    set("user-agent", concat!("Casterm/", env!("CARGO_PKG_VERSION")));
    match (ready.method.as_str(), &ready.body) {
        ("GET", None) => {}
        // Its headers would come as its body too.
        ("HEAD", _) => set("output", "/dev/null"),
        (method @ ("POST" | "PUT" | "PATCH"), None) => {
            set("request", method);
            // Some servers want to be told that nothing comes.
            set("data", "");
        }
        (method, None) => set("request", method),
        (method, Some(_)) => {
            set("request", method);
            set("data-binary", &format!("@{}", body.display()));
        }
    }
    let has = |name: &str| ready.headers.iter().any(|(known, _)| known.eq_ignore_ascii_case(name));
    // Of its own accord it says that every body is a form, and asks before it sends a long one.
    for name in ["Content-Type", "Expect"].into_iter().filter(|name| !has(name)) {
        set("header", &format!("{name}:"));
    }
    for (name, value) in &ready.headers {
        let is_empty = value.real.is_empty();
        set("header", &if is_empty { format!("{name};") } else { format!("{name}: {}", value.real) });
    }
    if let Some(digest) = &ready.digest {
        set("user", &digest.real);
    }
    if !ready.options.leaves_cookies {
        let cookies = files.cookies.to_string_lossy();
        set("cookie", &cookies);
        set("cookie-jar", &cookies);
    }
    for (name, path) in [("cert", &ready.tls.certificate), ("key", &ready.tls.key)] {
        if let Some(path) = path {
            set(name, &path.to_string_lossy());
        }
    }
    set("connect-timeout", &ready.options.connects_within.unwrap_or(CONNECTS_WITHIN).to_string());
    if let Some(timeout) = ready.options.timeout {
        set("speed-limit", "1");
        set("speed-time", &timeout.ceil().max(1.0).to_string());
    }
    let mut does = |name: &str, is_wanted: bool| {
        if is_wanted {
            let _ = writeln!(asked, "{name}");
        }
    };
    // `location` is not among them, since only the last of several answers would be seen.
    ["silent", "verbose", "compressed", "globoff", "path-as-is", "no-buffer"]
        .into_iter()
        .for_each(|name| does(name, true));
    does("head", ready.method == "HEAD");
    does("digest", ready.digest.is_some());
    does("insecure", ready.tls.trusts_anyone || is_local(&ready.url.real));
    let version = ready.version.as_deref().unwrap_or_default();
    does("http1.0", version == "HTTP/1.0");
    does("http1.1", version == "HTTP/1.1");
    does("http2", version == "HTTP/2" || version == "HTTP/2.0");
    does("http2-prior-knowledge", version.ends_with("(Prior Knowledge)"));
    does("http3", version.starts_with("HTTP/3"));
    asked
}

/// What curl has said of a transfer so far.
#[derive(Clone, Debug, Default)]
struct Heard {
    sent: Vec<(String, String)>,
    version: String,
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    /// Whether all headers of the answer are here, of the last one where several came, as after a question for a password.
    answers: bool,
    /// Whether what was sent is over, after which more would be another request.
    was_sent: bool,
    transfer: Option<Value>,
}

impl Heard {
    fn hear(&mut self, line: &str) {
        let header = |line: &str| line.split_once(':').map(|(name, value)| (name.to_owned(), value.trim().to_owned()));
        if let Some(sent) = line.strip_prefix("> ") {
            if self.was_sent {
                *self = Self::default();
            }
            self.was_sent = sent.is_empty();
            // The first line is its method and its address.
            self.sent.extend(header(sent).filter(|(name, _)| !name.contains(' ')));
        } else if let Some(got) = line.strip_prefix("< ") {
            if let Some(status) = got.strip_prefix("HTTP/") {
                let mut words = status.splitn(3, ' ');
                let mut word = || words.next().unwrap_or_default();
                (self.version, self.status) = (word().to_owned(), word().parse().unwrap_or_default());
                (self.reason, self.headers) = (word().trim().to_owned(), Vec::new());
            } else if got.is_empty() {
                self.answers = self.status >= 200;
            } else {
                self.headers.extend(header(got));
            }
        } else if let Some(transfer) = line.strip_prefix(MARK) {
            self.transfer = serde_json::from_str(transfer).ok();
        }
    }

    fn into_answer(self, ready: &Ready, transfer: &Value, body: &Path) -> Answer {
        let time = |name: &str| transfer[format!("time_{name}")].as_f64().unwrap_or_default() * 1000.0;
        // What the user wrote is told of as they are, with the names of secrets.
        let told = |(name, value): (String, String)| {
            let own = ready
                .headers
                .iter()
                .find(|(own, filled)| own.eq_ignore_ascii_case(&name) && filled.real.trim() == value);
            let value = own.map_or_else(|| without(&ready.secrets, &value), |(_, filled)| filled.told.clone());
            (name, value)
        };
        let details = Details {
            sent: self.sent.into_iter().map(told).collect(),
            version: self.version,
            reason: self.reason,
            headers: self.headers,
            body: Some(body.to_owned()),
            address: transfer["remote_ip"].as_str().unwrap_or_default().to_owned(),
            times: Times {
                found: time("namelookup") as f32,
                connected: time("connect") as f32,
                secured: time("appconnect") as f32,
                answered: time("starttransfer") as f32,
                done: time("total") as f32,
            },
            ..ready.details()
        };
        Answer { status: self.status, took: time("total").round() as u64, size: 0, details }
    }
}

/// Why no answer came, in words that say what to do about it.
fn refused(ready: &Ready, code: u64, why: &str) -> anyhow::Error {
    let url = Url::parse(&ready.url.real).ok();
    let host = url.as_ref().and_then(Url::host_str).unwrap_or_default().to_owned();
    let port = url.as_ref().and_then(Url::port_or_known_default).unwrap_or_default();
    let is_local = is_local(&ready.url.real);
    match code {
        5 => anyhow!("There is no proxy at the address your shell has for one: {why}"),
        6 => anyhow!("There is no host {host}"),
        7 if is_local => anyhow!("Nothing listens at {host}:{port}. Does the server run?"),
        7 => anyhow!("{host}:{port} takes no connection"),
        28 => anyhow!("{host} did not answer in time: {why}"),
        35 => anyhow!("No secure connection to {host}:{port}: {why}"),
        52 => anyhow!("The server closed the connection without an answer"),
        60 => anyhow!(
            "The certificate of {host} is not trusted: {why}. In {}, `\"SSLConfiguration\": {{ \"verifyHostCertificate\": \
             false }}` in an environment trusts any",
            crate::environment::PRIVATE
        ),
        _ => anyhow!("{why}"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use tokio::net::TcpListener;

    use super::*;
    use crate::parse::parse;
    use crate::ready::ready;
    use crate::values::Sources;

    /// A server that gives answers one after the other, and what it was asked.
    async fn server(answers: Vec<String>) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = tokio::spawn(async move {
            let mut asked = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let (mut request, mut bytes) = (String::new(), [0; 4096]);
                let is_whole = |request: &str| {
                    let (head, body) = request.split_once("\r\n\r\n")?;
                    let length = head.lines().find_map(|line| line.strip_prefix("Content-Length: ")?.parse().ok());
                    (body.len() >= length.unwrap_or(0)).then_some(())
                };
                while is_whole(&request).is_none() {
                    let read = stream.read(&mut bytes).await.unwrap();
                    request.push_str(&String::from_utf8_lossy(&bytes[..read]));
                }
                asked.push(request);
                stream.write_all(answer.replace("PORT", &port.to_string()).as_bytes()).await.unwrap();
            }
            asked
        });
        (port, serving)
    }

    fn answer(status: &str, headers: &str, body: &str) -> String {
        format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    async fn sent(text: &str, port: u16, folder: &Path) -> (Result<Answer>, Vec<(Option<u16>, u64)>) {
        let sources = Sources { file: parse(&text.replace("PORT", &port.to_string())), ..Sources::default() };
        let ready = ready(&sources.file.requests[0], &sources).unwrap();
        let told = Mutex::new(Vec::new());
        let files = Files { cookies: &folder.join("cookies"), body: &folder.join("body") };
        let answer = send(&ready, &files, |status, size| told.lock().unwrap().push((status, size))).await;
        (answer, told.into_inner().unwrap())
    }

    #[tokio::test]
    async fn a_request_goes_out_as_it_is_written_and_its_answer_is_whole() {
        let folder = tempfile::tempdir().unwrap();
        let (port, serving) =
            server(vec![answer("201 Created", "X-A: b: c\r\nSet-Cookie: s=1; Path=/\r\n", "{\"id\": 7}")]).await;
        let text = "POST localhost:PORT/orders?a=\"b\"\nX-Odd: say \"hi\" \\ there\nX-Empty:\nAccept: */*\n\nfirst \\n line\n  \"second\"";
        let (got, told) = sent(text, port, folder.path()).await;
        let got = got.unwrap();
        assert_eq!(
            (got.status, got.size, got.details.reason.as_str(), got.details.version.as_str()),
            (201, 9, "Created", "1.1")
        );
        assert_eq!(got.details.header("x-a"), Some("b: c"));
        assert_eq!(std::fs::read_to_string(got.details.body.as_ref().unwrap()).unwrap(), "{\"id\": 7}");
        assert!(got.details.address == "127.0.0.1" && got.details.times.done > 0.0);
        assert!(told.contains(&(Some(201), 9)), "{told:?}");
        assert!(got.details.sent.contains(&("X-Odd".into(), "say \"hi\" \\ there".into())), "{:?}", got.details.sent);

        let asked = &serving.await.unwrap()[0];
        assert!(asked.starts_with("POST /orders?a=%22b%22 HTTP/1.1\r\n"), "{asked}");
        assert!(asked.contains("\r\nX-Odd: say \"hi\" \\ there\r\n") && asked.contains("\r\nX-Empty:"), "{asked}");
        assert!(!asked.contains("Content-Type") && !asked.contains("Expect"), "{asked}");
        assert!(asked.ends_with("\r\n\r\nfirst \\n line\n  \"second\""), "{asked}");
    }

    #[tokio::test]
    async fn a_redirect_is_followed_as_browsers_do_and_cookies_go_along() {
        let folder = tempfile::tempdir().unwrap();
        let on = answer("302 Found", "Location: /home\r\nSet-Cookie: s=1; Path=/\r\n", "gone");
        let (port, serving) = server(vec![on.clone(), answer("200 OK", "", "home"), on]).await;
        let text = "POST localhost:PORT/login\nContent-Type: text/plain\nX-Kept: 1\n\nme";
        let got = sent(text, port, folder.path()).await.0.unwrap();
        assert_eq!((got.status, got.details.redirects), (200, vec![(302, format!("http://localhost:{port}/home"))]));
        assert_eq!(std::fs::read_to_string(folder.path().join("body")).unwrap(), "home");
        assert!(got.details.sent.contains(&("Cookie".into(), "s=1".into())), "{:?}", got.details.sent);
        let stays =
            sent("# @no-redirect\n# @no-cookie-jar\nHEAD localhost:PORT/", port, folder.path()).await.0.unwrap();
        assert_eq!((stays.status, stays.size), (302, 0));
        let asked = serving.await.unwrap();
        assert!(
            asked[1].starts_with("GET /home ") && asked[1].contains("X-Kept") && !asked[1].contains("Content-"),
            "{}",
            asked[1]
        );
        assert!(asked[2].starts_with("HEAD / ") && !asked[2].contains("Cookie"), "{}", asked[2]);
    }

    #[tokio::test]
    async fn what_goes_wrong_is_said_in_words() {
        let folder = tempfile::tempdir().unwrap();
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().port();
        let why = |answer: Result<Answer>| answer.unwrap_err().to_string();
        let nobody = sent("GET http://127.0.0.1:PORT/", free, folder.path()).await.0;
        assert_eq!(why(nobody), format!("Nothing listens at 127.0.0.1:{free}. Does the server run?"));
        let (port, _serving) = server(vec![String::new()]).await;
        assert_eq!(
            why(sent("GET localhost:PORT/", port, folder.path()).await.0),
            "The server closed the connection without an answer"
        );
        let broken = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhalf".to_owned();
        let (port, _serving) = server(vec![broken]).await;
        let half = sent("GET localhost:PORT/", port, folder.path()).await.0.unwrap();
        assert_eq!((half.status, half.size), (200, 4));
        assert!(half.details.notes[0].starts_with("It broke off: "), "{:?}", half.details.notes);
    }

    #[test]
    fn what_lets_one_in_goes_to_no_other_server() {
        let sources = Sources {
            file: parse("PUT http://a.io/x\nAuthorization: Bearer t\nContent-Type: a/b\n\nb"),
            ..Sources::default()
        };
        let first = ready(&sources.file.requests[0], &sources).unwrap();
        let on = |status, to: &str| {
            let mut ready = first.clone();
            follow(&mut ready, status, &Url::parse(to).unwrap());
            (ready.method, ready.headers.into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ready.body.is_some())
        };
        assert_eq!(on(302, "http://a.io/y"), ("PUT".into(), vec!["Authorization".into(), "Content-Type".into()], true));
        assert_eq!(on(307, "http://b.io/y"), ("PUT".into(), vec!["Content-Type".into()], true));
        assert_eq!(on(303, "http://a.io/y"), ("GET".into(), vec!["Authorization".into()], false));
    }
}
