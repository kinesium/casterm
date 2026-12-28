//! What stands for what in a request: what the user is asked for, the variables of its file and of the environment, parts
//! of earlier answers, and what is made up as it is sent.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail, ensure};
use casterm_proto::environment;
use casterm_proto::http::Details;
use jiff::ZonedDateTime;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use regex::{Captures, Regex};

use crate::environment::Environment;
use crate::parse::{File, pattern};
use crate::{answers, json, made};

/// A text with its variables replaced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filled {
    pub real: String,
    /// The same as it is told of, with the names of secrets in place of their values.
    pub told: String,
}

impl Filled {
    pub fn plain(text: impl Into<String>) -> Self {
        let real = text.into();
        Self { told: real.clone(), real }
    }

    pub fn has_secrets(&self) -> bool {
        self.real != self.told
    }
}

/// The value of a secret, and what is told in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    value: String,
    told: String,
}

/// A shorter secret is a word that may be there for itself.
const SHORTEST: usize = 6;

/// A text without the values of secrets, as of an answer that repeats what was sent.
pub fn without(secrets: &[Secret], text: &str) -> String {
    let secrets = secrets.iter().filter(|secret| secret.value.len() >= SHORTEST);
    secrets.fold(text.to_owned(), |text, Secret { value, told }| {
        text.replace(value, told).replace(&encoded(value, false), told)
    })
}

/// Where the values of a request come from.
#[derive(Default)]
pub struct Sources {
    pub file: File,
    /// The line of the request in it. Of a variable that is set several times, it gets the last one before that.
    pub line: u32,
    /// What the user was asked for.
    pub given: BTreeMap<String, String>,
    pub environment: Environment,
    /// Which one that is, and which there are.
    pub chosen: Option<String>,
    pub environments: Vec<String>,
    /// What scripts have taken out of answers.
    pub kept: BTreeMap<String, String>,
    /// The last answers of the file's requests, by their names.
    pub earlier: HashMap<String, Details>,
    pub folder: PathBuf,
    pub root: PathBuf,
}

/// The values for one request, in which a variable has the same value wherever it is.
pub struct Values<'a> {
    sources: &'a Sources,
    now: ZonedDateTime,
    known: RefCell<HashMap<String, Filled>>,
    secrets: RefCell<Vec<Secret>>,
    /// How many variables stand for one another right now.
    depth: Cell<usize>,
}

/// Variables that stand for each other end somewhere, or they stand for themselves.
const DEEPEST: usize = 16;

static REFERENCES: LazyLock<Regex> = LazyLock::new(|| pattern(r"\{\{([^{}\n]+)\}\}"));
/// Other things in braces are left as they are, such as those of a template that is sent.
static NAMES: LazyLock<Regex> = LazyLock::new(|| pattern(r"^%?(\$.+|[A-Za-z_][\w-]*([.\[].*)?)$"));
/// A part of another request, or of what it was answered.
pub static EARLIER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^([\w-]+)\.(request|response)\.(body|headers)(?:\.(.+))?$"));

/// The variables a text names, and where.
pub fn named(text: &str) -> impl Iterator<Item = (std::ops::Range<usize>, &str)> {
    REFERENCES.captures_iter(text).filter_map(|found| {
        let name = found.get(1)?.as_str().trim();
        NAMES.is_match(name).then(|| (found.get(0).expect("all of it").range(), name))
    })
}

impl<'a> Values<'a> {
    pub fn new(sources: &'a Sources) -> Self {
        let (known, secrets) = (RefCell::default(), RefCell::default());
        Self { sources, now: ZonedDateTime::now(), known, secrets, depth: Cell::new(0) }
    }

    /// The secrets that were used so far.
    pub fn secrets(&self) -> Vec<Secret> {
        self.secrets.borrow().clone()
    }

    pub fn fill(&self, text: &str) -> Result<Filled> {
        self.fill_with(text, str::to_owned, |_, value| value.to_owned())
    }

    /// An address. A value in its query stays one value, whatever is in it.
    pub fn fill_address(&self, text: &str) -> Result<Filled> {
        let is_in_query = |before: &str| {
            let last = before.rsplit(['?', '&']).next().unwrap_or_default();
            before.contains('?') && last.contains('=')
        };
        self.fill_with(
            text,
            str::to_owned,
            |before, value| {
                if is_in_query(before) { encoded(value, false) } else { value.to_owned() }
            },
        )
    }

    /// The fields of a form, in one line.
    pub fn fill_form(&self, text: &str) -> Result<Filled> {
        self.fill_with(
            text,
            |typed| encoded(typed, true),
            |before, value| {
                let is_value = before.rsplit('&').next().is_some_and(|last| last.contains('='));
                if is_value { encoded(value, false) } else { value.to_owned() }
            },
        )
    }

    /// Replaces the variables of a text. `write` gives what is between them, and `put` a value after what is before it.
    fn fill_with(
        &self,
        text: &str,
        write: impl Fn(&str) -> String,
        put: impl Fn(&str, &str) -> String,
    ) -> Result<Filled> {
        let (mut filled, mut from) = (Filled::default(), 0);
        for (at, name) in named(text) {
            let between = write(&text[from..at.start]);
            filled.real.push_str(&between);
            filled.told.push_str(&between);
            from = at.end;
            let value = match name.strip_prefix('%') {
                Some(name) => self.value(name)?.map(|value| utf8_percent_encode(value, NON_ALPHANUMERIC).to_string()),
                None => self.value(name)?,
            };
            let real = put(&filled.real, &value.real);
            filled.told.push_str(if value.has_secrets() { &value.told } else { &real });
            filled.real.push_str(&real);
        }
        let rest = write(&text[from..]);
        filled.real.push_str(&rest);
        filled.told.push_str(&rest);
        Ok(filled)
    }

    /// What a name stands for.
    pub fn value(&self, name: &str) -> Result<Filled> {
        if let Some(known) = self.known.borrow().get(name) {
            return Ok(known.clone());
        }
        if let Some(own) = name.strip_prefix('$') {
            return self.made(own);
        }
        ensure!(self.depth.get() < DEEPEST, "{{{{{name}}}}} stands for itself");
        self.depth.set(self.depth.get() + 1);
        let value = self.looked_up(name);
        self.depth.set(self.depth.get() - 1);
        let value = value?;
        self.known.borrow_mut().insert(name.to_owned(), value.clone());
        Ok(value)
    }

    fn looked_up(&self, name: &str) -> Result<Filled> {
        let sources = self.sources;
        if let Some(given) = sources.given.get(name) {
            return Ok(Filled::plain(given));
        }
        if let Some(earlier) = EARLIER.captures(name) {
            return self.earlier(&earlier);
        }
        let mut set = sources.file.variables.iter().filter(|it| it.name == name);
        let before = set.clone().rev().find(|variable| variable.line <= sources.line);
        if let Some(variable) = before.or_else(|| set.next()) {
            return self.fill(&variable.value).with_context(|| format!("line {}, @{name}", variable.line));
        }
        if let Some((is_secret, value)) = self.of_environment(name) {
            let value = self.fill(&value)?;
            return Ok(if is_secret { self.secret(value.real, name) } else { value });
        }
        if let Some(kept) = sources.kept.get(name) {
            return Ok(Filled::plain(kept));
        }
        match &sources.chosen {
            Some(chosen) => bail!("there is no {{{{{name}}}}} in {chosen}"),
            None if sources.environments.is_empty() => bail!("there is no {{{{{name}}}}}"),
            None => bail!("there is no {{{{{name}}}}} without an environment, such as {}", sources.environments[0]),
        }
    }

    /// A variable of the environment, or a part of one that holds several, with whether it is secret.
    fn of_environment(&self, name: &str) -> Option<(bool, String)> {
        let environment = &self.sources.environment;
        if let Some(known) = environment.get(name) {
            return Some((known.is_secret, json::text(&known.value)));
        }
        let (first, path) = name.split_at(name.find(['.', '['])?);
        let known = environment.get(first)?;
        Some((known.is_secret, json::text(json::at(&known.value, path)?)))
    }

    fn secret(&self, value: String, name: &str) -> Filled {
        let told = format!("{{{{{name}}}}}");
        self.secrets.borrow_mut().push(Secret { value: value.clone(), told: told.clone() });
        Filled { real: value, told }
    }

    /// A value whose name begins with a dollar: one of this computer's, or one that is made up.
    fn made(&self, expression: &str) -> Result<Filled> {
        let (kind, name) = expression.split_once(char::is_whitespace).unwrap_or((expression, ""));
        let (kind, name) = kind.strip_prefix("env.").map_or((kind, name.trim()), |name| ("processEnv", name));
        // The variable may be named by another one.
        let name = match name.strip_prefix('%') {
            Some(other) if matches!(kind, "processEnv" | "dotenv") => self.value(other)?.real,
            _ => name.to_owned(),
        };
        let value = match kind {
            "processEnv" => {
                let of_user = environment::of_user().iter().find(|(known, _)| *known == name);
                let value = of_user.map(|(_, value)| value.clone()).or_else(|| std::env::var(&name).ok());
                value.with_context(|| format!("your shell sets no {name}"))?
            }
            "dotenv" => {
                let above = self.sources.folder.ancestors().take_while(|above| above.starts_with(&self.sources.root));
                let mut files = above.map(|folder| environment::variables_of(&folder.join(".env")));
                files.find_map(|mut file| file.remove(&name)).with_context(|| format!("no .env file sets {name}"))?
            }
            "shared" => return self.value(&name),
            "projectRoot" => return Ok(Filled::plain(self.sources.root.to_string_lossy())),
            _ => return made::made(expression, &self.now).map(Filled::plain),
        };
        Ok(self.secret(value, &format!("${expression}")))
    }

    /// A part of another request of the file, or of what it was answered last.
    fn earlier(&self, reference: &Captures) -> Result<Filled> {
        let (whole, name, part) = (&reference[0], &reference[1], reference.get(4).map_or("*", |part| part.as_str()));
        let request = self.sources.file.requests.iter().find(|request| request.name.as_deref() == Some(name));
        let request = request.with_context(|| format!("this file has no request with the name {name}"))?;
        let is_whole = matches!(part, "*" | "$");
        let of_body = |body: Filled| -> Result<Filled> {
            if is_whole {
                return Ok(body);
            }
            ensure!(!part.starts_with('/'), "only parts of JSON are known here, and {whole} is one of XML");
            let part_of = |body: &str| Some(json::text(json::at(&serde_json::from_str(body).ok()?, part)?));
            let real = part_of(&body.real)
                .with_context(|| format!("there is no {part} in the {} of {name}", &reference[2]))?;
            Ok(Filled { told: part_of(&body.told).unwrap_or_else(|| format!("{{{{{whole}}}}}")), real })
        };
        let no_header = || format!("the {} of {name} has no header {part}", &reference[2]);
        match (&reference[2], &reference[3]) {
            ("request", "body") => of_body(self.fill(&request.text())?),
            ("request", _) => self.fill(request.header(part).with_context(no_header)?),
            (_, of) => {
                let answer = self.sources.earlier.get(name);
                let answer = answer.with_context(|| {
                    format!("{name} has to be sent first, as {{{{{whole}}}}} is a part of its answer")
                })?;
                match of {
                    "body" => of_body(Filled::plain(answers::body(answer)?)),
                    _ => Ok(Filled::plain(answer.header(part).with_context(no_header)?)),
                }
            }
        }
    }
}

impl Filled {
    fn map(self, change: impl Fn(&str) -> String) -> Self {
        let told = if self.has_secrets() { self.told } else { change(&self.told) };
        Self { real: change(&self.real), told }
    }
}

/// A text as it is a value in a query or a form: only what would mean something else there is encoded, and not twice. In
/// what somebody `typed`, `&` and `+` do mean that.
fn encoded(text: &str, typed: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let is_code = |after: &[u8]| after.len() == 2 && after.iter().all(u8::is_ascii_hexdigit);
        let stays = match c {
            '%' => text.as_bytes().get(at + 1..at + 3).is_some_and(is_code),
            '&' | '+' => typed,
            c => c.is_ascii_graphic() && !"\"#'<>\\^`{|}".contains(c),
        };
        if stays {
            out.push(c);
        } else {
            out.extend(utf8_percent_encode(c.encode_utf8(&mut [0; 4]), NON_ALPHANUMERIC));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::environment;
    use crate::parse::parse;

    fn sources(text: &str) -> Sources {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().to_owned();
        std::fs::write(
            root.join(environment::PUBLIC),
            r#"{ "dev": { "host": "http://a.io", "user": { "name": "Ann B" }, "base": "{{host}}/v1", "n": 5 } }"#,
        )
        .unwrap();
        std::fs::write(
            root.join(environment::PRIVATE),
            r#"{ "dev": { "token": "s3&cret+", "login": "{{user.name}}:pw" } }"#,
        )
        .unwrap();
        std::fs::write(root.join(".env"), "KEY=from-env\n").unwrap();
        let environment = environment::of(&root, &root, Some("dev")).unwrap();
        // The folder goes once the test is over, and is read again for `.env`.
        Sources {
            file: parse(text),
            line: u32::MAX,
            environment,
            folder: root.clone(),
            root: project.keep(),
            ..Sources::default()
        }
    }

    #[test]
    fn variables_are_the_files_then_the_environments_and_may_be_made_of_each_other() {
        let mut sources = sources("@id = 1\n@host = http://file.io\n@all = {{base}}/{{id}}\nGET x\n###\n@id = 2\n");
        sources.kept.insert("later".into(), "kept".into());
        sources.given.insert("otp".into(), "123".into());
        let fill = |sources: &Sources, text: &str| {
            Values::new(sources).fill(text).map(|filled| filled.real).map_err(|error| format!("{error:#}"))
        };
        assert_eq!(fill(&sources, "{{all}}?{{ n }}&{{later}}&{{otp}}").unwrap(), "http://file.io/v1/2?5&kept&123");
        sources.line = 4;
        assert_eq!(fill(&sources, "{{id}} {{user.name}} {{%user.name}}").unwrap(), "1 Ann B Ann%20B");
        assert_eq!(fill(&sources, "{{#if x}}{{ a b }}{{}} {").unwrap(), "{{#if x}}{{ a b }}{{}} {");
        assert_eq!(fill(&sources, "{{nobody}}").unwrap_err(), "there is no {{nobody}}");
        let itself = Sources { file: parse("@a = {{b}}\n@b = {{a}}"), line: 9, ..Sources::default() };
        assert!(fill(&itself, "{{a}}").unwrap_err().ends_with("stands for itself"));
    }

    #[test]
    fn secrets_are_told_of_by_their_names() {
        let sources = sources("@auth = Bearer {{token}}\n");
        let values = Values::new(&sources);
        let filled = values.fill("{{auth}} {{login}} {{$dotenv KEY}} {{host}}").unwrap();
        assert_eq!(filled.real, "Bearer s3&cret+ Ann B:pw from-env http://a.io");
        assert_eq!(filled.told, "Bearer {{token}} {{login}} {{$dotenv KEY}} http://a.io");
        let echo = "a=s3&cret+&b=s3%26cret%2B&c=from-env&d=http://a.io";
        assert_eq!(without(&values.secrets(), echo), "a={{token}}&b={{token}}&c={{$dotenv KEY}}&d=http://a.io");
        assert!(!values.fill("{{host}}").unwrap().has_secrets());
    }

    #[test]
    fn a_value_stays_one_in_a_query_and_in_a_form() {
        let mut sources = sources("");
        sources.given.extend([("q".into(), "a b&c=d#%20é".into()), ("pairs".into(), "x=1&y=2".into())]);
        let values = Values::new(&sources);
        assert_eq!(
            values.fill_address("{{host}}/{{q}}?q={{q}}&{{pairs}}&z=1+1").unwrap().real,
            "http://a.io/a b&c=d#%20é?q=a%20b%26c=d%23%20%C3%A9&x=1&y=2&z=1+1"
        );
        let form = values.fill_form("t={{token}}&n=a b+@&{{pairs}}").unwrap();
        assert_eq!(
            (form.real.as_str(), form.told.as_str()),
            ("t=s3%26cret%2B&n=a%20b+@&x=1&y=2", "t={{token}}&n=a%20b+@&x=1&y=2")
        );
    }

    #[test]
    fn a_part_of_an_earlier_request_or_its_answer_is_a_value() {
        let text = "# @name login\nPOST x\nX-By: {{user.name}}\n\n{\"name\": \"{{user.name}}\", \"token\": \"{{token}}\"}\n### b c\nGET y";
        let mut sources = sources(text);
        let refused = |sources: &Sources, text: &str| format!("{:#}", Values::new(sources).fill(text).unwrap_err());
        assert!(refused(&sources, "{{login.response.body.$.id}}").starts_with("login has to be sent first"));
        let body = sources.root.join("body");
        std::fs::write(&body, json!({ "data": { "id": 7 } }).to_string()).unwrap();
        let headers = vec![("Location".into(), "/orders/7".into()), ("Content-Type".into(), "application/json".into())];
        sources.earlier.insert("login".into(), Details { headers, body: Some(body), ..Details::default() });
        let values = Values::new(&sources);
        let real = |text: &str| values.fill(text).unwrap();
        assert_eq!(real("{{login.response.body.$.data.id}}{{login.response.headers.location}}").real, "7/orders/7");
        assert_eq!(real("{{login.response.body.*}}").real, r#"{"data":{"id":7}}"#);
        assert_eq!(
            real("{{login.request.headers.X-By}} {{login.request.body.$.token}}"),
            Filled { real: "Ann B s3&cret+".into(), told: "Ann B {{token}}".into() }
        );
        assert_eq!(
            refused(&sources, "{{login.response.body.$.nothing}}"),
            "there is no $.nothing in the response of login"
        );
        assert_eq!(refused(&sources, "{{logout.response.body.id}}"), "this file has no request with the name logout");
    }
}
