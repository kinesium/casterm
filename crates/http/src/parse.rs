//! Requests as `.http` files have them, in the format that JetBrains' IDEs, VS Code's REST Client and Visual Studio read.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

/// What a file says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub requests: Vec<Request>,
    /// The variables it sets, for all of its requests.
    pub variables: Vec<Variable>,
    /// What its parts are, in their order, for their colors.
    pub parts: Vec<(Range<usize>, Is)>,
    /// The lines that say nothing where they are.
    pub problems: Vec<(Range<usize>, &'static str)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub line: u32,
}

/// A request as it is written, with its variables in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    /// What tells it apart in its file: its name, or its method and address.
    pub key: String,
    pub name: Option<String>,
    /// The line with its address, from 1, and all that belong to it.
    pub line: u32,
    pub lines: Range<u32>,
    pub method: String,
    pub url: String,
    pub version: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<Piece>,
    /// Where the body is in the text.
    pub body_at: Option<Range<usize>>,
    pub options: Options,
    /// What the user is asked for before it is sent, each with what it is.
    pub prompts: Vec<(String, String)>,
    /// The file its answer is saved to, and whether that may be written over.
    pub saves_to: Option<(String, bool)>,
    /// The scripts that take something out of its answer.
    pub handlers: Vec<String>,
    /// Whether it has a script that is not even read, as one that would run before it is sent.
    pub has_other_scripts: bool,
}

/// A line of a body, or a file in its place.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Line(String),
    File {
        path: String,
        /// Whether variables in it are replaced, and the encoding it is in then.
        is_filled: bool,
        encoding: Option<String>,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub stays_at_redirects: bool,
    pub leaves_cookies: bool,
    pub is_not_kept: bool,
    pub is_not_encoded: bool,
    /// Whether the user is asked first, as its author wants.
    pub is_asked_about: bool,
    /// How long it may go without a byte, and take to connect, in seconds.
    pub timeout: Option<f64>,
    pub connects_within: Option<f64>,
}

/// What a part of the text is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    Separator,
    Title,
    Comment,
    /// Such as `@name` in a comment.
    Tag,
    Method,
    Address,
    Version,
    HeaderName,
    HeaderValue,
    /// The name of a variable where it is set.
    Variable,
    /// What stands for a value, such as `{{host}}`.
    Reference,
    Script,
    /// A file whose text is taken, or that is written.
    Path,
}

static SETS: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*@([^\s=]+)\s*=\s*(.*?)\s*$"));
static TAGS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\s*(?:#+|//+)\s*(@[a-z][a-z-]*)\b[ \t]*(?:=[ \t]*)?(.*?)\s*$"));
static HEADER: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\s*([!#$%&'*+.^_`|~0-9A-Za-z-]+)\s*:\s*(.*?)\s*$"));
static TAKES: LazyLock<Regex> = LazyLock::new(|| pattern(r"^<(@([\w-]*))?\s+(\S.*?)\s*$"));
static SAVES: LazyLock<Regex> = LazyLock::new(|| pattern(r"^>>(!?)\s+(\S.*?)\s*$"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| pattern(r"\s+(HTTP/\d(?:\.\d)?(?:\s+\(Prior Knowledge\))?)$"));
static METHOD: LazyLock<Regex> = LazyLock::new(|| pattern(r"^([A-Z]{3,})(?:\s+\S|$)"));
static REFERENCE: LazyLock<Regex> = LazyLock::new(|| pattern(r"\{\{[^{}\n]+\}\}"));

pub(crate) fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Whether a file has requests, by its name.
pub fn has_requests(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("http") || ending.eq_ignore_ascii_case("rest"))
}

pub fn parse(text: &str) -> File {
    let mut reading = Reading { block: Block { from: 1, ..Block::default() }, ..Reading::default() };
    let (mut at, mut last) = (0, 0);
    for (number, whole) in (1..).zip(text.split_inclusive('\n')) {
        let line = Line { at, text: whole.trim_end_matches(['\n', '\r']), number };
        at += whole.len();
        last = number;
        if line.text.starts_with("###") {
            reading.close(number);
            reading.open(&line);
        } else {
            reading.read(&line);
        }
    }
    reading.close(last + 1);
    let mut file = reading.file;
    tell_apart(&mut file.requests);
    file
}

/// What the line after a text can be.
pub fn awaited(text: &str) -> Awaits {
    // A block is all that counts, and the last one is.
    let from = text.rfind("\n###").map_or(0, |at| at + 1);
    let mut reading = Reading::default();
    for (number, line) in (1..).zip(text[from..].lines()) {
        if !line.starts_with("###") {
            reading.read(&Line { at: 0, text: line, number });
        }
    }
    if reading.block.script.is_some() { Awaits::Body } else { reading.block.awaits }
}

/// Gives requests that are called the same their number behind it.
fn tell_apart(requests: &mut [Request]) {
    let mut known: HashMap<String, usize> = HashMap::new();
    for request in requests {
        let count = known.entry(request.key.clone()).or_default();
        *count += 1;
        if *count > 1 {
            request.key = format!("{} ({count})", request.key);
        }
    }
}

impl File {
    /// The request a line belongs to.
    pub fn at_line(&self, line: u32) -> Option<&Request> {
        self.requests.iter().find(|request| request.lines.contains(&line))
    }

    pub fn by_key(&self, key: &str) -> Option<&Request> {
        self.requests.iter().find(|request| request.key == key)
    }
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }

    /// What is written of its body, without what comes from files.
    pub fn text(&self) -> String {
        let lines = self.body.iter().filter_map(|piece| match piece {
            Piece::Line(line) => Some(line.as_str()),
            Piece::File { .. } => None,
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

struct Line<'a> {
    /// Where it begins in the text.
    at: usize,
    text: &'a str,
    /// From 1.
    number: u32,
}

impl Line<'_> {
    fn trimmed(&self) -> &str {
        self.text.trim()
    }

    fn is_comment(&self) -> bool {
        self.trimmed().starts_with('#') || self.trimmed().starts_with("//")
    }

    fn is_indented(&self) -> bool {
        self.text.starts_with([' ', '\t'])
    }

    /// Where the words of the line are in the text.
    fn words(&self) -> Range<usize> {
        let from = self.at + (self.text.len() - self.text.trim_start().len());
        from..from + self.trimmed().len()
    }

    /// Where a part of the line is in the text.
    fn place(&self, part: regex::Match) -> Range<usize> {
        self.at + part.start()..self.at + part.end()
    }
}

/// What the next line of a request can be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Awaits {
    #[default]
    Address,
    /// More of the address, or a header.
    More,
    Header,
    Body,
}

/// What is between two separators.
#[derive(Default)]
struct Block {
    request: Request,
    title: Option<String>,
    from: u32,
    awaits: Awaits,
    /// The script a line is in, with whether it is about the answer.
    script: Option<(String, bool)>,
    body_ends: usize,
}

#[derive(Default)]
struct Reading {
    file: File,
    block: Block,
}

impl Reading {
    fn is(&mut self, at: Range<usize>, is: Is) {
        if !at.is_empty() {
            self.file.parts.push((at, is));
        }
    }

    /// A part with the references in it.
    fn text(&mut self, line: &Line, at: Range<usize>, is: Option<Is>) {
        let mut from = at.start;
        for reference in REFERENCE.find_iter(&line.text[at.start - line.at..at.end - line.at]) {
            let (start, end) = (at.start + reference.start(), at.start + reference.end());
            if let Some(is) = is {
                self.is(from..start, is);
            }
            self.is(start..end, Is::Reference);
            from = end;
        }
        if let Some(is) = is {
            self.is(from..at.end, is);
        }
    }

    fn open(&mut self, line: &Line) {
        let title = line.text.trim_start_matches('#');
        self.is(line.at..line.at + line.text.len() - title.len(), Is::Separator);
        let own = title.trim();
        let from = line.at + line.text.len() - title.trim_start().len();
        self.is(from..from + own.len(), Is::Title);
        self.block = Block { from: line.number, title: (!own.is_empty()).then(|| own.to_owned()), ..Block::default() };
    }

    /// Takes the request there is in the block, which ends before a line.
    fn close(&mut self, end: u32) {
        let mut block = std::mem::take(&mut self.block);
        if block.awaits == Awaits::Address {
            return;
        }
        let request = &mut block.request;
        if let Some((script, _)) = block.script {
            request.has_other_scripts |= !script.is_empty();
        }
        while matches!(request.body.last(), Some(Piece::Line(line)) if line.trim().is_empty()) {
            request.body.pop();
        }
        if let Some(body) = &mut request.body_at {
            body.end = block.body_ends;
        }
        request.name = request.name.take().or(block.title);
        request.key = request.name.clone().unwrap_or_else(|| format!("{} {}", request.method, request.url));
        request.lines = block.from..end;
        self.file.requests.push(block.request);
    }

    fn read(&mut self, line: &Line) {
        if self.block.script.is_some() {
            return self.script(line);
        }
        if self.block.awaits == Awaits::Body {
            return self.body(line);
        }
        if line.trimmed().is_empty() {
            if self.block.awaits != Awaits::Address {
                self.block.awaits = Awaits::Body;
            }
        } else if line.is_comment() {
            self.comment(line);
        } else if self.block.awaits == Awaits::Address {
            self.before(line);
        } else {
            self.header(line);
        }
    }

    fn comment(&mut self, line: &Line) {
        let words = line.words();
        let Some(tag) = TAGS.captures(line.text) else { return self.is(words, Is::Comment) };
        let (name, value) = (tag.get(1).expect("a tag"), tag.get(2).expect("what follows it"));
        if !self.tag(name.as_str(), value.as_str()) {
            return self.is(words, Is::Comment);
        }
        self.is(words.start..line.at + name.start(), Is::Comment);
        self.is(line.place(name), Is::Tag);
        self.is(line.place(value), if name.as_str() == "@name" { Is::Title } else { Is::Comment });
    }

    /// Takes what a comment says about the request, and says whether it is known.
    fn tag(&mut self, name: &str, value: &str) -> bool {
        let request = &mut self.block.request;
        let options = &mut request.options;
        match name {
            "@name" if !value.is_empty() => request.name = Some(value.to_owned()),
            "@no-redirect" => options.stays_at_redirects = true,
            "@no-cookie-jar" => options.leaves_cookies = true,
            "@no-log" => options.is_not_kept = true,
            "@no-auto-encoding" => options.is_not_encoded = true,
            "@note" => options.is_asked_about = true,
            "@timeout" => options.timeout = seconds(value),
            "@connection-timeout" => options.connects_within = seconds(value),
            "@prompt" if !value.is_empty() => {
                let (name, what) = value.split_once(char::is_whitespace).unwrap_or((value, ""));
                request.prompts.push((name.to_owned(), what.trim().to_owned()));
            }
            _ => return false,
        }
        true
    }

    /// What comes before the address of a request, or that itself.
    fn before(&mut self, line: &Line) {
        if let Some(sets) = SETS.captures(line.text) {
            let (name, value) = (sets.get(1).expect("a name"), sets.get(2).expect("a value"));
            self.is(line.place(name).start - 1..line.place(name).end, Is::Variable);
            self.text(line, line.place(value), None);
            let (name, value) = (name.as_str().to_owned(), value.as_str().to_owned());
            return self.file.variables.push(Variable { name, value, line: line.number });
        }
        if line.trimmed().starts_with("< {%") {
            self.block.script = Some((String::new(), false));
            return self.script(line);
        }
        if TAKES.is_match(line.trimmed()) {
            self.block.request.has_other_scripts = true;
            return self.is(line.words(), Is::Path);
        }
        self.block.awaits = Awaits::More;
        self.block.request.line = line.number;
        let mut words = line.words();
        let version = VERSION.captures(line.trimmed()).and_then(|found| found.get(1));
        let version = version.map(|version| (words.start + version.start()..words.end, version.as_str().to_owned()));
        let method = METHOD.captures(line.trimmed()).and_then(|found| found.get(1));
        let request = &mut self.block.request;
        request.method = method.map_or("GET", |method| method.as_str()).to_owned();
        request.version = version.as_ref().map(|(_, version)| version.clone());
        if let Some(method) = method {
            self.is(words.start..words.start + method.end(), Is::Method);
            words.start += method.end();
        }
        let end = version.as_ref().map_or(words.end, |(at, _)| at.start);
        self.address(line, words.start..end);
        if let Some((at, _)) = version {
            self.is(at, Is::Version);
        }
    }

    fn address(&mut self, line: &Line, at: Range<usize>) {
        let part = &line.text[at.start - line.at..at.end - line.at];
        self.block.request.url.push_str(part.trim());
        let from = at.start + part.len() - part.trim_start().len();
        self.text(line, from..from + part.trim().len(), Some(Is::Address));
    }

    fn header(&mut self, line: &Line) {
        let header = HEADER.captures(line.text);
        let goes_on = line.trimmed().starts_with(['?', '&']) || line.is_indented() && header.is_none();
        if self.block.awaits == Awaits::More && goes_on {
            return self.address(line, line.words());
        }
        let Some(header) = header else {
            // A long value may go on in the next line.
            if let Some((_, value)) = self.block.request.headers.last_mut().filter(|_| line.is_indented()) {
                value.push(' ');
                value.push_str(line.trimmed());
                return self.text(line, line.words(), Some(Is::HeaderValue));
            }
            let words = "This is no header, such as `Accept: text/plain`. A body begins after an empty line.";
            return self.file.problems.push((line.words(), words));
        };
        self.block.awaits = Awaits::Header;
        let (name, value) = (header.get(1).expect("a name"), header.get(2).expect("a value"));
        self.is(line.place(name), Is::HeaderName);
        self.text(line, line.place(value), Some(Is::HeaderValue));
        self.block.request.headers.push((name.as_str().to_owned(), value.as_str().to_owned()));
    }

    fn body(&mut self, line: &Line) {
        if line.text.starts_with("> {%") {
            self.block.script = Some((String::new(), true));
            return self.script(line);
        }
        if line.is_comment() {
            return self.is(line.words(), Is::Comment);
        }
        // What an answer was once, which JetBrains' client notes there.
        if line.text.starts_with("<> ") {
            return self.is(line.words(), Is::Comment);
        }
        if line.text.starts_with("> ") && line.trimmed().ends_with(".js") {
            self.block.request.has_other_scripts = true;
            return self.is(line.words(), Is::Path);
        }
        if let Some(saves) = SAVES.captures(line.text) {
            self.is(line.at..line.at + saves[1].len() + 2, Is::Method);
            self.text(line, line.place(saves.get(2).expect("a path")), Some(Is::Path));
            self.block.request.saves_to = Some((saves[2].to_owned(), !saves[1].is_empty()));
            return;
        }
        if self.block.request.body.is_empty() && line.trimmed().is_empty() {
            return;
        }
        if !line.trimmed().is_empty() {
            self.block.request.body_at.get_or_insert(line.at..line.at);
            self.block.body_ends = line.at + line.text.len();
        }
        let piece = if let Some(takes) = TAKES.captures(line.text) {
            let path = takes.get(3).expect("a path");
            self.is(line.at..line.at + 1, Is::Method);
            self.text(line, line.place(path), Some(Is::Path));
            Piece::File {
                path: path.as_str().to_owned(),
                is_filled: takes.get(1).is_some(),
                encoding: takes.get(2).map(|name| name.as_str().to_owned()).filter(|name| !name.is_empty()),
            }
        } else {
            self.text(line, line.at..line.at + line.text.len(), None);
            Piece::Line(line.text.to_owned())
        };
        self.block.request.body.push(piece);
    }

    /// A line of a script, which goes on until `%}`.
    fn script(&mut self, line: &Line) {
        self.is(line.words(), Is::Script);
        let Some((script, is_handler)) = &mut self.block.script else { return };
        let text = line.text.trim_start_matches(['<', '>']).trim_start();
        let text = if script.is_empty() { text.strip_prefix("{%").unwrap_or(line.text) } else { line.text };
        let end = text.find("%}");
        script.push_str(&text[..end.unwrap_or(text.len())]);
        script.push('\n');
        if end.is_none() {
            return;
        }
        let (script, is_handler) = (std::mem::take(script), *is_handler);
        self.block.script = None;
        if is_handler {
            self.block.request.handlers.push(script);
        } else {
            self.block.request.has_other_scripts = true;
        }
    }
}

/// A time as tags give it: in seconds, or with its unit.
fn seconds(value: &str) -> Option<f64> {
    let digits = value.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(value.len());
    let number: f64 = value[..digits].parse().ok()?;
    match value[digits..].trim() {
        "" | "s" => Some(number),
        "ms" => Some(number / 1000.0),
        "m" => Some(number * 60.0),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(request: &Request) -> String {
        let line = |piece: &Piece| match piece {
            Piece::Line(line) => line.clone(),
            Piece::File { path, is_filled, encoding } => format!("[{path} {is_filled} {encoding:?}]"),
        };
        request.body.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// The parts of a text that are something, as `what:words`.
    fn parts(text: &str) -> Vec<String> {
        parse(text).parts.iter().map(|(at, is)| format!("{is:?}:{}", &text[at.clone()])).collect()
    }

    #[test]
    fn requests_are_read_with_their_names_headers_and_bodies() {
        let text = "@host = http://localhost:5000\n@api={{host}}/api\n\n### Sign in\n# @no-log\n# @name login\nPOST {{api}}/login HTTP/1.1\n\
            Content-Type: application/json\n// who sends it\nX-From: a\n\n{\n  // not sent\n  \"name\": \"{{user}}\"\n\n}\n\n\n###\n\
            {{api}}/orders\n    ?page=2\n    &size=10\nAccept: */*\n\n### Only words\n\n###\r\nDELETE {{api}}/orders/1\r\n";
        let file = parse(text);
        assert_eq!(file.problems, []);
        let variables: Vec<_> =
            file.variables.iter().map(|it| (it.name.as_str(), it.value.as_str(), it.line)).collect();
        assert_eq!(variables, [("host", "http://localhost:5000", 1), ("api", "{{host}}/api", 2)]);
        let [login, orders, delete] = &file.requests[..] else { panic!("{:#?}", file.requests) };
        assert_eq!((login.key.as_str(), login.method.as_str(), login.url.as_str()), ("login", "POST", "{{api}}/login"));
        assert_eq!((login.line, login.lines.clone(), login.version.as_deref()), (7, 4..19, Some("HTTP/1.1")));
        assert!(login.options.is_not_kept);
        assert_eq!(login.headers.len(), 2);
        assert_eq!(body(login), "{\n  \"name\": \"{{user}}\"\n\n}");
        assert!(
            text[login.body_at.clone().unwrap()].starts_with("{\n")
                && text[login.body_at.clone().unwrap()].ends_with("\n}")
        );
        assert_eq!((orders.key.as_str(), orders.name.as_ref()), ("GET {{api}}/orders?page=2&size=10", None));
        assert_eq!(orders.header("accept"), Some("*/*"));
        assert_eq!((delete.method.as_str(), delete.url.as_str()), ("DELETE", "{{api}}/orders/1"));
        assert_eq!(file.at_line(10).map(|it| &it.key), Some(&login.key));
        assert!(file.at_line(1).is_none() && file.at_line(26).is_none());
    }

    #[test]
    fn addresses_go_on_in_lines_that_are_indented_and_headers_do_not() {
        let requests = |text: &str| parse(text).requests;
        let long =
            &requests("GET http://example.com:8080\n    /api\n    /get\n    ?id=123\n    &value=a b\nAccept: a,\n  b")
                [0];
        assert_eq!(long.url, "http://example.com:8080/api/get?id=123&value=a b");
        assert_eq!(long.headers, [("Accept".into(), "a, b".into())]);
        let indented = &requests("GET http://example.com?\n  a=1&\n  b=2\n  Accept: x\n  X-Y: z")[0];
        assert_eq!((indented.url.as_str(), indented.headers.len()), ("http://example.com?a=1&b=2", 2));
        let random = &requests("GET http://a.io/{{$randomInt 1 9}} HTTP/2 (Prior Knowledge)")[0];
        assert_eq!(
            (random.url.as_str(), random.version.as_deref()),
            ("http://a.io/{{$randomInt 1 9}}", Some("HTTP/2 (Prior Knowledge)"))
        );
        let wrong = parse("GET http://a.io\n{\n\nbody");
        assert_eq!(wrong.problems.len(), 1);
        assert_eq!(body(&wrong.requests[0]), "body");
    }

    #[test]
    fn a_body_may_come_from_files_and_scripts_are_no_part_of_it() {
        let text = "< {%\n  request.variables.set('a', 1)\n%}\nPOST http://a.io\n\n--b\n\n< ./a.png\n--b\n<@latin1 b.txt\n<root>\n--b--\n\n\
            > {%\n  client.global.set(\"token\", response.body.token);\n%}\n\n>>! out/{{name}}.json\n<> 2024.200.json\n\n\
            ###\nGET http://a.io\n\n<@ all.json\n> handle.js\n> {% client.log(1) %}";
        let file = parse(text);
        let [first, second] = &file.requests[..] else { panic!("{:#?}", file.requests) };
        assert_eq!(body(first), "--b\n\n[./a.png false None]\n--b\n[b.txt true Some(\"latin1\")]\n<root>\n--b--");
        assert_eq!(first.handlers, ["\n  client.global.set(\"token\", response.body.token);\n\n"]);
        assert!(first.has_other_scripts && second.has_other_scripts);
        assert_eq!(first.saves_to, Some(("out/{{name}}.json".into(), true)));
        assert_eq!(
            (body(second).as_str(), &second.handlers[..]),
            ("[all.json true None]", &[" client.log(1) \n".to_owned()][..])
        );
    }

    #[test]
    fn what_comments_say_of_a_request_counts() {
        let text = "# @no-redirect\n// @no-cookie-jar\n# @timeout 2 m\n# @connection-timeout 100 ms\n# @prompt otp The code\n# @note\n# @name = a b\nGET x";
        let request = &parse(text).requests[0];
        let options = Options {
            stays_at_redirects: true,
            leaves_cookies: true,
            is_asked_about: true,
            timeout: Some(120.0),
            connects_within: Some(0.1),
            ..Options::default()
        };
        assert_eq!((&request.options, request.name.as_deref()), (&options, Some("a b")));
        assert_eq!(request.prompts, [("otp".into(), "The code".into())]);
    }

    #[test]
    fn requests_of_one_name_are_told_apart() {
        let keys: Vec<String> =
            parse("GET a\n###\nGET a\n### x\nGET b\n### x\nGET c").requests.into_iter().map(|it| it.key).collect();
        assert_eq!(keys, ["GET a", "GET a (2)", "x", "x (2)"]);
    }

    #[test]
    fn each_part_of_a_text_is_known_for_what_it_is() {
        let text = "@a = {{b}}\n### Name\n# @name x\nPOST {{a}}/b HTTP/1.1\nAccept: a/{{b}}\n\n{\"{{c}}\": 1}\n";
        let expected = [
            "Variable:@a",
            "Reference:{{b}}",
            "Separator:###",
            "Title:Name",
            "Comment:# ",
            "Tag:@name",
            "Title:x",
            "Method:POST",
            "Reference:{{a}}",
            "Address:/b",
            "Version:HTTP/1.1",
            "HeaderName:Accept",
            "HeaderValue:a/",
            "Reference:{{b}}",
            "Reference:{{c}}",
        ];
        assert_eq!(parts(text), expected);
    }
}
