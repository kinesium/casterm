//! A request as it goes out: its variables replaced, its files read, and in the form its kind has.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use base64::prelude::{BASE64_STANDARD, Engine as _};
use casterm_proto::http::Details;
use encoding_rs::Encoding;
use serde_json::{Value, json};
use url::Url;

use crate::environment::Tls;
use crate::parse::{Options, Piece, Request};
use crate::values::{Filled, Secret, Sources, Values};

#[derive(Clone, Debug, Default)]
pub struct Ready {
    pub method: String,
    pub url: Filled,
    pub headers: Vec<(String, Filled)>,
    pub body: Option<Body>,
    pub version: Option<String>,
    /// The user and the password for a server that asks for them with a digest.
    pub digest: Option<Filled>,
    pub options: Options,
    pub tls: Tls,
    /// The file its answer is saved to, and whether that may be written over.
    pub saves_to: Option<(PathBuf, bool)>,
    /// What is not done of what the file says.
    pub notes: Vec<String>,
    /// The secrets in it, which an answer may repeat.
    pub secrets: Vec<Secret>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Body {
    pub bytes: Vec<u8>,
    /// What is told of it, in which files are named rather than shown.
    pub told: String,
    /// The file that is all of it.
    pub file: Option<PathBuf>,
}

/// As much of a body as is told, in letters.
const TOLD: usize = 64 << 10;
/// Methods of other protocols, which some clients keep in the same files.
const OTHERS: [&str; 4] = ["WEBSOCKET", "WSS", "GRPC", "RSOCKET"];

/// Makes a request ready to be sent.
pub fn ready(request: &Request, sources: &Sources) -> Result<Ready> {
    ensure!(!OTHERS.contains(&request.method.as_str()), "{} requests cannot be sent here", request.method);
    let values = Values::new(sources);
    let mut headers = Vec::new();
    for (name, value) in &request.headers {
        let value = values.fill(value).with_context(|| format!("the header {name}"))?;
        // Another line would be another header.
        ensure!(!value.real.contains(['\n', '\r']), "the header {name} would have several lines");
        headers.push((name.clone(), value));
    }
    let is_graphql = request.method == "GRAPHQL" || take(&mut headers, "X-Request-Type").is_some();
    let host = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("Host")).map(|(_, value)| value.clone());
    let url = address(request, host, &values)?;
    let kind = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("Content-Type"));
    let kind = kind.map(|(_, value)| value.real.to_lowercase()).unwrap_or_default();
    let body = body(request, &kind, is_graphql, sources, &values)?;
    if is_graphql && kind.is_empty() {
        headers.push(("Content-Type".into(), Filled::plain("application/json")));
    }
    let digest = authorize(&mut headers);
    let saves_to = request.saves_to.as_ref().map(|(path, overwrites)| {
        anyhow::Ok((sources.folder.join(casterm_proto::paths::expand(&values.fill(path)?.real)), *overwrites))
    });
    let mut notes = Vec::new();
    if request.has_other_scripts {
        notes.push(
            "Its scripts were not run; of those, Casterm knows only `client.global.set` with a part of the answer"
                .into(),
        );
    }
    Ok(Ready {
        method: if is_graphql { "POST".into() } else { request.method.clone() },
        url,
        headers,
        body,
        version: request.version.clone(),
        digest,
        options: request.options.clone(),
        tls: sources.environment.tls.clone(),
        saves_to: saves_to.transpose()?,
        notes,
        secrets: values.secrets(),
    })
}

impl Ready {
    /// What there is to say of it before it is sent.
    pub fn details(&self) -> Details {
        let body = self.body.as_ref().map(|body| body.told[..body.told.floor_char_boundary(TOLD)].to_owned());
        let headers = self.headers.iter().map(|(name, value)| (name.clone(), value.told.clone()));
        Details { sent: headers.collect(), sent_body: body, notes: self.notes.clone(), ..Details::default() }
    }

    /// Whether it goes to this computer.
    pub fn is_local(&self) -> bool {
        is_local(&self.url.real)
    }

    /// Whether it only asks for something, as far as its method says.
    pub fn only_looks(&self) -> bool {
        ["GET", "HEAD", "OPTIONS", "TRACE"].contains(&self.method.as_str())
    }

    pub fn has_secrets(&self) -> bool {
        !self.secrets.is_empty()
    }
}

/// Whether an address is one of this computer, whose servers sign their own certificates and are the user's to change.
pub fn is_local(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else { return false };
    match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(url::Host::Ipv4(address)) => address.is_loopback() || address.is_unspecified(),
        Some(url::Host::Ipv6(address)) => address.is_loopback() || address.is_unspecified(),
        None => false,
    }
}

/// Takes a header away that means something to the client alone.
fn take(headers: &mut Vec<(String, Filled)>, name: &str) -> Option<Filled> {
    let at = headers.iter().position(|(known, _)| known.eq_ignore_ascii_case(name))?;
    Some(headers.remove(at).1)
}

/// The whole address, of one that may leave out its scheme or begin at the host that a header names.
fn address(request: &Request, host: Option<Filled>, values: &Values) -> Result<Filled> {
    let mut url =
        if request.options.is_not_encoded { values.fill(&request.url)? } else { values.fill_address(&request.url)? };
    ensure!(!url.real.trim().is_empty(), "it has no address");
    if url.real.starts_with('/') {
        let host = host.with_context(|| format!("{} has no host, and there is no `Host` header", url.told))?;
        url = Filled { real: host.real + &url.real, told: host.told + &url.told };
    }
    if !url.real.contains("://") {
        url = Filled { real: format!("http://{}", url.real), told: format!("http://{}", url.told) };
    }
    let parsed = Url::parse(&url.real).with_context(|| format!("{} is no address", url.told))?;
    ensure!(matches!(parsed.scheme(), "http" | "https"), "{} is no address of HTTP", url.told);
    if request.options.is_not_encoded {
        return Ok(url);
    }
    let told = if url.has_secrets() { url.told } else { parsed.to_string() };
    Ok(Filled { real: parsed.into(), told })
}

/// Encodes a user and a password that are written as they are, and takes away those that are for a digest.
fn authorize(headers: &mut Vec<(String, Filled)>) -> Option<Filled> {
    let at = headers.iter().position(|(name, _)| name.eq_ignore_ascii_case("Authorization"))?;
    let header = &headers[at].1;
    let pair = |scheme: &str, value: &str| {
        let (own, rest) = value.split_once(char::is_whitespace)?;
        let rest = rest.trim();
        let pair = rest.split_once(char::is_whitespace).map(|(user, password)| format!("{user}:{}", password.trim()));
        let pair = pair.or_else(|| rest.contains(':').then(|| rest.to_owned()))?;
        own.eq_ignore_ascii_case(scheme).then_some(pair)
    };
    if let Some(real) = pair("Basic", &header.real) {
        let basic = |pair: &str| format!("Basic {}", BASE64_STANDARD.encode(pair));
        let told = if header.has_secrets() { header.told.clone() } else { basic(&real) };
        headers[at].1 = Filled { real: basic(&real), told };
        return None;
    }
    // One that is worked out already has its fields.
    let real = pair("Digest", &header.real).filter(|pair| !pair.contains('='))?;
    let told = headers.remove(at).1.told;
    Some(Filled { real, told })
}

fn body(request: &Request, kind: &str, is_graphql: bool, sources: &Sources, values: &Values) -> Result<Option<Body>> {
    if request.body.is_empty() {
        return Ok(None);
    }
    let is_text = request.body.iter().all(|piece| matches!(piece, Piece::Line(_)));
    if is_text && kind.starts_with("application/x-www-form-urlencoded") {
        let form = one_line(&request.text());
        let filled = if request.options.is_not_encoded { values.fill(&form)? } else { values.fill_form(&form)? };
        return Ok(Some(Body { bytes: filled.real.into(), told: filled.told, file: None }));
    }
    let is_multipart = kind.starts_with("multipart/");
    let end = if is_multipart { "\r\n" } else { "\n" };
    let (mut body, count) = (Body::default(), request.body.len());
    for (at, piece) in request.body.iter().enumerate() {
        match piece {
            Piece::Line(line) => {
                let line = values.fill(line)?;
                body.bytes.extend_from_slice(line.real.as_bytes());
                body.told.push_str(&line.told);
            }
            Piece::File { path, is_filled, encoding } => {
                let path = values.fill(path)?;
                let file = found(&path.real, sources).with_context(|| format!("there is no file {}", path.told))?;
                let bytes = std::fs::read(&file).with_context(|| format!("{} cannot be read", path.told))?;
                if *is_filled {
                    let label = encoding.as_deref().unwrap_or("utf-8");
                    let encoding = Encoding::for_label(label.as_bytes());
                    let encoding = encoding.with_context(|| format!("{label} is no encoding"))?;
                    let text = values.fill(&encoding.decode(&bytes).0)?;
                    body.bytes.extend_from_slice(text.real.as_bytes());
                    body.told.push_str(&text.told);
                } else {
                    body.bytes.extend_from_slice(&bytes);
                    body.told.push_str(&format!("< {}", path.told));
                    body.file = (count == 1).then_some(file);
                }
            }
        }
        // The last boundary has an end of its own.
        if at + 1 < count || is_multipart {
            body.bytes.extend_from_slice(end.as_bytes());
            body.told.push('\n');
        }
    }
    if is_graphql {
        let query = String::from_utf8(body.bytes).context("the query is no text")?;
        return graphql(&Filled { real: query, told: body.told }).map(Some);
    }
    Ok(Some(body))
}

/// A file a request names, beside its own or from where the project starts.
fn found(path: &str, sources: &Sources) -> Option<PathBuf> {
    let path = casterm_proto::paths::expand(path);
    [&sources.folder, &sources.root].into_iter().map(|folder| folder.join(&path)).find(|path| Path::is_file(path))
}

/// The fields of a form, which may each have a line and spaces around them, in one line.
fn one_line(form: &str) -> String {
    let mut line = String::new();
    for field in form.lines().map(str::trim) {
        if !(line.is_empty() || line.ends_with('&') || field.starts_with('&')) {
            line.push('\n');
        }
        line.push_str(field);
    }
    let field = |field: &str| match field.split_once('=') {
        Some((name, value)) => format!("{}={}", name.trim(), value.trim()),
        None => field.trim().to_owned(),
    };
    line.split('&').map(field).collect::<Vec<_>>().join("&")
}

/// A query with the variables that may follow it after an empty line, as servers take them.
fn graphql(filled: &Filled) -> Result<Body> {
    let is_json = |text: &str| serde_json::from_str::<Value>(text).is_ok_and(|it| it.is_object());
    // Whoever writes the JSON themselves gets that.
    if is_json(&filled.real) {
        return Ok(Body { bytes: filled.real.clone().into(), told: filled.told.clone(), file: None });
    }
    let split = |text: &str| -> (String, Option<String>) {
        let parts = text.match_indices("\n\n").map(|(at, _)| at).filter(|at| text[*at..].trim_start().starts_with('{'));
        let variables = parts.last().map(|at| (text[..at].trim().to_owned(), text[at..].trim().to_owned()));
        variables.map_or_else(|| (text.trim().to_owned(), None), |(query, variables)| (query, Some(variables)))
    };
    let (query, variables) = split(&filled.real);
    if let Some(variables) = &variables
        && !is_json(variables)
    {
        bail!("the variables of the query are no JSON");
    }
    // Written by hand, so that the variables stay as they are written.
    let whole = |query: String, variables: Option<String>| match variables {
        Some(variables) => format!("{{\"query\":{},\"variables\":{variables}}}", json!(query)),
        None => json!({ "query": query }).to_string(),
    };
    let told = split(&filled.told);
    Ok(Body { bytes: whole(query, variables).into(), told: whole(told.0, told.1), file: None })
}

/// The command that sends it with curl, for a shell.
pub fn as_curl(ready: &Ready) -> String {
    let word = |text: &str| format!("'{}'", text.replace('\'', r"'\''"));
    let method = match (ready.method.as_str(), &ready.body) {
        ("GET", None) | ("POST", Some(_)) => String::new(),
        ("HEAD", _) => "--head ".into(),
        (method, _) => format!("-X {method} "),
    };
    let mut words = vec![format!("curl {method}{}", word(&ready.url.real))];
    for (name, value) in &ready.headers {
        words.push(format!("-H {}", word(&format!("{name}: {}", value.real))));
    }
    if let Some(digest) = &ready.digest {
        words.push(format!("--digest -u {}", word(&digest.real)));
    }
    match &ready.body {
        Some(Body { file: Some(file), .. }) => {
            words.push(format!("--data-binary {}", word(&format!("@{}", file.display()))))
        }
        Some(body) => words.push(format!("--data-raw {}", word(&String::from_utf8_lossy(&body.bytes)))),
        None => {}
    }
    if ready.tls.trusts_anyone || ready.is_local() && ready.url.real.starts_with("https") {
        words.push("--insecure".into());
    }
    if !ready.options.stays_at_redirects {
        words.push("--location".into());
    }
    words.join(" \\\n  ")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::environment;
    use crate::parse::parse;

    fn sources(text: &str) -> Sources {
        let folder = tempfile::tempdir().unwrap().keep();
        std::fs::write(folder.join("a.bin"), [0, 159, 1]).unwrap();
        std::fs::write(folder.join("t.txt"), "Hi {{name}}\n").unwrap();
        std::fs::write(folder.join(environment::PRIVATE), r#"{ "$shared": { "pw": "hu sh" } }"#).unwrap();
        let environment = environment::of(&folder, &folder, None).unwrap();
        let given = BTreeMap::from([("name".into(), "Ann".into()), ("q".into(), "a&b".into())]);
        Sources { file: parse(text), line: 99, given, environment, root: folder.clone(), folder, ..Sources::default() }
    }

    fn made(text: &str) -> Ready {
        let sources = sources(text);
        ready(&sources.file.requests[0], &sources).unwrap()
    }

    fn refused(text: &str) -> String {
        let sources = sources(text);
        format!("{:#}", ready(&sources.file.requests[0], &sources).unwrap_err())
    }

    fn text(ready: &Ready) -> String {
        String::from_utf8_lossy(&ready.body.as_ref().unwrap().bytes).into_owned()
    }

    #[test]
    fn an_address_may_leave_out_what_goes_without_saying() {
        assert_eq!(made("localhost:5000/a b?q={{q}}&n=é").url.real, "http://localhost:5000/a%20b?q=a%26b&n=%C3%A9");
        assert_eq!(made("GET /x\nHost: a.io").url.real, "http://a.io/x");
        let raw = made("# @no-auto-encoding\nGET https://a.io/x?name=@{{q}}");
        assert_eq!(raw.url.real, "https://a.io/x?name=@a&b");
        assert_eq!(refused("GET /x"), "/x has no host, and there is no `Host` header");
        assert_eq!(refused("GET ftp://a.io"), "ftp://a.io is no address of HTTP");
        assert_eq!(refused("WEBSOCKET ws://a.io"), "WEBSOCKET requests cannot be sent here");
        assert_eq!(refused("GET {{host}}/x"), "there is no {{host}}");
        assert!(
            made("https://127.0.0.1:1").is_local()
                && made("http://api.localhost").is_local()
                && !made("https://a.io").is_local()
        );
    }

    #[test]
    fn a_password_is_encoded_and_told_of_by_its_name() {
        let header = |text: &str| made(text).headers.remove(0).1;
        assert_eq!(header("a.io\nAuthorization: Basic ann pw").real, "Basic YW5uOnB3");
        assert_eq!(header("a.io\nAuthorization: Basic ann:pw").real, "Basic YW5uOnB3");
        assert_eq!(header("a.io\nAuthorization: Basic YW5uOnB3").real, "Basic YW5uOnB3");
        let secret = header("a.io\nAuthorization: Basic ann {{pw}}");
        assert_eq!((secret.real.as_str(), secret.told.as_str()), ("Basic YW5uOmh1IHNo", "Basic ann {{pw}}"));
        let digest = made("a.io\nAuthorization: Digest ann {{pw}}");
        assert!(digest.headers.is_empty());
        assert_eq!(digest.digest, Some(Filled { real: "ann:hu sh".into(), told: "Digest ann {{pw}}".into() }));
        assert_eq!(header("a.io\nAuthorization: Bearer {{pw}}").told, "Bearer {{pw}}");
    }

    #[test]
    fn a_body_has_the_form_its_kind_needs() {
        let form = made(
            "POST a.io\nContent-Type: application/x-www-form-urlencoded\n\nname = {{q}} &\nnote = a b\n&pw={{pw}}",
        );
        assert_eq!(
            (text(&form).as_str(), form.body.as_ref().unwrap().told.as_str()),
            ("name=a%26b&note=a%20b&pw=hu%20sh", "name=a%26b&note=a%20b&pw={{pw}}")
        );
        let parts = made("POST a.io\nContent-Type: multipart/form-data; boundary=b\n\n--b\nX: 1\n\n< a.bin\n--b--\n");
        assert_eq!(
            parts.body.as_ref().unwrap().bytes,
            [b"--b\r\nX: 1\r\n\r\n".as_slice(), &[0, 159, 1], b"\r\n--b--\r\n"].concat()
        );
        assert_eq!(parts.body.unwrap().told, "--b\nX: 1\n\n< a.bin\n--b--\n");
        assert_eq!(text(&made("POST a.io\n\n<@ ./t.txt")), "Hi Ann\n");
        let whole = made("POST a.io\n\n< a.bin").body.unwrap();
        assert_eq!((whole.bytes.as_slice(), whole.file.is_some()), (&[0, 159, 1][..], true));
        assert_eq!(refused("POST a.io\n\n< none.txt"), "there is no file none.txt");
    }

    #[test]
    fn a_query_goes_with_its_variables() {
        let query = made("GRAPHQL a.io/graphql\n\nquery Q($n: Int) {\n  a(n: $n) { id }\n}\n\n{ \"n\": 5.0 }");
        assert_eq!(text(&query), r#"{"query":"query Q($n: Int) {\n  a(n: $n) { id }\n}","variables":{ "n": 5.0 }}"#);
        assert_eq!((query.method.as_str(), query.headers[0].1.real.as_str()), ("POST", "application/json"));
        let short = made("POST a.io\nX-REQUEST-TYPE: GraphQL\n\n{ me { id } }");
        assert_eq!((text(&short).as_str(), short.headers.len()), (r#"{"query":"{ me { id } }"}"#, 1));
    }

    #[test]
    fn a_request_is_one_command_for_a_shell() {
        let ready = made("PUT https://a.io/x\nX-Say: it's\n\n{\"a\": 1}");
        let command =
            "curl -X PUT 'https://a.io/x' \\\n  -H 'X-Say: it'\\''s' \\\n  --data-raw '{\"a\": 1}' \\\n  --location";
        assert_eq!(as_curl(&ready), command);
        assert_eq!(as_curl(&made("# @no-redirect\nGET a.io")), "curl 'http://a.io/'");
    }
}
