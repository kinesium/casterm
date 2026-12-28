//! What may come next where someone writes SQL.

use std::ops::Range;

use casterm_proto::database::{Column, Table};

use crate::sql::{self, Kind, Token, is_of_word, short_name};

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub label: String,
    /// What is said beside it, such as a column's type.
    pub detail: String,
    /// What is written, where that is not the label.
    pub insert: Option<String>,
    pub is: Is,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Is {
    Condition,
    Column,
    Table,
    Schema,
    Function,
    Keyword,
}

/// What is always followed by a name, so that names are offered before a letter of one is typed. Elsewhere that would only
/// be in the way of who goes on to the next line.
const BEFORE_NAMES: &[&str] = &[
    "SELECT",
    "FROM",
    "JOIN",
    "INTO",
    "UPDATE",
    "TABLE",
    "REFERENCES",
    "ON",
    "WHERE",
    "AND",
    "OR",
    "BY",
    "SET",
    "HAVING",
    "USING",
    "DISTINCT",
    ",",
];
const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "LEFT JOIN",
    "INNER JOIN",
    "ON",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "AS",
    "AND",
    "OR",
    "NOT",
    "NULL",
    "IS NULL",
    "IS NOT NULL",
    "IN",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "EXISTS",
    "DISTINCT",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "ASC",
    "DESC",
    "UNION",
    "UNION ALL",
    "EXCEPT",
    "INTERSECT",
    "WITH",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "RETURNING",
    "CREATE TABLE",
    "CREATE INDEX",
    "ALTER TABLE",
    "DROP TABLE",
    "ADD COLUMN",
    "PRIMARY KEY",
    "REFERENCES",
    "DEFAULT",
    "EXPLAIN",
    "ANALYZE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRUE",
    "FALSE",
    "USING",
    "OVER",
    "PARTITION BY",
    "ON CONFLICT",
    "DO NOTHING",
    "DO UPDATE SET",
];
const FUNCTIONS: &[&str] = &[
    "count",
    "sum",
    "avg",
    "min",
    "max",
    "coalesce",
    "nullif",
    "now",
    "date_trunc",
    "lower",
    "upper",
    "length",
    "trim",
    "substring",
    "replace",
    "concat",
    "round",
    "abs",
    "cast",
    "extract",
    "string_agg",
    "array_agg",
    "json_agg",
    "jsonb_build_object",
    "to_char",
    "greatest",
    "least",
    "row_number",
    "rank",
    "lag",
    "lead",
    "random",
    "generate_series",
];

/// A table a statement speaks of, by the name it has there.
struct Named<'a> {
    name: String,
    table: &'a Table,
}

/// The word someone is writing at a place, and what it may become, the likeliest first.
pub fn complete(text: &str, at: usize, tables: &[Table]) -> (Range<usize>, Vec<Suggestion>) {
    let start = text[..at]
        .rfind(|c: char| !is_of_word(c))
        .map_or(0, |before| before + text[before..].chars().next().map_or(1, char::len_utf8));
    let place = start..at;
    let all: Vec<Token> = sql::tokens(text).into_iter().filter(|token| token.kind != Kind::Comment).collect();
    // The statement ends where the next one begins, however far behind it someone goes on.
    let is_end = |token: &&Token| &text[token.at.clone()] == ";";
    let from = all.iter().rfind(|token| token.at.end <= at && is_end(token)).map_or(0, |token| token.at.end);
    let to = all.iter().find(|token| token.at.start >= at && is_end(token)).map_or(text.len(), |token| token.at.start);
    let tokens: Vec<Token> = all.into_iter().filter(|token| token.at.start >= from && token.at.end <= to).collect();
    let before: Vec<&Token> = tokens.iter().filter(|token| token.at.end <= start).collect();
    // Nobody wants a suggestion within what they quote, or for a number.
    let is_written = tokens.iter().any(|it| it.kind == Kind::Text && it.at.start < at && at <= it.at.end);
    let word = |token: &Token| text[token.at.clone()].to_ascii_uppercase();
    let wants_name = before.last().is_some_and(|last| BEFORE_NAMES.contains(&word(last).as_str()) || word(last) == ".");
    if is_written || start == at && !wants_name || text[start..].starts_with(|c: char| c.is_ascii_digit()) {
        return (place, Vec::new());
    }
    let named = named(text, &tokens, tables);
    if before.last().is_some_and(|last| &text[last.at.clone()] == ".") {
        let of = before.len().checked_sub(2).map(|of| unquoted(&text[before[of].at.clone()])).unwrap_or_default();
        return (place, of_name(&of, &named, tables));
    }
    let keyword = before.iter().rev().filter(|token| token.kind == Kind::Word).map(|token| word(token));
    let last = keyword.clone().find(|word| sql::RESERVED.contains(&word.as_str())).unwrap_or_default();
    let is_listing = before.last().is_some_and(|last| &text[last.at.clone()] == ",");
    let is_right_after = before.last().is_some_and(|it| word(it) == last || it.kind == Kind::Sign && is_listing);
    let wants_table = matches!(last.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE" | "TABLE" | "REFERENCES" | "ONLY");
    let mut suggestions = Vec::new();
    if wants_table && is_right_after {
        suggestions.extend(tables.iter().map(|table| of_table(table, tables)));
        suggestions.extend(schemas(tables));
        return (place, suggestions);
    }
    if last == "ON" {
        suggestions.extend(conditions(&named));
    }
    if named.is_empty() && last == "SELECT" {
        // The tables come after this, so every column could be meant.
        suggestions.extend(tables.iter().flat_map(|table| table.columns.iter().map(|it| of_column(it, &table.name))));
    }
    for Named { name, table } in &named {
        suggestions.extend(table.columns.iter().map(|column| of_column(column, name)));
    }
    let own = named.iter().map(|it| Suggestion {
        label: it.name.clone(),
        detail: it.table.name.clone(),
        insert: None,
        is: Is::Table,
    });
    suggestions.extend(own);
    suggestions.extend(FUNCTIONS.iter().map(|name| Suggestion {
        label: (*name).into(),
        detail: String::new(),
        insert: Some(format!("{name}(")),
        is: Is::Function,
    }));
    // Whoever writes in small letters goes on in them.
    let is_small =
        text[start..at].starts_with(|c: char| c.is_lowercase()) || start == at && !text[..at].contains("SELECT");
    suggestions.extend(KEYWORDS.iter().map(|keyword| Suggestion {
        label: if is_small { keyword.to_lowercase() } else { (*keyword).into() },
        detail: String::new(),
        insert: None,
        is: Is::Keyword,
    }));
    suggestions.dedup_by(|one, two| one.label == two.label && one.is == two.is);
    (place, suggestions)
}

fn unquoted(name: &str) -> String {
    match name.strip_prefix('"').and_then(|name| name.strip_suffix('"')) {
        Some(name) => name.replace("\"\"", "\""),
        None => name.to_owned(),
    }
}

fn is_name(token: &Token, text: &str) -> bool {
    let is_reserved = || sql::RESERVED.contains(&text[token.at.clone()].to_ascii_uppercase().as_str());
    token.kind == Kind::Quoted || token.kind == Kind::Word && !is_reserved()
}

/// The tables a statement names, each with the name it goes by there.
fn named<'a>(text: &str, tokens: &[Token], tables: &'a [Table]) -> Vec<Named<'a>> {
    let mut named = Vec::new();
    let (mut at, mut lists) = (0, false);
    while at < tokens.len() {
        let word = text[tokens[at].at.clone()].to_ascii_uppercase();
        let begins = matches!(word.as_str(), "FROM" | "JOIN" | "INTO" | "UPDATE");
        lists = begins || lists && !(tokens[at].kind == Kind::Word && sql::RESERVED.contains(&word.as_str()));
        at += 1;
        if !(begins || lists && word == ",") {
            continue;
        }
        let name =
            |at: usize| tokens.get(at).filter(|token| is_name(token, text)).map(|it| unquoted(&text[it.at.clone()]));
        let is =
            |at: usize, sign: &str| tokens.get(at).is_some_and(|it| text[it.at.clone()].eq_ignore_ascii_case(sign));
        let Some(mut table) = name(at) else { continue };
        let mut schema = None;
        at += 1;
        if is(at, ".")
            && let Some(inner) = name(at + 1)
        {
            schema = Some(std::mem::replace(&mut table, inner));
            at += 2;
        }
        at += usize::from(is(at, "AS"));
        let alias = name(at);
        at += usize::from(alias.is_some());
        let is_it = |it: &&Table| {
            it.name.eq_ignore_ascii_case(&table)
                && schema.as_ref().is_none_or(|schema| it.schema.eq_ignore_ascii_case(schema))
        };
        if let Some(found) = tables.iter().find(is_it) {
            named.push(Named { name: alias.unwrap_or(table), table: found });
        }
    }
    named
}

/// What there is behind a name and a dot: the columns of a table, or the tables of a schema.
fn of_name(name: &str, named: &[Named], tables: &[Table]) -> Vec<Suggestion> {
    let own = named.iter().find(|it| it.name.eq_ignore_ascii_case(name)).map(|it| it.table);
    let table = own.or_else(|| tables.iter().find(|table| table.name.eq_ignore_ascii_case(name)));
    if let Some(table) = table {
        return table.columns.iter().map(|column| of_column(column, &table.name)).collect();
    }
    let inside = tables.iter().filter(|table| table.schema.eq_ignore_ascii_case(name));
    inside.map(|table| Suggestion { insert: Some(short_name(&table.name)), ..of_table(table, &[]) }).collect()
}

fn of_column(column: &Column, table: &str) -> Suggestion {
    let detail = format!("{} · {table}", column.kind);
    Suggestion { label: column.name.clone(), detail, insert: Some(short_name(&column.name)), is: Is::Column }
}

fn of_table(table: &Table, among: &[Table]) -> Suggestion {
    // The first schema is the one that is meant where none is written.
    let is_plain = among.first().is_none_or(|first| first.schema == table.schema);
    let name = short_name(&table.name);
    let insert = if is_plain { name } else { format!("{}.{name}", short_name(&table.schema)) };
    let detail = if is_plain { String::new() } else { table.schema.clone() };
    let detail = if table.is_view { format!("{detail} view").trim().to_owned() } else { detail };
    Suggestion { label: table.name.clone(), detail, insert: Some(insert), is: Is::Table }
}

fn schemas(tables: &[Table]) -> Vec<Suggestion> {
    let mut names: Vec<&str> = tables.iter().map(|table| table.schema.as_str()).collect();
    names.dedup();
    let several = names.len() > 1;
    let suggest = |name: &str| Suggestion { label: name.into(), detail: "schema".into(), insert: None, is: Is::Schema };
    names.into_iter().filter(|_| several).map(suggest).collect()
}

/// How the last table that is joined belongs to those before it.
fn conditions(named: &[Named]) -> Vec<Suggestion> {
    let Some((last, before)) = named.split_last() else { return Vec::new() };
    let refers = |from: &Named, to: &Named| {
        let columns = from.table.columns.iter().filter_map(|column| Some((column, column.refers_to.as_ref()?)));
        let own = columns
            .filter_map(|(column, other)| Some((column, other.strip_prefix(&to.table.name)?.strip_prefix('.')?)));
        let condition = own.map(|(column, other)| {
            let side = |name: &str, column: &str| format!("{}.{}", short_name(name), short_name(column));
            format!("{} = {}", side(&from.name, &column.name), side(&to.name, other))
        });
        condition.collect::<Vec<_>>()
    };
    let found = before.iter().rev().flat_map(|other| [refers(last, other), refers(other, last)].concat());
    found.map(|label| Suggestion { label, detail: "foreign key".into(), insert: None, is: Is::Condition }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tables() -> Vec<Table> {
        let column = |name: &str, refers_to: Option<&str>| Column {
            name: name.into(),
            kind: "text".into(),
            is_nullable: false,
            is_key: name == "id",
            is_given: false,
            refers_to: refers_to.map(Into::into),
        };
        let table = |schema: &str, name: &str, columns| Table {
            schema: schema.into(),
            name: name.into(),
            is_view: false,
            columns,
        };
        vec![
            table("public", "users", vec![column("id", None), column("fullName", None)]),
            table("public", "orders", vec![column("id", None), column("user_id", Some("users.id"))]),
            table("billing", "invoices", vec![column("id", None), column("order", Some("orders.id"))]),
        ]
    }

    /// What is suggested at the `|` in a text, of one kind.
    fn at(text: &str, is: Is) -> Vec<String> {
        let place = text.find('|').unwrap();
        let (_, found) = complete(&text.replace('|', ""), place, &tables());
        found.into_iter().filter(|it| it.is == is).map(|it| it.insert.unwrap_or(it.label)).collect()
    }

    #[test]
    fn tables_come_where_a_table_is_meant() {
        let all = ["users", "orders", "billing.invoices"];
        for text in
            ["select * from |", "select 1; select * from us|", "select * from users, |", "insert into |", "UPDATE o|"]
        {
            assert_eq!(at(text, Is::Table), all, "{text}");
        }
        assert_eq!(at("select * from billing.|", Is::Table), ["invoices"]);
        assert_eq!(at("select * from |", Is::Schema), ["public", "billing"]);
        // Behind a whole name anything may come, also the next line.
        assert!(at("select * from users |", Is::Table).is_empty() && at("select 1; |", Is::Keyword).is_empty());
    }

    #[test]
    fn columns_are_of_the_tables_the_statement_names() {
        assert_eq!(at("select | from users u", Is::Column), ["id", "\"fullName\""]);
        assert_eq!(at("select o.| from users u join orders as o on true; select 1", Is::Column), ["id", "user_id"]);
        assert_eq!(at("select * from users where |", Is::Column), ["id", "\"fullName\""]);
        assert_eq!(at("update orders set |", Is::Column), ["id", "user_id"]);
        // Of all tables while none is named.
        assert_eq!(at("select |", Is::Column).len(), 6);
        assert!(at("select * from users where fullName = 'a|'", Is::Column).is_empty());
    }

    #[test]
    fn a_join_is_offered_what_its_tables_have_in_common() {
        let found = at("select * from users u join orders o on |", Is::Condition);
        assert_eq!(found, ["o.user_id = u.id"]);
        let found = at("select * from orders join billing.invoices on |", Is::Condition);
        assert_eq!(found, ["invoices.\"order\" = orders.id"]);
    }

    #[test]
    fn a_word_is_replaced_from_its_start() {
        let (place, found) = complete("select na", 9, &tables());
        assert_eq!(place, 7..9);
        assert!(
            found.iter().any(|it| it.label == "not") && found.iter().any(|it| it.insert.as_deref() == Some("count("))
        );
        assert_eq!(complete("SELECT Na", 9, &tables()).1.last().unwrap().label, "DO UPDATE SET");
    }
}
