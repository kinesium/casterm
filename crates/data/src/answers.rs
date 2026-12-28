//! What a database answers, as agents read it.

use casterm_proto::database::{Cell, Database, Rows, Table};

/// More than this no agent reads in one answer: rows, letters of a value, and letters of all rows.
const MOST_ROWS: usize = 100;
const LONGEST_VALUE: usize = 400;
const LONGEST: usize = 24_000;
/// How many tables are told with their columns.
const MOST_TABLES: usize = 60;

pub fn databases(databases: &[Database]) -> String {
    let line = |it: &Database| {
        let from = if it.from.is_empty() { "added by the user".into() } else { format!("from {}", it.from.join(", ")) };
        format!("{}: {}, {from}", it.name, it.address)
    };
    let lines: Vec<String> = databases.iter().map(line).collect();
    if lines.is_empty() { "No file of this project names a database".into() } else { lines.join("\n") }
}

/// Tables with their columns, of those whose names have some words.
pub fn tables(tables: &[Table], like: Option<&str>) -> String {
    let like = like.map(str::to_lowercase);
    let is_asked = |table: &&Table| {
        let name = format!("{}.{}", table.schema, table.name).to_lowercase();
        like.as_ref().is_none_or(|like| name.contains(like.as_str()))
    };
    let asked: Vec<&Table> = tables.iter().filter(is_asked).collect();
    let main = tables.first().map(|table| table.schema.as_str());
    let name = |table: &Table| {
        if Some(table.schema.as_str()) == main {
            table.name.clone()
        } else {
            format!("{}.{}", table.schema, table.name)
        }
    };
    match (asked.len(), like.is_some()) {
        (0, true) => return format!("No table has that in its name; there are {}", tables.len()),
        (0, false) => return "It has no tables".into(),
        (MOST_TABLES.., _) => {
            let names: Vec<String> = asked.iter().map(|table| name(table)).collect();
            return format!("Ask with a part of a name for the columns of:\n{}", names.join(", "));
        }
        _ => {}
    }
    let lines = asked.into_iter().map(|table| {
        let columns = table.columns.iter().map(|column| {
            let marks = [(column.is_key, " key"), (column.is_nullable, " null"), (column.is_given, " default")];
            let marks: String = marks.iter().filter(|(is_so, _)| *is_so).map(|(_, mark)| *mark).collect();
            let refers = column.refers_to.as_ref().map(|other| format!(" → {other}")).unwrap_or_default();
            format!("{} {}{marks}{refers}", column.name, column.kind)
        });
        let view = if table.is_view { " (view)" } else { "" };
        format!("{}{view}: {}", name(table), columns.collect::<Vec<_>>().join(", "))
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub fn rows(rows: &Rows) -> String {
    if rows.columns.is_empty() {
        return match rows.count {
            None => "Done".into(),
            Some(1) => "Done, 1 row".into(),
            Some(count) => format!("Done, {count} rows"),
        };
    }
    let mut text = rows.columns.iter().map(|column| column.name.as_str()).collect::<Vec<_>>().join(" | ");
    let mut told = 0;
    for row in rows.rows.iter().take(MOST_ROWS) {
        let row = row.iter().map(value).collect::<Vec<_>>().join(" | ");
        if text.len() + row.len() > LONGEST {
            break;
        }
        text.push('\n');
        text.push_str(&row);
        told += 1;
    }
    let there_are = rows.rows.len();
    text + &match rows.count {
        _ if there_are > told || rows.has_more => format!("\n(the first {told} rows; there are more)"),
        Some(count) => format!("\n(the first {told} rows of {count})"),
        None => format!("\n({told} rows)"),
    }
}

fn value(cell: &Cell) -> String {
    let (text, length) = match cell {
        Cell::Null(()) => return "NULL".into(),
        Cell::Text(text) => (text, text.len() as u64),
        Cell::Cut { start, length } => (start, *length),
    };
    let end = text.floor_char_boundary(LONGEST_VALUE);
    let shown = text[..end].replace('\\', "\\\\").replace('\n', "\\n");
    if (end as u64) < length { format!("{shown}… ({length} bytes)") } else { shown }
}

#[cfg(test)]
mod tests {
    use casterm_proto::database::{Column, RowColumn};

    use super::*;

    #[test]
    fn rows_are_lines_and_say_when_there_are_more() {
        let column = |name: &str| RowColumn { name: name.into(), kind: String::new() };
        let row = |note: Cell| vec![Cell::Text("1".into()), note];
        let mut answer = Rows {
            columns: vec![column("id"), column("note")],
            rows: vec![
                row(Cell::Null(())),
                row(Cell::Text("a\nb".into())),
                row(Cell::Cut { start: "x".into(), length: 9 }),
            ],
            ..Rows::default()
        };
        assert_eq!(rows(&answer), "id | note\n1 | NULL\n1 | a\\nb\n1 | x… (9 bytes)\n(3 rows)");
        answer.has_more = true;
        assert!(rows(&answer).ends_with("(the first 3 rows; there are more)"));
        answer.rows = vec![row(Cell::Text("é".repeat(5000))); 300];
        assert!(rows(&answer).len() < LONGEST + 100 && rows(&answer).contains("… (10000 bytes)"));
        assert_eq!(rows(&Rows { count: Some(2), ..Rows::default() }), "Done, 2 rows");
    }

    #[test]
    fn a_table_is_a_line_with_what_matters_of_its_columns() {
        let column = |name: &str, is_key: bool, refers_to: Option<&str>| Column {
            name: name.into(),
            kind: "integer".into(),
            is_nullable: !is_key,
            is_key,
            is_given: is_key,
            refers_to: refers_to.map(Into::into),
        };
        let table = |schema: &str, name: &str| Table {
            schema: schema.into(),
            name: name.into(),
            is_view: false,
            columns: vec![column("id", true, None), column("user_id", false, Some("users.id"))],
        };
        let all = [table("public", "orders"), table("billing", "invoices")];
        let expected = "billing.invoices: id integer key default, user_id integer null → users.id";
        assert_eq!(tables(&all, Some("INVO")), expected);
        assert_eq!(tables(&all, None).lines().count(), 2);
        assert_eq!(tables(&all, Some("x")), "No table has that in its name; there are 2");
        let many: Vec<Table> = (0..80).map(|at| table("public", &format!("t{at}"))).collect();
        assert!(tables(&many, None).ends_with("t78, t79"));
    }
}
