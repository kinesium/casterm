//! A page of rows, as it is gathered from either kind of database.

use std::time::Instant;

use casterm_proto::database::{Cell, RowColumn, Rows, Source, Table};

/// How many rows are read at a time.
pub const LENGTH: usize = 200;
/// A page ends early where its rows are this large together, in bytes, and a value that is larger than the other is cut.
const LARGEST: usize = 6 << 20;
const LARGEST_CELL: usize = 16 << 10;

#[derive(Default)]
pub struct Page {
    rows: Vec<Vec<Cell>>,
    size: usize,
    /// Whether there were more than fit.
    is_full: bool,
    pub count: Option<u64>,
}

impl Page {
    pub fn push(&mut self, row: impl Iterator<Item = Option<String>>) {
        self.is_full |= self.rows.len() == LENGTH || self.size > LARGEST;
        if self.is_full {
            return;
        }
        let row: Vec<Cell> = row.map(cell).collect();
        self.size += row.iter().filter_map(Cell::text).map(str::len).sum::<usize>();
        self.rows.push(row);
    }

    pub fn finish(
        self,
        columns: Vec<(String, String)>,
        has_pages: bool,
        source: Option<Source>,
        started: Instant,
    ) -> Rows {
        let columns: Vec<_> = columns.into_iter().map(|(name, kind)| RowColumn { name, kind }).collect();
        Rows {
            count: self.count.filter(|_| columns.is_empty() || self.is_full && !has_pages),
            has_more: self.is_full && has_pages,
            columns,
            rows: self.rows,
            millis: started.elapsed().as_millis() as u64,
            source,
        }
    }
}

fn cell(text: Option<String>) -> Cell {
    match text {
        None => Cell::Null(()),
        Some(text) if text.len() > LARGEST_CELL => {
            let end = text.floor_char_boundary(LARGEST_CELL);
            Cell::Cut { start: text[..end].to_owned(), length: text.len() as u64 }
        }
        Some(text) => Cell::Text(text),
    }
}

/// The table rows are from, if all that tells its rows apart is among their columns.
pub fn source(table: &Table, columns: Vec<Option<String>>) -> Option<Source> {
    let mut keys = table.columns.iter().filter(|column| column.is_key).peekable();
    keys.peek()?;
    let has = |name: &str| columns.iter().flatten().any(|column| column == name);
    let is_whole = keys.all(|key| has(&key.name));
    is_whole.then(|| Source { schema: table.schema.clone(), table: table.name.clone(), columns })
}

/// Why changes to single rows are not made when one of them is not.
pub fn not_one(statement: &str, count: u64) -> anyhow::Error {
    anyhow::anyhow!(
        "nothing was changed, as this would change {count} rows and not one, which may be gone: {statement}"
    )
}
