//! What an editor says of a file with requests: what may come next, what a variable stands for, and which nobody has set.

use std::ops::Range;

use crate::made::MADE;
use crate::parse::{Awaits, Is, awaited};
use crate::values::{EARLIER, Sources, Values};

/// Something that may come next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    /// What it is, or what it stands for.
    pub detail: String,
    /// What is written for it, where that is not its label.
    pub insert: Option<String>,
    pub is: Is,
}

const METHODS: [&str; 8] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "GRAPHQL"];
const TAGS: [(&str, &str); 8] = [
    ("@name", "what its answer is called, as in {{login.response.body.$.token}}"),
    ("@no-redirect", "does not go where the answer sends it"),
    ("@no-cookie-jar", "neither sends nor keeps cookies"),
    ("@no-log", "is not kept, nor is its answer"),
    ("@no-auto-encoding", "sends the address as it is written"),
    ("@timeout", "seconds without a byte before it is given up"),
    ("@connection-timeout", "seconds until the server takes the call"),
    ("@prompt", "asks for a variable before it is sent"),
];
const HEADERS: [&str; 20] = [
    "Accept",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "Cache-Control",
    "Content-Type",
    "Cookie",
    "ETag",
    "Host",
    "Idempotency-Key",
    "If-Match",
    "If-Modified-Since",
    "If-None-Match",
    "Origin",
    "Range",
    "Referer",
    "User-Agent",
    "X-API-Key",
    "X-Forwarded-For",
    "X-Requested-With",
];
const KINDS: [&str; 9] = [
    "application/json",
    "application/x-www-form-urlencoded",
    "multipart/form-data; boundary=part",
    "text/plain",
    "application/xml",
    "text/html",
    "text/event-stream",
    "application/problem+json",
    "application/octet-stream",
];
const SCHEMES: [(&str, &str); 3] =
    [("Bearer", "a token"), ("Basic", "a user and a password, as they are"), ("Digest", "a user and a password")];

/// What may come at a place in a text, and the part of the text it takes the place of.
pub fn complete(text: &str, offset: usize, sources: &Sources) -> (Range<usize>, Vec<Suggestion>) {
    let line_start = text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let line = &text[line_start..offset];
    let from = |word: &str| offset - word.len()..offset;
    if let Some(name) = line.rfind("{{").map(|at| &line[at + 2..]).filter(|name| !name.contains("}}")) {
        let name = name.trim_start();
        let is_closed = text[offset..].trim_start_matches(|c: char| !c.is_whitespace() && c != '}').starts_with("}}");
        return (from(name), variables(sources, if is_closed { "" } else { "}}" }));
    }
    let one = |label: &str, detail: &str, is: Is, after: &str| Suggestion {
        label: label.into(),
        detail: detail.into(),
        insert: (!after.is_empty()).then(|| format!("{label}{after}")),
        is,
    };
    let trimmed = line.trim_start();
    if let Some(tag) = trimmed.strip_prefix(['#', '/']).map(|rest| rest.trim_start_matches(['#', '/']).trim_start()) {
        let is_tag = tag.starts_with('@') && !tag.contains(char::is_whitespace);
        let tags = TAGS.iter().filter(|_| is_tag).map(|(tag, what)| one(tag, what, Is::Tag, ""));
        return (from(tag), tags.collect());
    }
    let offers = match awaited(&text[..line_start]) {
        Awaits::Address if !line.contains(char::is_whitespace) => {
            return (from(line), METHODS.map(|method| one(method, "", Is::Method, " ")).into());
        }
        Awaits::More | Awaits::Header => match line.split_once(':') {
            None => HEADERS.map(|name| one(name, "", Is::HeaderName, ": ")).into(),
            Some((name, value)) => {
                let kinds = ["accept", "content-type"].contains(&name.trim().to_lowercase().as_str());
                let offers: Vec<Suggestion> = if kinds {
                    KINDS.map(|kind| one(kind, "", Is::HeaderValue, "")).into()
                } else if name.trim().eq_ignore_ascii_case("authorization") {
                    SCHEMES.map(|(scheme, what)| one(scheme, what, Is::HeaderValue, " ")).into()
                } else {
                    Vec::new()
                };
                return (from(value.trim_start()), offers);
            }
        },
        _ => Vec::new(),
    };
    (from(trimmed), offers)
}

/// The variables there are, each closed by what is given.
fn variables(sources: &Sources, close: &str) -> Vec<Suggestion> {
    let mut found: Vec<Suggestion> = Vec::new();
    let mut add = |label: &str, detail: String| {
        if !found.iter().any(|known| known.label == label) {
            let insert = Some(format!("{label}{close}"));
            found.push(Suggestion { label: label.to_owned(), detail, insert, is: Is::Reference });
        }
    };
    let asked = sources.file.requests.iter().flat_map(|request| &request.prompts);
    asked.for_each(|(name, _)| add(name, "asked for as it is sent".into()));
    sources.file.variables.iter().rev().for_each(|variable| add(&variable.name, variable.value.clone()));
    let mut names: Vec<&String> = sources.environment.all().map(|(name, _)| name).collect();
    names.sort_unstable();
    names.into_iter().for_each(|name| add(name, about(name, sources).unwrap_or_default()));
    sources.kept.iter().for_each(|(name, value)| add(name, value.clone()));
    for name in sources.file.requests.iter().filter_map(|request| request.name.as_ref()) {
        if !name.contains(char::is_whitespace) {
            add(&format!("{name}.response.body.$"), "a part of its last answer".into());
        }
    }
    MADE.iter().for_each(|(name, what)| add(name, (*what).to_owned()));
    found
}

/// What a variable stands for, in words. The value of a secret stays one.
pub fn about(name: &str, sources: &Sources) -> Option<String> {
    let known = sources.environment.get(name).filter(|_| !sources.file.variables.iter().any(|it| it.name == name));
    let file = known.map(|known| known.from.file_name().unwrap_or_default().to_string_lossy().into_owned());
    if let Some(file) = file.as_ref().filter(|_| known.is_some_and(|known| known.is_secret)) {
        return Some(format!("a secret in {file}"));
    }
    if name.starts_with('$') {
        let kind = name.split([' ', '(']).next()?;
        return MADE
            .iter()
            .find(|(known, _)| known.split([' ', '(']).next() == Some(kind))
            .map(|(_, what)| (*what).to_owned());
    }
    let value = Values::new(sources).value(name).ok()?.told;
    Some(file.map_or(value.clone(), |file| format!("{value}, from {file}")))
}

/// The variables a text names that stand for nothing, with why.
pub fn unknown(text: &str, sources: &Sources) -> Vec<(Range<usize>, String)> {
    let values = Values::new(sources);
    let is_asked_for = |name: &str| {
        let mut prompts = sources.file.requests.iter().flat_map(|request| &request.prompts);
        prompts.any(|(asked, _)| asked == name)
    };
    // What only an answer can say is not known before there is one.
    let waits = |name: &str| {
        let request = EARLIER.captures(name).map(|earlier| earlier[1].to_owned());
        request.is_some_and(|name| sources.file.requests.iter().any(|it| it.name.as_ref() == Some(&name)))
    };
    // A script says so once the answer is there.
    let is_kept = |name: &str| {
        let mut scripts = sources.file.requests.iter().flat_map(|request| &request.handlers);
        scripts.any(|script| ['"', '\'', '`'].iter().any(|quote| script.contains(&format!("{quote}{name}{quote}"))))
    };
    let references = sources.file.parts.iter().filter(|(_, is)| *is == Is::Reference);
    let unknown = references.filter_map(|(at, _)| {
        let (_, name) = crate::values::named(&text[at.clone()]).next()?;
        let name = name.trim_start_matches('%');
        if is_asked_for(name) || is_kept(name) || waits(name) {
            return None;
        }
        values.value(name).err().map(|why| (at.clone(), sentence(&format!("{why:#}"))))
    });
    unknown.collect()
}

fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::{self, PRIVATE, PUBLIC};
    use crate::parse::parse;

    fn sources(text: &str) -> Sources {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().to_owned();
        std::fs::write(root.join(PUBLIC), r#"{ "dev": { "host": "http://a.io" } }"#).unwrap();
        std::fs::write(root.join(PRIVATE), r#"{ "dev": { "token": "s3cret" } }"#).unwrap();
        let environment = environment::of(&root, &root, Some("dev")).unwrap();
        Sources { file: parse(text), line: u32::MAX, environment, folder: root.clone(), root, ..Sources::default() }
    }

    /// What is offered where `|` is in a text, and what it takes the place of.
    fn offered(text: &str) -> (String, Vec<String>) {
        let offset = text.find('|').unwrap();
        let text = text.replacen('|', "", 1);
        let (at, offers) = complete(&text, offset, &sources(&text));
        (text[at].to_owned(), offers.into_iter().map(|offer| offer.insert.unwrap_or(offer.label)).collect())
    }

    #[test]
    fn what_may_come_next_depends_on_the_place() {
        let (word, offers) = offered("@id = 1\n### x\n# @name login\nPOST {{ho|\n");
        assert_eq!(word, "ho");
        assert_eq!(offers[..4], ["id}}", "host}}", "token}}", "login.response.body.$}}"]);
        assert_eq!(offered("GET {{ho|st}}/x").1[0], "host");
        assert_eq!(offered("P|").1[1], "POST ");
        assert_eq!(offered("GET x\nCont|").1[5], "Content-Type: ");
        assert_eq!(offered("GET x\nContent-Type: app|"), ("app".into(), KINDS.map(str::to_owned).to_vec()));
        assert_eq!(offered("GET x\nAuthorization: |").1[0], "Bearer ");
        assert_eq!(offered("# @na|").1[0], "@name");
        assert_eq!(offered("GET x\n\nbody|").1, Vec::<String>::new());
        assert_eq!(offered("GET http|").1, Vec::<String>::new());
    }

    #[test]
    fn a_variable_says_what_it_stands_for_and_whether_anyone_set_it() {
        let text = "@id = {{nothing}}\n@id2 = {{$uuid}}\n### x\n# @name login\n# @prompt otp\nGET {{host}}/{{id2}}?{{otp}}&{{token}}&{{who}}\n\n> {% client.global.set('later', response.body.id) %}\n###\nGET {{later}}{{login.response.body.a}}{{logout.response.body.a}}";
        let sources = sources(text);
        assert_eq!(about("host", &sources).as_deref(), Some("http://a.io, from http-client.env.json"));
        assert_eq!(about("token", &sources).as_deref(), Some("a secret in http-client.private.env.json"));
        assert_eq!(about("$randomInt 1 5", &sources).as_deref(), Some("a number below the second one"));
        let unknown = unknown(text, &sources);
        let named: Vec<_> = unknown.iter().map(|(at, why)| (&text[at.clone()], why.as_str())).collect();
        let expected = [
            ("{{nothing}}", "There is no {{nothing}}"),
            ("{{who}}", "There is no {{who}}"),
            ("{{logout.response.body.a}}", "This file has no request with the name logout"),
        ];
        assert_eq!(named, expected);
    }
}
