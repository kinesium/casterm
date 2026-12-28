//! Reading what became of tests, from the reports of what ran them, and finding each of them in its file.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use casterm_proto::testing::{Outcome, Tested, Tests};
use regex::Regex;
use roxmltree::{Document, Node};
use serde_json::Value;

use super::commands::{Job, REPORT, Runner, Target, Unit, full_name, pattern_of};
use super::found::Test;

/// What a report says of one test.
#[derive(Debug, PartialEq)]
struct Said {
    /// Its file, where the report names that, or else its class, its package or its program.
    place: String,
    names: Vec<String>,
    /// Its arguments, where the report has them apart from its name.
    case: Option<String>,
    outcome: Outcome,
    took: Option<u64>,
    message: Option<String>,
}

/// As much of a message as anyone reads.
const LONGEST: usize = 6000;

/// What became of the tests that were asked for, as far as the reports of a job say. What else ran is left out, as some
/// runners take more than they were told to, and others count what they left out as skipped.
pub fn read(job: &Job, asked: &[Tests]) -> Vec<Tested> {
    let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let said = match job.runner {
        Runner::Vitest | Runner::Jest => json(job).map(|report| scripts(&report)),
        Runner::Playwright => json(job).map(|report| pages(&report)),
        Runner::Node | Runner::Bun | Runner::Pytest => report(job).map(|text| cases(&text, job.runner)),
        Runner::Dotnet => Some(dotnet(&job.reports)),
        Runner::Cargo => report(job).map(|text| cargo(&plain(&text))),
        Runner::Go => report(job).map(|text| go(&plain(&text))),
    };
    let tested = said.unwrap_or_default().into_iter().filter_map(|said| {
        let (path, names, case) = place(job, &said)?;
        let file = path.file_name()?.to_str()?;
        let line = said.message.as_deref().and_then(|message| line_in(message, file));
        let Said { outcome, took, message, .. } = said;
        let message = message.filter(|message| !message.trim().is_empty());
        Some(Tested { path, names, case, outcome, took, message: message.map(shortened), line, at })
    });
    let mut tested: Vec<Tested> =
        tested.filter(|test| asked.iter().any(|tests| tests.hear_of(&test.path, &test.names))).collect();
    // One that has others in it, as Go's have, says no more than those do.
    let has_cases: Vec<_> =
        tested.iter().filter(|it| it.case.is_some()).map(|it| (it.path.clone(), it.names.clone())).collect();
    tested.retain(|it| {
        it.case.is_some() || it.message.is_some() || !has_cases.contains(&(it.path.clone(), it.names.clone()))
    });
    tested
}

fn report(job: &Job) -> Option<String> {
    let bytes = std::fs::read(job.reports.join(REPORT)).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn json(job: &Job) -> Option<Value> {
    serde_json::from_str(&report(job)?).ok()
}

/// A text without the codes that color it in a terminal.
fn plain(text: &str) -> String {
    static CODES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\x1b(?:\[[0-9;?]*[A-Za-z]|\(.)").expect("a valid pattern"));
    CODES.replace_all(text, "").replace('\r', "")
}

fn shortened(message: String) -> String {
    match message.char_indices().nth(LONGEST) {
        Some((at, _)) => format!("{}…", &message[..at]),
        None => message,
    }
}

/// The first line of a file that a message is about, in any of the ways languages write such a place.
fn line_in(message: &str, file: &str) -> Option<u32> {
    let place = format!(r#"{}(?::line |", line |[:(])(\d+)"#, regex::escape(file));
    Regex::new(&place).ok()?.captures(message)?[1].parse().ok()
}

/// Where a test is that a report names: its file, its names there, and which of several cases it is.
fn place(job: &Job, said: &Said) -> Option<(PathBuf, Vec<String>, Option<String>)> {
    let of = |path: &Path, test: &Test, case| (path.to_owned(), test.names.clone(), case);
    let tests = || job.files.iter().flat_map(|(path, tests)| tests.iter().map(move |test| (path, test)));
    let tests = || tests().filter(|(_, test)| !test.is_group);
    match job.runner {
        Runner::Dotnet => {
            let name = format!("{}.{}", said.place, said.names.concat());
            let found = tests().find(|(_, test)| full_name(test) == name);
            let known = found.map(|(path, test)| of(path, test, said.case.clone()));
            // It is from a class that this one is made of.
            known
                .or_else(|| Some((job.place.clone(), vec![said.place.clone(), said.names.concat()], said.case.clone())))
        }
        Runner::Cargo => {
            let same = |a: &str, b: &str| a.replace('-', "_") == b.replace('-', "_");
            let is_it = |path: &Path, test: &Test| {
                let Some(unit) = Unit::of(path) else { return false };
                let is_programs = match &unit.target {
                    Target::Program(name) | Target::Test(name) | Target::Example(name) => same(name, &said.place),
                    Target::Library => same(&unit.package, &said.place),
                    Target::Either => true,
                };
                is_programs && unit.module.iter().chain(&test.names).eq(&said.names)
            };
            let found = tests().filter(|(_, test)| said.names.ends_with(&test.names));
            let found = found.collect::<Vec<_>>().into_iter().find(|(path, test)| is_it(path, test));
            // It is what a macro wrote.
            found.map(|(path, test)| of(path, test, None)).or_else(|| {
                let names = [std::slice::from_ref(&said.place), &said.names].concat();
                Some((job.cwd.join("Cargo.toml"), names, None))
            })
        }
        Runner::Go => {
            let is_there = |path: &Path| {
                let folder = path.parent().and_then(|folder| folder.strip_prefix(&job.cwd).ok());
                folder.is_some_and(|folder| folder.as_os_str().is_empty() || Path::new(&said.place).ends_with(folder))
            };
            let Some((own, within)) = said.names.split_first() else {
                // The package does not compile, and what is wrong names a file.
                let words = said.message.as_deref().unwrap_or_default();
                let mut files: Vec<&PathBuf> = job.files.keys().filter(|path| is_there(path)).collect();
                files
                    .sort_by_key(|path| !path.file_name().is_some_and(|name| words.contains(&*name.to_string_lossy())));
                return Some(((*files.first()?).clone(), Vec::new(), None));
            };
            let mut found = tests().filter(|(path, test)| test.names[0] == *own && is_there(path));
            // Of folders whose names end alike the longest is meant.
            let (path, test) = found.by_ref().max_by_key(|(path, _)| path.components().count())?;
            Some(of(path, test, (!within.is_empty()).then(|| within.join("/"))))
        }
        _ => {
            let path = job.cwd.join(&said.place);
            let whole = path.canonicalize().unwrap_or(path);
            let (path, tests) = job.files.iter().find(|(path, _)| path.canonicalize().is_ok_and(|it| it == whole))?;
            if said.names.is_empty() {
                return Some((path.clone(), Vec::new(), None));
            }
            let is_it = |test: &&Test| {
                let titles = || test.names.iter().zip(&said.names);
                let is_same = titles().all(|(written, name)| written == name);
                !test.is_group && test.names.len() == said.names.len() && (is_same || titles().all(|(a, b)| fits(a, b)))
            };
            let Some(test) = tests.iter().find(is_it) else {
                // Nobody wrote it down as it is, such as one that a loop makes.
                return Some((path.clone(), said.names.clone(), said.case.clone()));
            };
            let title = said.names.last().filter(|title| test.names.last() != Some(*title));
            Some(of(path, test, said.case.clone().or(title.cloned())))
        }
    }
}

/// Whether a title may be what became of one with something put into it.
fn fits(written: &str, title: &str) -> bool {
    Regex::new(&format!("(?s)^{}$", pattern_of(written))).is_ok_and(|pattern| pattern.is_match(title))
}

/// What Vitest and Jest say, which is the same.
fn scripts(report: &Value) -> Vec<Said> {
    let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
    let files = list(&report["testResults"]).into_iter().flat_map(|file| {
        let place = file["name"].as_str().unwrap_or_default().to_owned();
        let tests = list(&file["assertionResults"]);
        let is_broken = tests.is_empty() && file["status"] == "failed";
        let broken = is_broken.then(|| {
            let message = Some(without_library(&plain(file["message"].as_str().unwrap_or_default())).trim().to_owned());
            Said { place: place.clone(), names: Vec::new(), case: None, outcome: Outcome::Failed, took: None, message }
        });
        let tests = tests.into_iter().filter_map(move |test| {
            let groups =
                list(&test["ancestorTitles"]).into_iter().filter_map(|title| title.as_str().map(str::to_owned));
            let messages = list(&test["failureMessages"]);
            let messages: Vec<String> =
                messages.iter().filter_map(Value::as_str).map(|message| without_library(&plain(message))).collect();
            Some(Said {
                place: place.clone(),
                names: groups.chain([test["title"].as_str()?.to_owned()]).collect(),
                case: None,
                outcome: match test["status"].as_str()? {
                    "passed" => Outcome::Passed,
                    "failed" => Outcome::Failed,
                    _ => Outcome::Skipped,
                },
                took: test["duration"].as_f64().map(|took| took.round() as u64),
                message: Some(messages.join("\n\n")),
            })
        });
        tests.chain(broken)
    });
    files.collect()
}

/// A JavaScript error without the places in its stack that are the test runner's.
fn without_library(message: &str) -> String {
    let is_library = |line: &&str| {
        let place = line.trim_start();
        place.starts_with("at ") && ["node_modules", "node:", "(<anonymous>)"].iter().any(|it| place.contains(it))
    };
    message.lines().filter(|line| !is_library(line)).collect::<Vec<_>>().join("\n")
}

/// What Playwright says: files, with groups in them, and in those tests that ran once for each browser.
fn pages(report: &Value) -> Vec<Said> {
    fn go_through(suite: &Value, within: &[String], root: &Path, said: &mut Vec<Said>) {
        for spec in suite["specs"].as_array().into_iter().flatten() {
            let title = spec["title"].as_str().unwrap_or_default().to_owned();
            let tests = spec["tests"].as_array().map(Vec::as_slice).unwrap_or_default();
            for test in tests {
                let last = test["results"].as_array().and_then(|results| results.last()).unwrap_or(&Value::Null);
                let errors = last["errors"].as_array().into_iter().flatten().filter_map(|error| {
                    let stack = error["stack"].as_str().or(error["message"].as_str())?;
                    Some(without_library(&plain(stack)))
                });
                said.push(Said {
                    place: root.join(spec["file"].as_str().unwrap_or_default()).to_string_lossy().into_owned(),
                    names: within.iter().cloned().chain([title.clone()]).collect(),
                    case: test["projectName"].as_str().filter(|_| tests.len() > 1).map(str::to_owned),
                    outcome: match test["status"].as_str() {
                        Some("expected" | "flaky") => Outcome::Passed,
                        Some("skipped") => Outcome::Skipped,
                        _ => Outcome::Failed,
                    },
                    took: last["duration"].as_u64(),
                    message: Some(errors.collect::<Vec<_>>().join("\n\n")),
                });
            }
        }
        for inner in suite["suites"].as_array().into_iter().flatten() {
            let title = inner["title"].as_str().unwrap_or_default().to_owned();
            go_through(inner, &[within, &[title]].concat(), root, said);
        }
    }
    let root = PathBuf::from(report["config"]["rootDir"].as_str().unwrap_or_default());
    let mut said = Vec::new();
    for file in report["suites"].as_array().into_iter().flatten() {
        go_through(file, &[], &root, &mut said);
    }
    said
}

fn attribute(node: Node, name: &str) -> String {
    node.attribute(name).unwrap_or_default().to_owned()
}

/// What pytest, Node and Bun say in the way of JUnit, each with ways of its own.
fn cases(report: &str, runner: Runner) -> Vec<Said> {
    let Ok(document) = Document::parse(report) else { return Vec::new() };
    let tests = document.descendants().filter(|node| node.has_tag_name("testcase"));
    let said = tests.map(|test| {
        let (name, class) = (attribute(test, "name"), attribute(test, "classname"));
        let place = attribute(test, "file");
        let (names, case) = match runner {
            Runner::Pytest => {
                // Its class comes after the module that its file is.
                let module = place.trim_end_matches(".py").replace('/', ".");
                let is_broken = class.is_empty() && name == module;
                let classes = class.strip_prefix(&module).unwrap_or_default();
                let classes = classes.split('.').filter(|class| !class.is_empty()).map(str::to_owned);
                let (name, case) = match name.split_once('[') {
                    Some((name, case)) => (name.to_owned(), Some(case.trim_end_matches(']').to_owned())),
                    None => (name, None),
                };
                (if is_broken { Vec::new() } else { classes.chain([name]).collect() }, case)
            }
            _ => {
                // The groups are around it, and Bun has the file among them.
                let around = test.ancestors().filter(|node| node.has_tag_name("testsuite"));
                let mut groups: Vec<String> = around.map(|group| attribute(group, "name")).collect();
                groups.reverse();
                (groups.into_iter().filter(|group| *group != place).chain([name]).collect(), None)
            }
        };
        let child = |names: [&str; 2]| test.children().find(|node| names.iter().any(|name| node.has_tag_name(*name)));
        let failure = child(["failure", "error"]);
        let words = failure.map(|failure| {
            let (short, long) = (attribute(failure, "message"), failure.text().unwrap_or_default().trim());
            let long = if runner == Runner::Node { cause(&plain(long)) } else { plain(long) };
            // Pytest shows the lines of the test with what is wrong among them, which says it all.
            if long.is_empty() || runner != Runner::Pytest && !long.contains(&short) {
                format!("{short}\n{long}")
            } else {
                long
            }
        });
        let took = test.attribute("time").and_then(|time| time.parse::<f64>().ok());
        Said {
            place,
            names,
            case,
            outcome: match failure {
                Some(_) => Outcome::Failed,
                None if child(["skipped", "todo"]).is_some() => Outcome::Skipped,
                None => Outcome::Passed,
            },
            took: took.map(|seconds| (seconds * 1000.0).round() as u64),
            message: words.map(|words| without_library(words.trim())),
        }
    });
    said.collect()
}

/// What Node says is wrong with a test, without the error it puts around that, and what else it knows of both.
fn cause(written: &str) -> String {
    let own = written.split_once("cause: ").map_or(written, |(_, cause)| cause);
    let mut lines = Vec::new();
    for line in own.lines() {
        lines.push(line.trim_end_matches(" {").trim_start_matches("    "));
        // Its fields follow, which say the same.
        if line.ends_with(" {") {
            break;
        }
    }
    lines.join("\n")
}

/// What .NET says, in a file for each project.
fn dotnet(folder: &Path) -> Vec<Said> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    let reports = files.filter(|path| path.extension().is_some_and(|ending| ending == "trx"));
    reports.filter_map(|path| std::fs::read_to_string(path).ok()).flat_map(|report| results(&report)).collect()
}

fn results(report: &str) -> Vec<Said> {
    let Ok(document) = Document::parse(report.trim_start_matches('\u{feff}')) else { return Vec::new() };
    let named = |node: Node, name: &str| node.tag_name().name() == name;
    let within = |node: Node, name: &str| {
        node.descendants().find(|it| named(*it, name)).and_then(|it| it.text()).unwrap_or_default().to_owned()
    };
    // A result names its test, whose class and method are elsewhere.
    let methods: Vec<(String, String, String)> = document
        .descendants()
        .filter(|node| named(*node, "UnitTest"))
        .filter_map(|test| {
            let method = test.children().find(|node| named(*node, "TestMethod"))?;
            Some((attribute(test, "id"), attribute(method, "className"), attribute(method, "name")))
        })
        .collect();
    let results = document.descendants().filter(|node| named(*node, "UnitTestResult"));
    let said = results.filter_map(|result| {
        let id = attribute(result, "testId");
        let (_, class, method) = methods.iter().find(|(test, ..)| *test == id)?;
        let method = method.split('(').next().unwrap_or(method).to_owned();
        let title = attribute(result, "testName");
        let case = title.find('(').map(|at| title[at..].trim_start_matches('(').trim_end_matches(')').to_owned());
        let outcome = match attribute(result, "outcome").as_str() {
            "Passed" => Outcome::Passed,
            "NotExecuted" | "Inconclusive" => Outcome::Skipped,
            _ => Outcome::Failed,
        };
        let is_own = |line: &&str| {
            !["at System.", "at Xunit.", "at InvokeStub_"].iter().any(|other| line.trim_start().starts_with(other))
        };
        let stack = within(result, "StackTrace").lines().filter(is_own).collect::<Vec<_>>().join("\n");
        let message = format!("{}\n{stack}", within(result, "Message"));
        Some(Said {
            // An assembly's name may be behind the class's.
            place: class.split(',').next().unwrap_or(class).to_owned(),
            names: vec![method],
            case,
            outcome,
            took: milliseconds(&attribute(result, "duration")),
            message: (outcome == Outcome::Failed).then(|| message.trim().to_owned()),
        })
    });
    said.collect()
}

/// How long `00:00:01.0230000` is.
fn milliseconds(written: &str) -> Option<u64> {
    let mut seconds = 0.0;
    for part in written.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    Some((seconds * 1000.0).round() as u64)
}

/// What Cargo and Rust's own runner write: which program runs, a line for each test, and what those that failed said.
fn cargo(text: &str) -> Vec<Said> {
    static RUNNING: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*Running .*\((.*)\)$").expect("a valid pattern"));
    static TEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)").expect("a valid pattern")
    });
    let (mut said, mut place) = (Vec::<Said>::new(), String::new());
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(running) = RUNNING.captures(line) {
            let program = Path::new(&running[1]).file_name().unwrap_or_default().to_string_lossy().into_owned();
            place = program.rsplit_once('-').map_or(program.clone(), |(name, _)| name.to_owned());
        } else if line.trim_start().starts_with("Doc-tests ") {
            // The examples in the documentation have no place among the tests.
            place.clear();
        } else if let Some(test) = TEST.captures(line).filter(|_| !place.is_empty()) {
            said.push(Said {
                place: place.clone(),
                names: test[1].split("::").map(str::to_owned).collect(),
                case: None,
                outcome: match &test[2] {
                    "ok" => Outcome::Passed,
                    "ignored" => Outcome::Skipped,
                    _ => Outcome::Failed,
                },
                took: None,
                message: None,
            });
        } else if let Some(name) = line.strip_prefix("---- ").and_then(|line| line.strip_suffix(" stdout ----")) {
            let mut words = Vec::new();
            while let Some(line) = lines.next_if(|line| !line.starts_with("---- ") && *line != "failures:") {
                words.extend((!line.starts_with("note: run with `RUST_BACKTRACE=1`")).then_some(line));
            }
            let failed = said.iter_mut().rev().find(|it| it.place == place && it.names.join("::") == name);
            if let Some(failed) = failed {
                failed.message = Some(words.join("\n").trim().to_owned());
            }
        }
    }
    said
}

/// What `go test -v` writes: for each package its tests, each after what it said, and then the package's own name.
fn go(text: &str) -> Vec<Said> {
    static TEST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^\s*--- (PASS|FAIL|SKIP): (\S+) \((\d+\.\d+)s\)").expect("a valid pattern"));
    static PACKAGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:ok|FAIL|---)\s+(\S+)\s+(?:\d|\(cached\))").expect("a valid pattern"));
    static BROKEN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^FAIL\s+(\S+) \[(?:build|setup) failed\]").expect("a valid pattern"));
    // What the compiler says of each package comes before anything runs, under a line with its name.
    let mut compiler: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in text.lines().take_while(|line| !line.starts_with("===")) {
        match (line.strip_prefix("# "), compiler.last_mut()) {
            (Some(package), _) => compiler.push((package.split(' ').next().unwrap_or(package), Vec::new())),
            (None, Some((_, words))) if !line.starts_with("FAIL") => words.push(line),
            _ => {}
        }
    }
    let (mut said, mut of_package) = (Vec::<Said>::new(), 0);
    // What each test says comes under a line with its name while it runs.
    let (mut words, mut running): (Vec<(String, String)>, String) = (Vec::new(), String::new());
    for line in text.lines() {
        let starts = ["=== RUN   ", "=== CONT  ", "=== NAME  "].iter().find_map(|mark| line.strip_prefix(mark));
        if let Some(name) = starts {
            name.trim().clone_into(&mut running);
        } else if let Some(test) = TEST.captures(line) {
            test[2].clone_into(&mut running);
            said.push(Said {
                place: String::new(),
                names: test[2].split('/').map(str::to_owned).collect(),
                case: None,
                outcome: match &test[1] {
                    "PASS" => Outcome::Passed,
                    "SKIP" => Outcome::Skipped,
                    _ => Outcome::Failed,
                },
                took: test[3].parse::<f64>().ok().map(|seconds| (seconds * 1000.0).round() as u64),
                message: None,
            });
        } else if let Some(package) = BROKEN.captures(line) {
            let words =
                compiler.iter().filter(|(of, _)| *of == &package[1]).flat_map(|(_, words)| words.iter().copied());
            let (place, message) = (package[1].to_owned(), Some(words.collect::<Vec<_>>().join("\n")));
            said.push(Said { place, names: Vec::new(), case: None, outcome: Outcome::Failed, took: None, message });
            of_package = said.len();
        } else if let Some(package) = PACKAGE.captures(line) {
            for test in &mut said[of_package..] {
                let name = test.names.join("/");
                let own = words.iter().filter(|(of, _)| *of == name).map(|(_, words)| words.trim());
                let own = own.collect::<Vec<_>>().join("\n");
                test.message = (test.outcome == Outcome::Failed && !own.is_empty()).then_some(own);
                package[1].clone_into(&mut test.place);
            }
            (of_package, words, running) = (said.len(), Vec::new(), String::new());
        } else if !running.is_empty() && !line.starts_with("===") && !["FAIL", "PASS"].contains(&line) {
            words.push((running.clone(), line.to_owned()));
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// What was said of each test: `name > name [case] outcome`.
    fn words(said: &[Said]) -> Vec<String> {
        let one = |it: &Said| {
            let case = it.case.as_ref().map(|case| format!(" [{case}]")).unwrap_or_default();
            format!("{} | {}{case} {:?}", it.place, it.names.join(" > "), it.outcome)
        };
        said.iter().map(one).collect()
    }

    #[test]
    fn vitest_and_jest() {
        let failure = "AssertionError: expected 44 to be 45\n    at /web/src/cart.test.ts:18:28\n    \
                       at file:///web/node_modules/vitest/dist/run.js:1695:35\n    at new Promise (<anonymous>)";
        let report = json!({ "testResults": [{ "name": "/web/src/cart.test.ts", "assertionResults": [
            { "ancestorTitles": ["Cart", "with items"], "status": "failed", "title": "adds", "duration": 2.6,
              "failureMessages": [failure] },
            { "ancestorTitles": [], "status": "pending", "title": "later", "failureMessages": [] },
        ] }, { "name": "/web/bad.test.ts", "status": "failed", "assertionResults": [], "message": "no module" }] });
        let said = scripts(&report);
        let expected = [
            "/web/src/cart.test.ts | Cart > with items > adds Failed",
            "/web/src/cart.test.ts | later Skipped",
            "/web/bad.test.ts |  Failed",
        ];
        assert_eq!(words(&said), expected);
        let message = said[0].message.as_deref().unwrap();
        assert_eq!(message, "AssertionError: expected 44 to be 45\n    at /web/src/cart.test.ts:18:28");
        assert_eq!((said[0].took, line_in(message, "cart.test.ts")), (Some(3), Some(18)));
    }

    #[test]
    fn playwright_runs_a_test_in_each_browser() {
        let ran = |browser: &str, status: &str, errors: Value| json!({ "projectName": browser, "status": status, "results": [{ "duration": 5, "errors": errors }] });
        let error = json!([{ "stack": "Error: \u{1b}[2mno\u{1b}[22m\n    at /web/e2e/page.spec.js:5:15" }]);
        let tests = [ran("one", "expected", json!([])), ran("two", "unexpected", error)];
        let spec = json!({ "title": "opens", "file": "page.spec.js", "tests": tests });
        let group = json!({ "title": "page", "specs": [spec] });
        let report = json!({ "config": { "rootDir": "/web/e2e" },
            "suites": [{ "title": "page.spec.js", "specs": [], "suites": [group] }] });
        let said = pages(&report);
        let place = "/web/e2e/page.spec.js";
        assert_eq!(
            words(&said),
            [format!("{place} | page > opens [one] Passed"), format!("{place} | page > opens [two] Failed")]
        );
        assert_eq!(said[1].message.as_deref(), Some("Error: no\n    at /web/e2e/page.spec.js:5:15"));
    }

    #[test]
    fn pytest_and_node_write_junit_each_in_its_way() {
        let report = r#"<?xml version="1.0" encoding="utf-8"?><testsuites><testsuite name="pytest">
            <testcase classname="tests.test_cart" name="test_costs[250-3]" file="tests/test_cart.py" time="0.002">
              <failure message="assert 2.5 == 3">&gt; assert x
                tests/test_cart.py:14: AssertionError</failure></testcase>
            <testcase classname="tests.test_cart.TestTotals" name="test_taxes" file="tests/test_cart.py" time="0.0">
              <skipped type="pytest.skip" message="later">later</skipped></testcase>
            <testcase classname="" name="tests.test_bad" file="tests/test_bad.py" time="0.0">
              <error message="collection failure">No module named 'nowhere'</error></testcase></testsuite></testsuites>"#;
        let said = cases(report, Runner::Pytest);
        let file = "tests/test_cart.py";
        let expected = [
            format!("{file} | test_costs [250-3] Failed"),
            format!("{file} | TestTotals > test_taxes Skipped"),
            "tests/test_bad.py |  Failed".to_owned(),
        ];
        assert_eq!(words(&said), expected);
        assert_eq!(line_in(said[0].message.as_deref().unwrap(), "test_cart.py"), Some(14));
        let report = r#"<testsuites><testsuite name="Cart"><testcase name="adds" file="/a.mjs"/><testsuite name="inner">
            <testcase name="breaks" file="/a.mjs"><failure message="2 == 3">
Error [ERR_TEST_FAILURE]: 2 == 3
    at Array.map (&lt;anonymous>) {
  code: 'ERR_TEST_FAILURE',
  cause: AssertionError [ERR_ASSERTION]: 2 == 3
      at TestContext.&lt;anonymous> (file:///a.mjs:8:14)
      at Test.run (node:internal/test_runner/test:1432:25)
      at Array.map (&lt;anonymous>) {
    generatedMessage: true
  }
}</failure></testcase></testsuite></testsuite></testsuites>"#;
        let said = cases(report, Runner::Node);
        assert_eq!(words(&said), ["/a.mjs | Cart > adds Passed", "/a.mjs | Cart > inner > breaks Failed"]);
        let message = "AssertionError [ERR_ASSERTION]: 2 == 3\n  at TestContext.<anonymous> (file:///a.mjs:8:14)";
        assert_eq!(said[1].message.as_deref(), Some(message));
    }

    #[test]
    fn dotnet_has_the_method_apart_from_the_result() {
        let report = r#"<TestRun xmlns="http://microsoft.com/schemas/VisualStudio/TeamTest/2010"><Results>
            <UnitTestResult testId="1" testName="Shop.CartTests.Costs(price: 3)" duration="00:00:01.0230000" outcome="Failed">
              <Output><ErrorInfo><Message>Values differ</Message><StackTrace>   at Shop.CartTests.Costs() in /a/CartTests.cs:line 18
   at System.Reflection.Invoke()</StackTrace></ErrorInfo></Output></UnitTestResult>
            <UnitTestResult testId="2" testName="Is_free" duration="00:00:00.0000100" outcome="NotExecuted"/></Results>
            <TestDefinitions><UnitTest id="1"><TestMethod className="Shop.CartTests" name="Costs"/></UnitTest>
            <UnitTest id="2"><TestMethod className="Shop.CartTests+Empty, Shop" name="Is_free"/></UnitTest></TestDefinitions>
            </TestRun>"#;
        let said = results(&format!("\u{feff}{report}"));
        let expected = ["Shop.CartTests | Costs [price: 3] Failed", "Shop.CartTests+Empty | Is_free Skipped"];
        assert_eq!(words(&said), expected);
        assert_eq!(
            said[0].message.as_deref(),
            Some("Values differ\n   at Shop.CartTests.Costs() in /a/CartTests.cs:line 18")
        );
        assert_eq!(
            (said[0].took, line_in(said[0].message.as_deref().unwrap(), "CartTests.cs")),
            (Some(1023), Some(18))
        );
    }

    #[test]
    fn cargo_and_go_are_read_as_they_are_written() {
        let text = "     Running unittests src/lib.rs (target/debug/deps/rusty_shop-162b)\n\nrunning 3 tests\n\
                    test cart::tests::waits ... \u{1b}[33mignored, later\u{1b}(B\u{1b}[m\n\
                    test tests::panics - should panic ... ok\ntest cart::tests::breaks ... FAILED\n\nfailures:\n\n\
                    ---- cart::tests::breaks stdout ----\nhello\n\nthread 'x' (1) panicked at src/cart.rs:6:9:\nno\n\n\n\
                    failures:\n    cart::tests::breaks\n\n   Doc-tests rusty_shop\n\ntest src/lib.rs - add (line 4) ... ok\n";
        let said = cargo(&plain(text));
        let expected = [
            "rusty_shop | cart > tests > waits Skipped",
            "rusty_shop | tests > panics Passed",
            "rusty_shop | cart > tests > breaks Failed",
        ];
        assert_eq!(words(&said), expected);
        assert_eq!(said[2].message.as_deref(), Some("hello\n\nthread 'x' (1) panicked at src/cart.rs:6:9:\nno"));
        let text = "# example.com/shop/bad [example.com/shop/bad.test]\nbad/bad_test.go:5:30: undefined: nothing\n\
                    FAIL\texample.com/shop/bad [build failed]\n=== RUN   TestTotal\n=== RUN   TestTotal/a_mug\n    cart_test.go:12: want 3\n\
                    --- FAIL: TestTotal (0.10s)\n    --- FAIL: TestTotal/a_mug (0.00s)\n=== RUN   TestLater\n    \
                    cart_test.go:18: later\n--- SKIP: TestLater (0.00s)\nFAIL\nFAIL\texample.com/shop/cart\t0.303s\nFAIL\n";
        let said = go(text);
        assert_eq!(words(&said[..1]), ["example.com/shop/bad |  Failed"]);
        assert_eq!(said[0].message.as_deref(), Some("bad/bad_test.go:5:30: undefined: nothing"));
        let said = &said[1..];
        let expected = ["TestTotal Failed", "TestTotal > a_mug Failed", "TestLater Skipped"];
        assert_eq!(words(said), expected.map(|test| format!("example.com/shop/cart | {test}")));
        assert_eq!((said[0].took, said[0].message.as_deref()), (Some(100), None));
        assert_eq!(said[1].message.as_deref(), Some("cart_test.go:12: want 3"));
    }
}
