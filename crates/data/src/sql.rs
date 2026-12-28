//! SQL as text: which statements there are in it, what kind each is, and how names and values are written.

use std::ops::Range;

use anyhow::{Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A keyword or a name.
    Word,
    /// A name in quotes.
    Quoted,
    Text,
    Number,
    Sign,
    Comment,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub kind: Kind,
    pub at: Range<usize>,
}

/// The parts of a text, without the space between them. What begins and does not end goes on to the end of the text.
pub fn tokens(text: &str) -> Vec<Token> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text[at..];
        let byte = bytes[at];
        if byte.is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let until =
            |end: &str, from: usize| rest[from..].find(end).map_or(rest.len(), |found| from + found + end.len());
        let (kind, length) = match byte {
            b'-' if rest.starts_with("--") => (Kind::Comment, rest.find('\n').unwrap_or(rest.len())),
            b'/' if rest.starts_with("/*") => (Kind::Comment, comment(rest)),
            b'\'' => (Kind::Text, quoted(rest, '\'', false)),
            b'e' | b'E' if rest[1..].starts_with('\'') => (Kind::Text, 1 + quoted(&rest[1..], '\'', true)),
            b'"' | b'`' => (Kind::Quoted, quoted(rest, byte as char, false)),
            b'[' if rest[1..].starts_with(|c: char| c.is_alphabetic()) && !is_index(text, at) => {
                (Kind::Quoted, until("]", 1))
            }
            b'$' => match dollar(rest) {
                Some(tag) => (Kind::Text, until(&rest[..tag], tag)),
                None => (Kind::Sign, 1),
            },
            b'0'..=b'9' => (Kind::Number, rest.find(|c: char| !c.is_alphanumeric() && c != '.').unwrap_or(rest.len())),
            _ => {
                let word = rest.find(|c: char| !is_of_word(c)).unwrap_or(rest.len());
                if word > 0 { (Kind::Word, word) } else { (Kind::Sign, rest.chars().next().map_or(1, char::len_utf8)) }
            }
        };
        tokens.push(Token { kind, at: at..at + length });
        at += length;
    }
    tokens
}

pub fn is_of_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Whether a bracket reads from an array rather than being around a name.
fn is_index(text: &str, at: usize) -> bool {
    text[..at].ends_with(|c: char| is_of_word(c) || matches!(c, ')' | ']' | '"'))
}

/// How long the comment at the start of a text is, in which there may be others.
fn comment(text: &str) -> usize {
    let (mut depth, mut at) = (0, 0);
    while at < text.len() {
        let rest = &text.as_bytes()[at..];
        if rest.starts_with(b"/*") {
            (depth, at) = (depth + 1, at + 2);
        } else if rest.starts_with(b"*/") {
            (depth, at) = (depth - 1, at + 2);
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    text.len()
}

/// How long the quoted part at the start of a text is. A quote within it is written twice, or behind a backslash.
fn quoted(text: &str, quote: char, escapes: bool) -> usize {
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        if escapes && c == '\\' {
            chars.next();
        } else if c == quote && chars.next_if(|(_, next)| *next == quote).is_none() {
            return at + quote.len_utf8();
        }
    }
    text.len()
}

/// How long the `$tag$` is with which a text begins, if it does.
fn dollar(text: &str) -> Option<usize> {
    let end = 1 + text[1..].find('$')?;
    let tag = &text[1..end];
    let is_tag = !tag.starts_with(|c: char| c.is_ascii_digit()) && tag.chars().all(|c| c.is_alphanumeric() || c == '_');
    is_tag.then_some(end + 1)
}

/// The statements of a text, without the semicolons after them.
pub fn statements(text: &str) -> Vec<Range<usize>> {
    let mut statements = Vec::new();
    let mut of_statement: Vec<Token> = Vec::new();
    // How deep a trigger's or a function's own statements are.
    let mut depth = 0_usize;
    let mut take = |tokens: &mut Vec<Token>| {
        if let (Some(first), Some(last)) = (tokens.first(), tokens.last()) {
            statements.push(first.at.start..last.at.end);
        }
        tokens.clear();
    };
    for token in tokens(text) {
        let word = &text[token.at.clone()];
        let is_creating =
            of_statement.first().is_some_and(|first| text[first.at.clone()].eq_ignore_ascii_case("create"));
        match token.kind {
            Kind::Comment if of_statement.is_empty() => continue,
            Kind::Sign if word == ";" && depth == 0 => {
                take(&mut of_statement);
                continue;
            }
            Kind::Word if is_creating => match word.to_ascii_uppercase().as_str() {
                "BEGIN" => depth += 1,
                "CASE" if depth > 0 => depth += 1,
                "END" => depth = depth.saturating_sub(1),
                _ => {}
            },
            _ => {}
        }
        of_statement.push(token);
    }
    // Comments behind the last statement are no part of it.
    while of_statement.last().is_some_and(|last| last.kind == Kind::Comment) {
        of_statement.pop();
    }
    take(&mut of_statement);
    statements
}

/// The one statement a text has, without what is around it.
pub fn only(text: &str) -> Result<&str> {
    match &statements(text)[..] {
        [only] => Ok(&text[only.clone()]),
        [] => bail!("there is no statement in this"),
        _ => bail!("one statement at a time"),
    }
}

/// The statement a place is in, or the one before it where it is between two.
pub fn statement_at(text: &str, place: usize) -> Option<Range<usize>> {
    let statements = statements(text);
    // Right behind a statement's semicolon the user has just written it.
    let line = text[..place].rfind('\n').map_or(0, |at| at + 1);
    let on_line = |it: &&Range<usize>| it.start <= place && it.end >= line;
    let within = statements.iter().find(|it| it.start <= place && place <= it.end);
    within
        .or_else(|| statements.iter().rev().find(on_line))
        .or_else(|| statements.iter().find(|it| it.start >= place))
        .or(statements.last())
        .cloned()
}

fn words(sql: &str) -> impl Iterator<Item = String> + '_ {
    let words = tokens(sql).into_iter().filter(|token| token.kind == Kind::Word);
    words.map(|token| sql[token.at].to_ascii_uppercase())
}

/// What a statement begins with, in capitals.
pub fn verb(sql: &str) -> String {
    let first = tokens(sql).into_iter().find(|token| token.kind != Kind::Comment && &sql[token.at.clone()] != "(");
    first.map(|token| sql[token.at].to_ascii_uppercase()).unwrap_or_default()
}

/// Whether a statement is of a kind that only looks. What it calls may still change something, which the database itself
/// has to refuse.
pub fn only_looks(sql: &str) -> bool {
    matches!(verb(sql).as_str(), "SELECT" | "WITH" | "VALUES" | "TABLE" | "EXPLAIN" | "SHOW" | "PRAGMA")
}

/// Whether a statement copies between the database and whoever asks it.
pub fn copies_here(sql: &str) -> bool {
    verb(sql) == "COPY" && words(sql).any(|word| word == "STDIN" || word == "STDOUT")
}

/// Whether what a statement answers can be read page by page.
pub fn has_pages(sql: &str) -> bool {
    matches!(verb(sql).as_str(), "SELECT" | "WITH" | "VALUES" | "TABLE")
}

/// What a statement would do to a whole table or more, which is seldom what was meant.
pub fn sweeps(sql: &str) -> Option<&'static str> {
    let has_condition = words(sql).any(|word| word == "WHERE");
    match verb(sql).as_str() {
        "DELETE" if !has_condition => Some("deletes every row"),
        "UPDATE" if !has_condition => Some("changes every row"),
        "TRUNCATE" => Some("deletes every row"),
        "DROP" => Some("drops what it names, with all that is in it"),
        _ => None,
    }
}

/// One page of what a statement answers.
pub fn page(sql: &str, from: u64, length: u64) -> String {
    // On lines of its own, since it may end with a comment.
    format!("SELECT * FROM (\n{sql}\n) AS page LIMIT {length} OFFSET {from}")
}

/// A name as it is written in SQL, whatever it is.
pub fn name(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A name without quotes where it needs none.
pub fn short_name(it: &str) -> String {
    let is_plain = it.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && it.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !RESERVED.contains(&it.to_ascii_uppercase().as_str());
    if is_plain { it.to_owned() } else { name(it) }
}

pub fn text(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// Words that cannot be names without quotes.
pub const RESERVED: &[&str] = &[
    "ALL",
    "ANALYSE",
    "ANALYZE",
    "AND",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "BOTH",
    "CASE",
    "CAST",
    "CHECK",
    "COLLATE",
    "COLUMN",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CURRENT_DATE",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "DEFAULT",
    "DEFERRABLE",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DO",
    "DROP",
    "ELSE",
    "END",
    "EXCEPT",
    "EXISTS",
    "FALSE",
    "FETCH",
    "FOR",
    "FOREIGN",
    "FROM",
    "FULL",
    "GRANT",
    "GROUP",
    "HAVING",
    "IN",
    "INDEX",
    "INITIALLY",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "LATERAL",
    "LEADING",
    "LEFT",
    "LIKE",
    "LIMIT",
    "NATURAL",
    "NOT",
    "NULL",
    "OFFSET",
    "ON",
    "ONLY",
    "OR",
    "ORDER",
    "OUTER",
    "PRIMARY",
    "REFERENCES",
    "RETURNING",
    "RIGHT",
    "SELECT",
    "SET",
    "SOME",
    "SYMMETRIC",
    "TABLE",
    "THEN",
    "TO",
    "TRAILING",
    "TRUE",
    "UNION",
    "UNIQUE",
    "UPDATE",
    "USER",
    "USING",
    "VALUES",
    "WHEN",
    "WHERE",
    "WINDOW",
    "WITH",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<&str> {
        statements(text).into_iter().map(|at| &text[at]).collect()
    }

    #[test]
    fn a_semicolon_ends_a_statement_unless_it_is_in_something() {
        let text =
            "select 1; -- one; or two\nselect ';' , \"a;b\", E'it\\'s;' /* ; /* ; */ ; */ from t;\n\n -- the end;";
        assert_eq!(split(text), ["select 1", "select ';' , \"a;b\", E'it\\'s;' /* ; /* ; */ ; */ from t"]);
        let function = "create function f() returns int as $body$ begin; return 1; end; $body$ language plpgsql";
        assert_eq!(split(&format!("{function};select $1")), [function, "select $1"]);
        let trigger = "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE b SET n = CASE WHEN 1 THEN 2 END; SELECT 1; END";
        assert_eq!(split(&format!("{trigger};\nBEGIN;\nselect a[1]; END")), [trigger, "BEGIN", "select a[1]", "END"]);
        assert_eq!(split("select 'open"), ["select 'open"]);
        assert!(split(" ;; -- nothing\n").is_empty());
    }

    #[test]
    fn the_statement_at_a_place_is_the_one_someone_would_mean() {
        let text = "select 1;\n\nselect 2\nfrom t;  -- why\n\nselect 3";
        let at = |place: usize| &text[statement_at(text, place).unwrap()];
        assert_eq!((at(0), at(9), at(11), at(21)), ("select 1", "select 1", "select 2\nfrom t", "select 2\nfrom t"));
        assert_eq!((at(32), at(37), at(text.len())), ("select 2\nfrom t", "select 3", "select 3"));
        assert_eq!(statement_at("  ", 1), None);
    }

    #[test]
    fn what_a_statement_does_is_told_from_how_it_is_written() {
        assert_eq!(verb("/* why */ (select 1)"), "SELECT");
        assert!(only_looks("with x as (select 1) select * from x") && only_looks("explain analyze select 1"));
        assert!(!only_looks("copy t to program 'sh'") && !only_looks("do $$ begin end $$") && !only_looks(""));
        assert!(has_pages("table users") && !has_pages("show all"));
        assert_eq!(sweeps("delete from users -- where"), Some("deletes every row"));
        assert_eq!(sweeps("update users set name = 'x' where id = 1"), None);
        assert!(sweeps("drop table users").is_some());
    }

    #[test]
    fn names_and_values_are_what_they_were_whatever_is_in_them() {
        assert_eq!((name("a\"b"), text("it's")), ("\"a\"\"b\"".into(), "'it''s'".into()));
        let shown = ["users", "Users", "user", "order_items2", "2fa"].map(short_name);
        assert_eq!(shown, ["users", "\"Users\"", "\"user\"", "order_items2", "\"2fa\""]);
    }
}
