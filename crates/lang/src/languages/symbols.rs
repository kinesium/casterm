//! Finding symbols by their names in a whole project, which only the servers of its languages can.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::server::path_of;
use super::{Language, ServerRule};
use crate::{files, tools};

/// Something with a name in a project.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Symbol {
    name: String,
    /// What it is in, such as its class.
    #[serde(skip_serializing_if = "String::is_empty")]
    within: String,
    kind: &'static str,
    path: PathBuf,
    line: u32,
}

/// What was found, the closest to what was asked for first.
#[derive(Serialize)]
pub struct Symbols {
    /// As an agent reads it.
    text: String,
    symbols: Vec<Symbol>,
}

/// More servers of one kind than this are not started just to find something, as each takes its time and its memory.
const MOST_STARTED: usize = 4;
/// Folders of what a project was built from, or into.
const NOT_ITS_OWN: [&str; 5] = ["node_modules", "target", "obj", "venv", "vendor"];
/// More of them than this are counted rather than listed for an agent, who asks for something closer then.
const LISTED: usize = 60;

/// A file for each server that knows a project's symbols, by which it is started.
pub fn files_to_start(root: &Path, rules: &[ServerRule]) -> Vec<PathBuf> {
    let (mut looked, mut projects, mut found) = (HashSet::new(), HashSet::new(), Vec::new());
    for file in files::all(root) {
        let file = root.join(file);
        let Some((language, _)) = Language::of(&file) else { continue };
        for rule in rules.iter().filter(|rule| rule.symbols && rule.languages.iter().any(|it| it == language)) {
            let name = rule.tool.name.as_str();
            // The files of a folder are of one project.
            if !looked.insert((name, file.parent().map(Path::to_owned))) {
                continue;
            }
            let Some(project) = tools::root_with(&file, &rule.roots) else { continue };
            let is_few = projects.iter().filter(|(of, _)| *of == name).count() < MOST_STARTED;
            if is_few && projects.insert((name, project)) {
                found.push(file.clone());
            }
        }
    }
    found
}

/// The symbols in a server's answer that are in the project itself, and not in what it was built from or into.
pub fn read(answer: &Value, root: &Path) -> Vec<Symbol> {
    let symbol = |symbol: &Value| {
        let path = path_of(symbol["location"]["uri"].as_str()?)?;
        let is_own = |part: &std::ffi::OsStr| {
            let part = part.to_string_lossy();
            !part.starts_with('.') && !NOT_ITS_OWN.contains(&part.as_ref())
        };
        path.strip_prefix(root).ok().filter(|path| path.iter().all(is_own))?;
        let line = symbol["location"]["range"]["start"]["line"].as_u64().unwrap_or(0) as u32 + 1;
        // Some write a function with its parameters.
        let name = symbol["name"].as_str()?.split('(').next().unwrap_or_default().trim().to_owned();
        let within = container(symbol["containerName"].as_str().unwrap_or_default()).to_owned();
        Some(Symbol { name, within, kind: kind(symbol["kind"].as_u64()?), path, line })
    };
    answer.as_array().into_iter().flatten().filter_map(symbol).collect()
}

/// What something is in, without what Roslyn says besides: `in Cart (project Shop (net10.0))`.
fn container(written: &str) -> &str {
    let within = written.strip_prefix("in ").unwrap_or(written);
    let within = within.split(" (project ").next().unwrap_or(within);
    if within.starts_with("project ") { "" } else { within }
}

/// What LSP's numbers mean.
fn kind(number: u64) -> &'static str {
    match number {
        1 => "file",
        2 => "module",
        3 => "namespace",
        4 => "package",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        22 => "enum member",
        23 => "struct",
        24 => "event",
        25 => "operator",
        26 => "type parameter",
        _ => "symbol",
    }
}

/// A name as it was asked for: what it is in, such as `Cart` of `Cart.total` or `Cart::total`, and the name itself. Few
/// servers know the first, so they are asked for the second alone.
pub fn parts(asked: &str) -> (&str, &str) {
    let is_between = |c: char| matches!(c, ':' | '.' | '#' | ' ');
    let (within, name) = asked.trim().rsplit_once(is_between).unwrap_or(("", asked.trim()));
    (within.trim_end_matches(is_between).rsplit(is_between).next().unwrap_or_default(), name)
}

/// How far down a list something is for what it is. Few look for a variable.
fn rank(kind: &str) -> u8 {
    match kind {
        "class" | "struct" | "interface" | "enum" => 0,
        "function" | "method" | "constructor" | "property" => 1,
        _ => 2,
    }
}

/// Puts what several servers found in one order, by how much a name is what was asked for, and says why others found
/// nothing.
pub fn told<'a>(
    mut symbols: Vec<Symbol>,
    asked: &str,
    root: &Path,
    failed: impl Iterator<Item = &'a anyhow::Error>,
) -> Symbols {
    let (within, asked) = parts(asked);
    let (within, lower) = (within.to_lowercase(), asked.to_lowercase());
    let is_there = |symbol: &Symbol| symbol.within.to_lowercase().contains(&within);
    if symbols.iter().any(is_there) {
        symbols.retain(is_there);
    }
    symbols.sort_by_cached_key(|symbol| {
        let name = symbol.name.to_lowercase();
        let closeness = [symbol.name == asked, name == lower, name.starts_with(&lower), name.contains(&lower)];
        let what = (Reverse(closeness), rank(symbol.kind), symbol.name.len(), symbol.name.clone());
        (what, symbol.path.clone(), symbol.line)
    });
    symbols.dedup_by(|a, b| (&a.name, &a.path, a.line) == (&b.name, &b.path, b.line));
    let mut lines: Vec<String> = symbols
        .iter()
        .take(LISTED)
        .map(|Symbol { name, within, kind, path, line }| {
            let path = path.strip_prefix(root).unwrap_or(path).display();
            let within = if within.is_empty() { String::new() } else { format!(" in {within}") };
            format!("{path}:{line}: {kind} {name}{within}")
        })
        .collect();
    if symbols.len() > LISTED {
        lines.push(format!("and {} more", symbols.len() - LISTED));
    }
    if lines.is_empty() {
        lines.push("Nothing is called that".into());
    }
    lines.extend(failed.map(|error| format!("Not everything was looked at: {error:#}")));
    let text = lines.join("\n");
    Symbols { text, symbols }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn symbols_of_the_project_come_the_closest_first() {
        let symbol = |name: &str, path: &str, line: u64| {
            let location = json!({ "uri": format!("file:///shop/{path}"), "range": { "start": { "line": line } } });
            json!({ "name": name, "kind": 6, "containerName": "Cart", "location": location })
        };
        let answer = json!([
            symbol("subtotal", "src/cart.ts", 8),
            symbol("Total(string currency)", "src/cart.ts", 4),
            symbol("totals", "src/cart.ts", 2),
            symbol("total", "node_modules/money/index.d.ts", 1),
            symbol("total", "src/cart.ts", 30),
            symbol("total", "src/cart.ts", 30),
            json!({ "name": "total", "kind": 12, "location": { "uri": "file:///shop/src/tax.ts" } }),
        ]);
        let missing = anyhow::anyhow!("gopls is not installed");
        let found = told(read(&answer, Path::new("/shop")), "Cart.total", Path::new("/shop"), [&missing].into_iter());
        let lines: Vec<&str> = found.text.lines().collect();
        assert_eq!(
            lines,
            [
                "src/cart.ts:31: method total in Cart",
                "src/cart.ts:5: method Total in Cart",
                "src/cart.ts:3: method totals in Cart",
                "src/cart.ts:9: method subtotal in Cart",
                "Not everything was looked at: gopls is not installed",
            ]
        );
    }

    #[test]
    fn a_container_is_only_its_name() {
        assert_eq!(container("in Cart (project Shop (net10.0))"), "Cart");
        assert_eq!(container("project Shop (net10.0)"), "");
        assert_eq!(container("Cart"), "Cart");
    }

    #[test]
    fn one_file_starts_each_server_of_a_project() {
        let folder = tempfile::tempdir().unwrap();
        for path in
            [".git/HEAD", "api/go.mod", "api/a/main.go", "api/b/b.go", "web/package.json", "web/src/app.ts", "a.md"]
        {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let files = files_to_start(folder.path(), &super::super::KNOWN.servers);
        let mut endings: Vec<_> = files.iter().filter_map(|file| file.extension()?.to_str()).collect();
        endings.sort_unstable();
        assert_eq!(endings, ["go", "ts"]);
    }
}
