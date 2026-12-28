//! Finding the tests in a file's text, as its language and what the project tests with write them.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ignore::WalkState;
use tree_sitter::{Node, Parser};

use crate::{Language, files};

/// A test, or a group of them, in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    /// The names of the groups it is in, the outermost first, and its own at the end. Titles that are put together as the
    /// test runs are as they are written, such as `adds %i` or `works with ${name}`.
    pub names: Vec<String>,
    /// The namespace its classes are in, in C#.
    pub space: String,
    /// The line with its name, from 1.
    pub line: u32,
    /// All of its lines, with what is written before it such as its attributes.
    pub lines: RangeInclusive<u32>,
    pub is_group: bool,
    /// Whether it runs with arguments, once for each of its cases.
    pub takes_arguments: bool,
}

/// A larger file is generated, or no test.
const LARGEST: u64 = 2 << 20;

/// What a node of a file's syntax tree is to whoever looks for tests.
struct Found<'a> {
    name: String,
    /// Where its name is, and where it begins, as with its first attribute. It ends with the node itself.
    at: Node<'a>,
    begins: Node<'a>,
    is: Is,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Is {
    Test {
        takes_arguments: bool,
    },
    Group,
    /// A namespace, for what is in it, or for all that comes after it.
    Space {
        goes_on: bool,
    },
}

const TEST: Is = Is::Test { takes_arguments: false };

/// Says what a node is, given the file's text.
type Look = for<'a> fn(Node<'a>, &str) -> Option<Found<'a>>;

/// The tests in a file, in the order they are written, each after the groups it is in.
pub fn find(path: &Path, text: &str) -> Vec<Test> {
    let Some((grammar, look)) = known(path, text) else { return Vec::new() };
    let mut parser = Parser::new();
    let parsed = parser.set_language(&grammar).ok().and_then(|()| parser.parse(text, None));
    let Some(tree) = parsed else { return Vec::new() };

    let mut tests: Vec<Test> = Vec::new();
    // What the walk is in, by the nodes: groups with their names, and namespaces.
    let mut within: Vec<(usize, String, Is)> = Vec::new();
    let mut cursor = tree.walk();
    'walk: loop {
        let node = cursor.node();
        if let Some(Found { name, at, begins, is }) = look(node, text) {
            let line = |row: usize| row as u32 + 1;
            if !matches!(is, Is::Space { .. }) {
                let names = within.iter().filter(|(.., is)| *is == Is::Group).map(|(_, name, _)| name.clone());
                let spaces = within.iter().filter(|(.., is)| matches!(is, Is::Space { .. }));
                tests.push(Test {
                    names: names.chain([name.clone()]).collect(),
                    space: spaces.map(|(_, name, _)| name.as_str()).collect::<Vec<_>>().join("."),
                    line: line(at.start_position().row),
                    lines: line(begins.start_position().row)..=line(node.end_position().row),
                    is_group: is == Is::Group,
                    takes_arguments: is == Is::Test { takes_arguments: true },
                });
            }
            if !matches!(is, Is::Test { .. }) {
                within.push((node.id(), name, is));
            }
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            let left = cursor.node().id();
            within.pop_if(|(node, _, is)| *node == left && *is != Is::Space { goes_on: true });
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    let has_tests = |group: &Test| {
        let inside = |test: &Test| !test.is_group && test.names.len() > group.names.len();
        tests.iter().any(|test| inside(test) && test.names.starts_with(&group.names))
    };
    let kept: Vec<bool> = tests.iter().map(|test| !test.is_group || has_tests(test)).collect();
    tests.into_iter().zip(kept).filter(|(_, kept)| *kept).map(|(test, _)| test).collect()
}

/// The test a line is in, or else the group.
pub fn at_line(tests: &[Test], line: u32) -> Option<&Test> {
    // What is within comes after what it is in.
    tests.iter().rev().find(|test| test.lines.contains(&line))
}

/// Every test of a project, by its file.
pub fn all(root: &Path) -> BTreeMap<PathBuf, Vec<Test>> {
    let found = Mutex::new(BTreeMap::new());
    files::walk(root).build_parallel().run(|| {
        let found = &found;
        Box::new(move |entry| {
            let Ok(entry) = entry else { return WalkState::Continue };
            let is_small = || entry.metadata().is_ok_and(|file| file.is_file() && file.len() <= LARGEST);
            if may_be_in(entry.path())
                && is_small()
                && let Ok(text) = std::fs::read_to_string(entry.path())
            {
                let tests = find(entry.path(), &text);
                if !tests.is_empty() {
                    found.lock().unwrap_or_else(PoisonError::into_inner).insert(entry.into_path(), tests);
                }
            }
            WalkState::Continue
        })
    });
    found.into_inner().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a file is in a language whose tests are known.
pub fn may_be_in(path: &Path) -> bool {
    Language::of(path).is_some_and(|(language, _)| is_tested(language))
}

fn is_tested(language: &str) -> bool {
    matches!(language, "csharp" | "python" | "rust" | "go") || is_script(language)
}

fn is_script(language: &str) -> bool {
    ["typescript", "typescriptreact", "javascript", "javascriptreact"].contains(&language)
}

/// The grammar of a file that may have tests, and what they look like in it.
fn known(path: &Path, text: &str) -> Option<(tree_sitter::Language, Look)> {
    let (language, _) = Language::of(path)?;
    let name = path.file_stem()?.to_str()?;
    match language {
        "csharp" if text.contains("Test") || text.contains("Fact") || text.contains("Theory") => {
            Some((tree_sitter_c_sharp::LANGUAGE.into(), in_csharp))
        }
        "python" if name.starts_with("test_") || name.ends_with("_test") || name == "tests" => {
            Some((tree_sitter_python::LANGUAGE.into(), in_python))
        }
        "rust" if text.contains("test") => Some((tree_sitter_rust::LANGUAGE.into(), in_rust)),
        "go" if name.ends_with("_test") => Some((tree_sitter_go::LANGUAGE.into(), in_go)),
        "typescript" if is_script_of_tests(path, name, text) => {
            Some((tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), in_script))
        }
        language if is_script(language) && is_script_of_tests(path, name, text) => {
            Some((tree_sitter_typescript::LANGUAGE_TSX.into(), in_script))
        }
        _ => None,
    }
}

/// The packages a script takes its tests from, where they are not there by themselves.
pub const FROM: [&str; 5] = ["vitest", "@jest/globals", "@playwright/test", "node:test", "bun:test"];

/// Whether a script takes something from a package.
pub fn takes_from(text: &str, package: &str) -> bool {
    text.contains(&format!("\"{package}\"")) || text.contains(&format!("'{package}'"))
}

fn is_script_of_tests(path: &Path, name: &str, text: &str) -> bool {
    let is_named = name.ends_with(".test") || name.ends_with(".spec");
    is_named || path.iter().any(|part| part == "__tests__") || FROM.iter().any(|from| takes_from(text, from))
}

fn words<'t>(node: Node, text: &'t str) -> &'t str {
    text.get(node.byte_range()).unwrap_or_default()
}

/// Classes with methods that xUnit, NUnit, MSTest or TUnit runs by their attributes.
fn in_csharp<'a>(node: Node<'a>, text: &str) -> Option<Found<'a>> {
    let at = node.child_by_field_name("name")?;
    let is = match node.kind() {
        "namespace_declaration" => Is::Space { goes_on: false },
        "file_scoped_namespace_declaration" => Is::Space { goes_on: true },
        "class_declaration" | "record_declaration" => Is::Group,
        "method_declaration" if has_test_attribute(node, text) => {
            let parameters = node.child_by_field_name("parameters");
            Is::Test { takes_arguments: parameters.is_some_and(|it| it.named_child_count() > 0) }
        }
        _ => return None,
    };
    Some(Found { name: words(at, text).to_owned(), at, begins: node, is })
}

fn has_test_attribute(method: Node, text: &str) -> bool {
    let mut cursor = method.walk();
    let lists: Vec<Node> = method.children(&mut cursor).filter(|it| it.kind() == "attribute_list").collect();
    let mut attributes = lists.into_iter().flat_map(|list| {
        let mut cursor = list.walk();
        list.children(&mut cursor).filter_map(|it| it.child_by_field_name("name")).collect::<Vec<_>>()
    });
    attributes.any(|name| {
        let name = words(name, text).rsplit('.').next().unwrap_or_default().trim_end_matches("Attribute");
        // xUnit's have relatives of other packages, such as SkippableFact.
        let is_xunits = name.ends_with("Fact") || name.ends_with("Theory");
        is_xunits || ["Test", "TestCase", "TestCaseSource", "TestMethod", "DataTestMethod"].contains(&name)
    })
}

/// Functions and classes as pytest collects them, those of unittest too.
fn in_python<'a>(node: Node<'a>, text: &str) -> Option<Found<'a>> {
    let at = node.child_by_field_name("name")?;
    let name = words(at, text);
    let is = match node.kind() {
        // One in another function is that one's own.
        "function_definition" if name.starts_with("test") => {
            let mut around = std::iter::successors(node.parent(), Node::parent);
            (!around.any(|it| it.kind() == "function_definition")).then_some(TEST)?
        }
        "class_definition" => {
            let bases = node.child_by_field_name("superclasses").map(|bases| words(bases, text));
            let is_collected = name.starts_with("Test") || bases.is_some_and(|bases| bases.contains("TestCase"));
            is_collected.then_some(Is::Group)?
        }
        _ => return None,
    };
    let begins = node.parent().filter(|parent| parent.kind() == "decorated_definition").unwrap_or(node);
    Some(Found { name: name.to_owned(), at, begins, is })
}

/// Functions with an attribute that ends in `test`, such as `#[tokio::test]`, and the modules around them.
fn in_rust<'a>(node: Node<'a>, text: &str) -> Option<Found<'a>> {
    let at = node.child_by_field_name("name")?;
    let mut begins = node;
    let is = match node.kind() {
        "mod_item" if node.child_by_field_name("body").is_some() => Is::Group,
        "function_item" => {
            let mut is_test = false;
            while let Some(before) = begins.prev_sibling().filter(|it| it.kind() == "attribute_item") {
                let attribute = words(before, text).trim_start_matches(['#', '[']);
                let name = attribute.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':')).next();
                let last = name.and_then(|name| name.rsplit("::").next()).unwrap_or_default();
                is_test |= matches!(last, "test" | "rstest" | "test_case");
                begins = before;
            }
            is_test.then_some(TEST)?
        }
        _ => return None,
    };
    Some(Found { name: words(at, text).to_owned(), at, begins, is })
}

fn in_go<'a>(node: Node<'a>, text: &str) -> Option<Found<'a>> {
    let at = node.child_by_field_name("name").filter(|_| node.kind() == "function_declaration")?;
    let name = words(at, text);
    let rest = name.strip_prefix("Test").filter(|_| name != "TestMain")?;
    let is_test = !rest.starts_with(char::is_lowercase);
    is_test.then(|| Found { name: name.to_owned(), at, begins: node, is: TEST })
}

/// Calls such as `it("adds", …)`, `describe.skip(…)` and `test.each([…])("adds %i", …)`.
fn in_script<'a>(node: Node<'a>, text: &str) -> Option<Found<'a>> {
    let callee = node.child_by_field_name("function").filter(|_| node.kind() == "call_expression")?;
    // Down through what is called for it: `test.describe.serial`, and the table of `it.each`.
    let (mut inner, mut parts) = (callee, Vec::new());
    let root = loop {
        match inner.kind() {
            "identifier" => break words(inner, text),
            "member_expression" => {
                parts.push(words(inner.child_by_field_name("property")?, text));
                inner = inner.child_by_field_name("object")?;
            }
            "call_expression" => inner = inner.child_by_field_name("function")?,
            _ => return None,
        }
    };
    /// What gives the function that then takes the title.
    const MAKES: [&str; 4] = ["each", "for", "skipIf", "runIf"];
    const CHANGES: [&str; 12] = [
        "only",
        "skip",
        "todo",
        "concurrent",
        "sequential",
        "fails",
        "failing",
        "shuffle",
        "serial",
        "parallel",
        "fixme",
        "describe",
    ];
    let is_made = callee.kind() == "call_expression";
    let is_known = |part: &&str| CHANGES.contains(part) || is_made && MAKES.contains(part);
    if !parts.iter().all(is_known) {
        return None;
    }
    let is = match root {
        "describe" | "suite" | "context" | "fdescribe" | "xdescribe" => Is::Group,
        "it" | "test" | "specify" | "fit" | "xit" | "xtest" if parts.contains(&"describe") => Is::Group,
        "it" | "test" | "specify" | "fit" | "xit" | "xtest" => Is::Test { takes_arguments: is_made },
        _ => return None,
    };
    let arguments = node.child_by_field_name("arguments").filter(|it| it.kind() == "arguments")?;
    let first = arguments.named_child(0)?;
    let written = words(first, text);
    let name = match first.kind() {
        "string" => unescaped(written.get(1..written.len().saturating_sub(1))?),
        "template_string" => unescaped(written.trim_matches('`')),
        // A class or a function gives its own name.
        "identifier" if written.starts_with(char::is_uppercase) => written.to_owned(),
        // Playwright's groups may have no title.
        "arrow_function" | "function_expression" => return None,
        _ if arguments.named_child_count() > 1 => format!("${{{written}}}"),
        _ => return None,
    };
    Some(Found { name, at: node, begins: node, is })
}

/// What a JavaScript string says.
fn unescaped(written: &str) -> String {
    let (mut said, mut rest) = (String::new(), written.chars());
    while let Some(c) = rest.next() {
        match c {
            '\\' => match rest.next() {
                Some('n') => said.push('\n'),
                Some('t') => said.push('\t'),
                Some(other) => said.push(other),
                None => {}
            },
            c => said.push(c),
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests in a text, as `line name > name`, with a mark at the end of groups.
    fn found(file: &str, text: &str) -> Vec<String> {
        let line = |test: Test| {
            let mark = if test.is_group { " >" } else { "" };
            format!("{} {}{mark}", test.line, test.names.join(" > "))
        };
        find(Path::new(file), text).into_iter().map(line).collect()
    }

    #[test]
    fn scripts_name_tests_in_calls() {
        let text = r#"
            import { describe, it } from "vitest";
            describe("Cart", () => {
              it('is "empty"', () => { expect(pattern.test("x")).toBe(1) });
              describe.skip(Item, () => {
                it.each([
                  [1, 2],
                ])("adds %i", async (a) => {});
                test.concurrent.only(`works with ${name}`, fn);
              });
              describe("nothing", () => { beforeEach(() => {}) });
              it(title + 1, () => {});
              it.skipIf(isSlow)("is quick", () => {});
            });
            test.describe("a page", () => { test.beforeEach("x", () => {}); test("opens", async ({ page }) => {}); });
            test.use({ x: 1 });
        "#;
        let expected = [
            "3 Cart >",
            "4 Cart > is \"empty\"",
            "5 Cart > Item >",
            "6 Cart > Item > adds %i",
            "9 Cart > Item > works with ${name}",
            "12 Cart > ${title + 1}",
            "13 Cart > is quick",
            "15 a page >",
            "15 a page > opens",
        ];
        assert_eq!(found("cart.test.tsx", text), expected);
        assert_eq!(found("src/cart.ts", text), expected, "it takes them from vitest");
        assert!(found("src/cart.ts", "describe('x', () => { it('y', () => {}) })").is_empty());
    }

    #[test]
    fn csharp_tests_have_attributes_and_their_classes_a_namespace() {
        let text = "namespace Shop.Tests;\n\npublic class CartTests\n{\n    [Fact]\n    public void Adds() {}\n\n    \
                    [Theory, InlineData(1)]\n    [Trait(\"a\", \"b\")]\n    public async Task Costs(int a) {}\n\n    \
                    public void Helps() {}\n\n    public class Empty\n    {\n        [NUnit.Framework.TestAttribute]\n        \
                    public void Is() {}\n    }\n}\npublic class Other { [SetUp] void A() {} }\n";
        let tests = find(Path::new("CartTests.cs"), text);
        let names: Vec<_> = tests.iter().map(|test| (test.line, test.names.join("+"), test.lines.clone())).collect();
        assert_eq!(
            names,
            [
                (3, "CartTests".into(), 3..=19),
                (6, "CartTests+Adds".into(), 5..=6),
                (10, "CartTests+Costs".into(), 8..=10),
                (14, "CartTests+Empty".into(), 14..=18),
                (17, "CartTests+Empty+Is".into(), 16..=17),
            ]
        );
        assert!(tests.iter().all(|test| test.space == "Shop.Tests"));
        let blocks = "namespace A { namespace B.C { class T { [Test] void M() {} } } class U { [Test] void N() {} } }";
        let spaces: Vec<_> = find(Path::new("T.cs"), blocks).into_iter().map(|test| test.space).collect();
        assert_eq!(spaces, ["A.B.C", "A.B.C", "A", "A"]);
    }

    #[test]
    fn python_tests_are_told_by_their_names() {
        let text = "import x\n\n@mark.slow\ndef test_a():\n    def test_inner(): pass\n\nclass TestB:\n    async def \
                    test_c(self): pass\n    def helps(self): pass\n\nclass Old(unittest.TestCase):\n    def test_d(self): pass\n";
        let expected = ["4 test_a", "7 TestB >", "8 TestB > test_c", "11 Old >", "12 Old > test_d"];
        assert_eq!(found("tests/test_x.py", text), expected);
        assert_eq!(find(Path::new("test_x.py"), text)[0].lines, 3..=5);
        assert!(found("x.py", text).is_empty());
    }

    #[test]
    fn rust_and_go_tests() {
        let text = "fn a() {}\nmod quiet { fn b() {} }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn c() {}\n    \
                    #[tokio::test(start_paused = true)]\n    #[ignore]\n    async fn d() {}\n    fn helps() {}\n}\n";
        assert_eq!(found("lib.rs", text), ["4 tests >", "6 tests > c", "9 tests > d"]);
        assert_eq!(find(Path::new("lib.rs"), text)[2].lines, 7..=9);
        let text = "package a\nfunc TestMain(m *testing.M) {}\nfunc TestA(t *testing.T) {}\nfunc Testify() {}\n";
        assert_eq!(found("a_test.go", text), ["3 TestA"]);
    }
}
