//! The SQL Casterm writes itself: to read the rows of a table, and to change them.

use casterm_proto::database::Table;

use crate::sql::{short_name, text};
use crate::sqlite::ROW_ID;

/// A change to one row. A row is told by its key: the names of the columns and what they are in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Update { key: Values, to: Values },
    Insert { row: Values },
    Delete { key: Values },
}

/// Columns with what they are, or are to be; nothing is `NULL`.
pub type Values = Vec<Value>;
pub type Value = (String, Option<String>);

impl Change {
    pub fn sql(&self, table: &Table) -> String {
        let list = |values: &Values, between: &str, write: &dyn Fn(&Value) -> String| {
            values.iter().map(write).collect::<Vec<_>>().join(between)
        };
        let is = |(column, value): &Value| equals(table, column, value.as_deref());
        let name = full_name(table);
        match self {
            Self::Update { key, to } => {
                let set = |(column, value): &Value| {
                    format!("{} = {}", short_name(column), literal(table, column, value.as_deref()))
                };
                format!("UPDATE {name} SET {} WHERE {}", list(to, ", ", &set), list(key, " AND ", &is))
            }
            Self::Insert { row } if row.is_empty() => format!("INSERT INTO {name} DEFAULT VALUES"),
            Self::Insert { row } => {
                let columns = list(row, ", ", &|(column, _)| short_name(column));
                let values = list(row, ", ", &|(column, value)| literal(table, column, value.as_deref()));
                format!("INSERT INTO {name} ({columns}) VALUES ({values})")
            }
            Self::Delete { key } => format!("DELETE FROM {name} WHERE {}", list(key, " AND ", &is)),
        }
    }
}

/// Reads the rows of a table, those that a condition holds for, by a column and then always by its key, so that one page
/// goes on where the last one ended.
pub fn rows_of(table: &Table, condition: &str, order: Option<(&str, bool)>) -> String {
    let keys = table.columns.iter().filter(|column| column.is_key).map(|column| column.name.as_str());
    let first = order.map(|(column, falls)| format!("{}{}", short_name(column), if falls { " DESC" } else { "" }));
    let then = keys.filter(|key| order.is_none_or(|(column, _)| column != *key)).map(short_name);
    let order: Vec<String> = first.into_iter().chain(then).collect();
    // The number of a row is no column of the table, so it comes only when it is named.
    let has_number = table.columns.first().is_some_and(|first| first.name == ROW_ID && first.is_key);
    let mut sql = format!("SELECT {}* FROM {}", if has_number { "rowid, " } else { "" }, full_name(table));
    if !condition.trim().is_empty() {
        // In the first line, as what is wrong in it is told with the line where that is another one.
        sql.push_str(&format!(" WHERE {}", condition.trim()));
    }
    if !order.is_empty() {
        // On a line of its own, since the condition may end with a comment.
        sql.push_str(&format!("\nORDER BY {}", order.join(", ")));
    }
    sql
}

/// The condition that a column has a value.
pub fn equals(table: &Table, column: &str, value: Option<&str>) -> String {
    match value {
        Some(_) => format!("{} = {}", short_name(column), literal(table, column, value)),
        None => format!("{} IS NULL", short_name(column)),
    }
}

fn full_name(table: &Table) -> String {
    format!("{}.{}", short_name(&table.schema), short_name(&table.name))
}

/// A value as SQL has it: a number for a column of numbers, and otherwise a text, which the database reads as what the
/// column is.
fn literal(table: &Table, column: &str, value: Option<&str>) -> String {
    let Some(value) = value else { return "NULL".into() };
    let kind = table.columns.iter().find(|it| it.name == column).map(|it| it.kind.as_str()).unwrap_or_default();
    let is_plain = match kind {
        "boolean" | "bool" => matches!(value, "true" | "false"),
        "blob" | "" => is_bytes(value),
        kind => is_of_numbers(kind) && value.parse::<f64>().is_ok_and(f64::is_finite) && !value.starts_with('+'),
    };
    if is_plain { value.to_owned() } else { text(value) }
}

/// Whether a type is one of numbers, by any of its names.
pub fn is_of_numbers(kind: &str) -> bool {
    let kind = kind.split('(').next().unwrap_or_default().trim();
    let is_whole = kind.contains("int") && !kind.contains("point") && !kind.contains("interval");
    let others = ["real", "numeric", "decimal", "float", "double", "double precision", "money", "serial", "oid"];
    !kind.ends_with("[]")
        && !kind.contains("range")
        && (is_whole || kind.starts_with("float") || others.contains(&kind))
}

fn is_bytes(value: &str) -> bool {
    let bytes = value.strip_prefix("x'").and_then(|value| value.strip_suffix('\''));
    bytes.is_some_and(|bytes| bytes.len() % 2 == 0 && bytes.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use casterm_proto::database::Column;

    use super::*;

    fn table() -> Table {
        let column = |name: &str, kind: &str, is_key: bool| Column {
            name: name.into(),
            kind: kind.into(),
            is_nullable: !is_key,
            is_key,
            is_given: false,
            refers_to: None,
        };
        let columns = vec![
            column("id", "integer", true),
            column("Name", "text", false),
            column("paid", "boolean", false),
            column("at", "point", false),
        ];
        Table { schema: "public".into(), name: "order".into(), is_view: false, columns }
    }

    fn values(values: &[(&str, Option<&str>)]) -> Values {
        values.iter().map(|(column, value)| ((*column).into(), value.map(Into::into))).collect()
    }

    #[test]
    fn a_change_says_which_row_and_what() {
        let sql = |change: Change| change.sql(&table());
        let update = Change::Update {
            key: values(&[("id", Some("5"))]),
            to: values(&[("Name", Some("it's 5")), ("paid", Some("true")), ("at", None)]),
        };
        assert_eq!(
            sql(update),
            "UPDATE public.\"order\" SET \"Name\" = 'it''s 5', paid = true, at = NULL WHERE id = 5"
        );
        let insert = Change::Insert { row: values(&[("id", Some("1; drop")), ("at", Some("1"))]) };
        assert_eq!(sql(insert), "INSERT INTO public.\"order\" (id, at) VALUES ('1; drop', '1')");
        assert_eq!(sql(Change::Insert { row: Vec::new() }), "INSERT INTO public.\"order\" DEFAULT VALUES");
        let delete = Change::Delete { key: values(&[("id", Some("5")), ("Name", None)]) };
        assert_eq!(sql(delete), "DELETE FROM public.\"order\" WHERE id = 5 AND \"Name\" IS NULL");
    }

    #[test]
    fn rows_are_read_in_an_order_that_stays() {
        assert_eq!(rows_of(&table(), "", None), "SELECT * FROM public.\"order\"\nORDER BY id");
        let sorted = rows_of(&table(), " paid -- yes", Some(("Name", true)));
        assert_eq!(sorted, "SELECT * FROM public.\"order\" WHERE paid -- yes\nORDER BY \"Name\" DESC, id");
        assert_eq!(rows_of(&table(), "", Some(("id", true))), "SELECT * FROM public.\"order\"\nORDER BY id DESC");
    }

    #[test]
    fn numbers_are_known_by_their_types() {
        for kind in ["integer", "int8", "bigint", "numeric(10,2)", "double precision", "float4", "serial"] {
            assert!(is_of_numbers(kind), "{kind}");
        }
        for kind in ["text", "point", "interval", "int4range", "integer[]", "uuid", ""] {
            assert!(!is_of_numbers(kind), "{kind}");
        }
    }
}
