//! The commands that run tests, as one would type them, and with a report of each test beside what they write.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use casterm_proto::testing::Tests;
use regex::Regex;
use serde_json::Value;

use super::found::{self, FROM, Test, takes_from};
use crate::launch::python_of;
use crate::tools::{around, holds, root_with};

/// What runs the tests of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Runner {
    Vitest,
    Jest,
    Playwright,
    Node,
    Bun,
    Pytest,
    Dotnet,
    Cargo,
    Go,
}

/// A command that runs tests.
#[derive(Debug)]
pub struct Job {
    pub runner: Runner,
    /// The folder it runs in, and that or the file in it that says what there is to run, such as a project of .NET's.
    pub cwd: PathBuf,
    pub place: PathBuf,
    /// As one would type it.
    pub typed: Vec<String>,
    /// With what has it write its report, which goes into the folder for that.
    pub command: Vec<String>,
    pub env: Vec<(&'static str, String)>,
    /// So that a stop under the debugger is about one test, and no time runs out meanwhile.
    pub debugged: Vec<String>,
    pub reports: PathBuf,
    /// The tests in the files it is about, by which its report is understood.
    pub files: BTreeMap<PathBuf, Vec<Test>>,
}

/// The name of a report in its job's folder. Where a runner writes none, this is all it wrote.
pub const REPORT: &str = "report";

impl Job {
    /// Whether what it writes is its report.
    pub fn is_heard(&self) -> bool {
        matches!(self.runner, Runner::Cargo | Runner::Go)
    }
}

/// What of a job's files is to run.
struct Wanted<'a> {
    /// Whether that is every test the runner knows of.
    everything: bool,
    files: Vec<&'a Path>,
    /// Some tests and groups in them, or none for all there are.
    chosen: Vec<(&'a Path, &'a Test)>,
}

/// What runs some tests of a project, and where their reports go in a folder.
pub fn jobs(root: &Path, asked: &[Tests], reports: &Path) -> Result<Vec<Job>> {
    let mut files = BTreeMap::new();
    for Tests { path, .. } in asked {
        if path.is_dir() {
            files.extend(found::all(path));
        } else if !files.contains_key(path) {
            let text = std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
            files.insert(path.clone(), found::find(path, &text));
        }
    }
    files.retain(|_, tests| !tests.is_empty());
    ensure!(!files.is_empty(), "no tests were found there");

    let mut groups: BTreeMap<(Runner, PathBuf), BTreeMap<PathBuf, Vec<Test>>> = BTreeMap::new();
    for (path, tests) in files {
        groups.entry(runner_of(&path, root)?).or_default().insert(path, tests);
    }
    let is_all = asked.iter().any(|tests| tests.names.is_empty() && root.starts_with(&tests.path));
    if let Some(solution) = holds(root, "*.sln").or_else(|| holds(root, "*.slnx")).filter(|_| is_all) {
        together(&mut groups, solution);
    }
    let jobs = groups.into_iter().enumerate().map(|(index, ((runner, place), files))| {
        let cwd = if place.is_file() { place.parent().unwrap_or(root).to_owned() } else { place.clone() };
        let everything = asked.iter().any(|tests| tests.names.is_empty() && cwd.starts_with(&tests.path));
        let written = |tests: &Tests| files.get(&tests.path)?.iter().find(|test| test.names == tests.names);
        // A name that is not in the text is one that comes about as the file runs, or is gone, which that shows.
        let is_whole =
            |tests: &Tests| written(tests).is_none() && files.keys().any(|path| path.starts_with(&tests.path));
        let chosen = asked.iter().filter_map(|tests| Some((tests.path.as_path(), written(tests)?)));
        let chosen: Vec<_> = if asked.iter().any(is_whole) { Vec::new() } else { chosen.collect() };
        let wanted = Wanted { everything, files: files.keys().map(PathBuf::as_path).collect(), chosen };
        let reports = reports.join(index.to_string());
        let command = Command { runner, cwd: &cwd, place: &place, wanted: &wanted };
        let (typed, full, debugged) = (command.typed(), command.reporting(&reports)?, command.debugged());
        let env = match runner {
            Runner::Playwright => vec![("PLAYWRIGHT_JSON_OUTPUT_NAME", text(&reports.join(REPORT)))],
            // It would leave its colors out, as nobody but the report seems to read it.
            Runner::Cargo => vec![("CARGO_TERM_COLOR", "always".to_owned())],
            _ => Vec::new(),
        };
        drop(wanted);
        Ok(Job { runner, cwd, place, typed, command: full, env, debugged, reports, files })
    });
    jobs.collect()
}

/// Has one command of .NET's run the projects of a solution, which it builds and runs side by side.
fn together(groups: &mut BTreeMap<(Runner, PathBuf), BTreeMap<PathBuf, Vec<Test>>>, solution: PathBuf) {
    let projects: Vec<_> = groups.keys().filter(|(runner, _)| *runner == Runner::Dotnet).cloned().collect();
    if projects.len() > 1 {
        let files = projects.iter().filter_map(|project| groups.remove(project)).flatten().collect();
        groups.insert((Runner::Dotnet, solution), files);
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// What runs the tests of a file, and in which folder or by which file in it.
fn runner_of(path: &Path, root: &Path) -> Result<(Runner, PathBuf)> {
    let folder = |markers: &[&str], what: &str| {
        let markers: Vec<String> = markers.iter().map(|it| (*it).to_owned()).collect();
        root_with(path, &markers).with_context(|| format!("{} is in no {what}", path.display()))
    };
    match path.extension().and_then(|ending| ending.to_str()) {
        Some("cs") => {
            let project = around(path).find_map(|folder| holds(folder, "*.csproj"));
            Ok((Runner::Dotnet, project.with_context(|| format!("{} is in no project of .NET's", path.display()))?))
        }
        Some("rs") => Ok((Runner::Cargo, folder(&["Cargo.lock", "Cargo.toml"], "package of Cargo's")?)),
        Some("go") => Ok((Runner::Go, folder(&["go.mod"], "module of Go's")?)),
        Some("py") => {
            let settings = "pytest.ini|pyproject.toml|tox.ini|setup.cfg";
            Ok((Runner::Pytest, folder(&[settings], "").unwrap_or_else(|_| root.to_owned())))
        }
        _ => script_runner(path),
    }
}

/// A script says itself what it is for, or else its package does.
fn script_runner(path: &Path) -> Result<(Runner, PathBuf)> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let packages: Vec<(PathBuf, Value)> = around(path)
        .skip(1)
        .filter_map(|folder| {
            let package = std::fs::read_to_string(folder.join("package.json")).ok()?;
            Some((folder.to_owned(), serde_json::from_str(&package).ok()?))
        })
        .collect();
    let depends = |package: &Value, on: &str| {
        ["dependencies", "devDependencies"].iter().any(|kind| package[*kind].get(on).is_some())
    };
    let scripts = |package: &Value, what: &str| {
        let mut scripts = package["scripts"].as_object().into_iter().flatten();
        scripts.any(|(_, script)| script.as_str().is_some_and(|script| script.contains(what)))
    };
    let is_of = |runner: Runner, package: &Value| match runner {
        Runner::Vitest => depends(package, "vitest"),
        Runner::Jest => ["jest", "react-scripts", "jest-expo"].iter().any(|on| depends(package, on)),
        Runner::Playwright => depends(package, "@playwright/test"),
        Runner::Bun => scripts(package, "bun test"),
        Runner::Node => scripts(package, "--test"),
        _ => false,
    };
    let from = [Runner::Vitest, Runner::Jest, Runner::Playwright, Runner::Node, Runner::Bun];
    let named = FROM.iter().position(|package| takes_from(&text, package)).map(|at| from[at]);
    // The two are often beside each other, and a page's test may take what it needs from a file of its own.
    let on_pages = || around(path).find_map(pages).is_some_and(|pages| path.starts_with(pages));
    let runner = named
        .or_else(|| on_pages().then_some(Runner::Playwright))
        .or_else(|| packages.iter().find_map(|(_, package)| from.into_iter().find(|runner| is_of(*runner, package))));
    let runner = runner.with_context(|| {
        format!("it is not known what runs {}; Vitest, Jest, Playwright, Node and Bun are", path.display())
    })?;
    let configured = |folder: &Path| {
        let names: &[&str] = match runner {
            Runner::Vitest => &["vitest.config.", "vite.config.", "vitest.workspace."],
            Runner::Jest => &["jest.config."],
            Runner::Playwright => &["playwright.config."],
            _ => &[],
        };
        let mut files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name());
        files.any(|file| names.iter().any(|name| file.to_string_lossy().starts_with(name)))
    };
    let own = around(path).skip(1).find(|folder| {
        let package = packages.iter().find(|(of, _)| of == folder);
        configured(folder) || package.is_some_and(|(_, package)| is_of(runner, package))
    });
    let own = own.map(Path::to_owned).or_else(|| packages.into_iter().next().map(|(folder, _)| folder));
    Ok((runner, own.or_else(|| path.parent().map(Path::to_owned)).context("the test is in no folder")?))
}

/// The folder with Playwright's tests, as the settings in another one say.
fn pages(folder: &Path) -> Option<PathBuf> {
    let settings = ["ts", "js", "mts", "mjs", "cts", "cjs"].map(|ending| format!("playwright.config.{ending}"));
    let settings = settings.iter().find_map(|name| std::fs::read_to_string(folder.join(name)).ok())?;
    let named = Regex::new(r#"testDir:\s*["'`]([^"'`]+)["'`]"#).ok()?.captures(&settings)?[1].to_owned();
    Some(folder.join(named.trim_start_matches("./")))
}

/// Something of a script's package run by the project's own package manager.
fn through_manager(cwd: &Path, program: &str) -> Vec<String> {
    let managers: [(&str, &[&str]); 5] = [
        ("bun.lock", &["bunx"]),
        ("bun.lockb", &["bunx"]),
        ("pnpm-lock.yaml", &["pnpm", "exec"]),
        ("yarn.lock", &["yarn"]),
        ("package-lock.json", &["npx"]),
    ];
    let own = around(cwd).find_map(|folder| managers.iter().find(|(file, _)| folder.join(file).exists()));
    let words = own.map_or(&["npx"][..], |(_, words)| words);
    words.iter().chain([&program]).map(|word| (*word).to_owned()).collect()
}

/// A pattern for a title, in which what is put in as the test runs may be anything.
pub fn pattern_of(title: &str) -> String {
    // What `each` puts in, what is in braces, and what an object's row has under a name.
    let changes = Regex::new(r"\$\{[^}]*\}|%[sdifjoOp#$]|\$[\w.]+|%%").expect("a valid pattern");
    let (mut pattern, mut from) = (String::new(), 0);
    for change in changes.find_iter(title) {
        pattern.push_str(&regex::escape(&title[from..change.start()]));
        pattern.push_str(if change.as_str() == "%%" { "%" } else { ".*" });
        from = change.end();
    }
    pattern + &regex::escape(&title[from..])
}

struct Command<'a> {
    runner: Runner,
    cwd: &'a Path,
    place: &'a Path,
    wanted: &'a Wanted<'a>,
}

impl Command<'_> {
    /// The files, from the folder it runs in.
    fn files(&self) -> Vec<String> {
        if self.wanted.everything {
            return Vec::new();
        }
        self.wanted.files.iter().map(|path| self.near(path)).collect()
    }

    fn near(&self, path: &Path) -> String {
        text(path.strip_prefix(self.cwd).unwrap_or(path))
    }

    /// A pattern for the names of what was chosen, each with its groups' before it.
    fn names(&self, between: &str) -> Option<String> {
        let one = |(_, test): &(&Path, &Test)| {
            let names: Vec<String> = test.names.iter().map(|name| pattern_of(name)).collect();
            format!("^{}{}", names.join(between), if test.is_group { " " } else { "$" })
        };
        let all: Vec<String> = self.wanted.chosen.iter().map(one).collect();
        (!all.is_empty()).then(|| all.join("|"))
    }

    fn typed(&self) -> Vec<String> {
        let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
        let (files, chosen) = (self.files(), &self.wanted.chosen);
        let by_name = |between| self.names(between).into_iter().flat_map(|names| ["-t".to_owned(), names]);
        match self.runner {
            Runner::Vitest => {
                let vitest = through_manager(self.cwd, "vitest").into_iter().chain(["run".to_owned()]);
                // Newer versions have a mark between a group and what is in it.
                vitest.chain(files).chain(by_name(" (> )?")).collect()
            }
            Runner::Jest => {
                let is_apps = !self.cwd.join("node_modules/.bin/jest").exists()
                    && self.cwd.join("node_modules/.bin/react-scripts").exists();
                let mut jest = through_manager(self.cwd, if is_apps { "react-scripts" } else { "jest" });
                if is_apps {
                    jest.extend(words(&["test", "--watchAll=false"]));
                }
                if !files.is_empty() {
                    jest.push("--runTestsByPath".into());
                }
                jest.into_iter().chain(files).chain(by_name(" ")).collect()
            }
            Runner::Playwright => {
                let mut playwright = through_manager(self.cwd, "playwright");
                playwright.push("test".into());
                let at_lines = chosen.iter().map(|(path, test)| format!("{}:{}", self.near(path), test.line));
                playwright.extend(if chosen.is_empty() { files } else { at_lines.collect() });
                playwright
            }
            Runner::Node => {
                let mut node = words(&["node"]);
                node.extend(node_flags(self.cwd));
                node.push("--test".into());
                let own = chosen.iter().filter_map(|(_, test)| test.names.last());
                node.extend(own.map(|name| format!("--test-name-pattern=^{}$", pattern_of(name))));
                node.into_iter().chain(files).collect()
            }
            Runner::Bun => {
                let files = files.into_iter().map(|file| format!("./{file}"));
                words(&["bun", "test"]).into_iter().chain(files).chain(by_name(" ")).collect()
            }
            Runner::Pytest => {
                let mut pytest = if self.cwd.join("uv.lock").exists() {
                    words(&["uv", "run", "pytest"])
                } else if self.cwd.join("poetry.lock").exists() {
                    words(&["poetry", "run", "pytest"])
                } else {
                    let python = python_of(self.cwd);
                    let python = Path::new(&python).strip_prefix(self.cwd).map(text).unwrap_or(python);
                    vec![python, "-m".into(), "pytest".into()]
                };
                let nodes = chosen.iter().map(|(path, test)| format!("{}::{}", self.near(path), test.names.join("::")));
                pytest.extend(if chosen.is_empty() { files } else { nodes.collect() });
                pytest
            }
            Runner::Dotnet => {
                let mut dotnet = vec!["dotnet".into(), "test".into(), self.near(self.place)];
                if let Some(only) = self.classes().filter(|_| !self.wanted.everything) {
                    dotnet.extend(["--filter".into(), only]);
                }
                dotnet
            }
            Runner::Cargo => self.cargo(),
            Runner::Go => self.go(),
        }
    }

    /// The filter of `dotnet test` for what was chosen, or for the classes in the files.
    fn classes(&self) -> Option<String> {
        let groups = self.wanted.files.iter().filter(|_| self.wanted.chosen.is_empty()).filter_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            Some(found::find(path, &text).into_iter().filter(|test| test.names.len() == 1).collect::<Vec<_>>())
        });
        let groups: Vec<Test> = groups.flatten().collect();
        let tests = groups.iter().chain(self.wanted.chosen.iter().map(|(_, test)| *test));
        let only: Vec<String> = tests
            .map(|test| {
                let name = full_name(test);
                match test {
                    // Those of a class within it have a sign of their own.
                    Test { is_group: true, .. } => format!("FullyQualifiedName~{name}.|FullyQualifiedName~{name}+"),
                    // NUnit writes the arguments of each case behind the name.
                    Test { takes_arguments: true, .. } => format!("FullyQualifiedName~{name}"),
                    _ => format!("FullyQualifiedName={name}"),
                }
            })
            .collect();
        (!only.is_empty()).then(|| only.join("|"))
    }

    fn cargo(&self) -> Vec<String> {
        let mut cargo = vec!["cargo".to_owned(), "test".to_owned()];
        if self.wanted.everything {
            cargo.push("--workspace".into());
            return cargo;
        }
        let units: BTreeSet<Unit> = self.wanted.files.iter().filter_map(|path| Unit::of(path)).collect();
        let packages: BTreeSet<&str> = units.iter().map(|unit| unit.package.as_str()).collect();
        cargo.extend(packages.into_iter().flat_map(|package| ["-p".to_owned(), package.to_owned()]));
        let targets: BTreeSet<Vec<String>> = units.iter().map(|unit| unit.target.words()).collect();
        // Several are run by leaving out which, as the names say enough.
        if let Some(target) = targets.first().filter(|_| targets.len() == 1) {
            cargo.extend(target.iter().cloned());
        }
        let in_file = |path: &Path, names: &[String]| {
            let module = Unit::of(path).map(|unit| unit.module).unwrap_or_default();
            module.iter().chain(names).cloned().collect::<Vec<_>>().join("::")
        };
        let names: Vec<String> = if self.wanted.chosen.is_empty() {
            let files = self.wanted.files.iter().map(|path| format!("{}::", in_file(path, &[])));
            files.filter(|module| module != "::").collect()
        } else {
            let of = |(path, test): &(&Path, &Test)| in_file(path, &test.names) + if test.is_group { "::" } else { "" };
            self.wanted.chosen.iter().map(of).collect()
        };
        let has_groups = names.iter().any(|name| name.ends_with("::"));
        if !names.is_empty() {
            cargo.push("--".into());
            cargo.extend((!has_groups).then(|| "--exact".to_owned()));
            cargo.extend(names);
        }
        cargo
    }

    fn go(&self) -> Vec<String> {
        let mut go = vec!["go".to_owned(), "test".to_owned()];
        let packages: BTreeSet<String> = self
            .wanted
            .files
            .iter()
            .filter_map(|path| path.parent())
            .map(|folder| format!("./{}", self.near(folder)).trim_end_matches('/').to_owned())
            .collect();
        go.extend(if self.wanted.everything { vec!["./...".to_owned()] } else { packages.into_iter().collect() });
        let whole = || {
            let texts = self.wanted.files.iter().filter_map(|path| Some((path, std::fs::read_to_string(path).ok()?)));
            texts.flat_map(|(path, text)| found::find(path, &text)).map(|test| test.names.concat()).collect::<Vec<_>>()
        };
        let chosen: Vec<String> = self.wanted.chosen.iter().map(|(_, test)| test.names.concat()).collect();
        if !self.wanted.everything {
            let names = if chosen.is_empty() { whole() } else { chosen };
            go.extend(["-run".into(), format!("^({})$", names.join("|"))]);
        }
        go
    }

    /// The command with what has it write its report into a folder.
    fn reporting(&self, reports: &Path) -> Result<Vec<String>> {
        let report = text(&reports.join(REPORT));
        let mut command = self.typed();
        let more = match self.runner {
            Runner::Vitest => {
                vec![
                    "--reporter=default".to_owned(),
                    "--reporter=json".to_owned(),
                    format!("--outputFile.json={report}"),
                ]
            }
            Runner::Jest => vec!["--json".to_owned(), format!("--outputFile={report}")],
            Runner::Playwright => vec!["--reporter=list,json".to_owned()],
            Runner::Node => {
                let to = ["--test-reporter=spec", "--test-reporter-destination=stdout", "--test-reporter=junit"];
                let flags = to.iter().map(|flag| (*flag).to_owned());
                let flags: Vec<String> = flags.chain([format!("--test-reporter-destination={report}")]).collect();
                // It takes what comes after the files for more of them.
                let at = command.iter().position(|word| word == "--test").context("node runs no tests")? + 1;
                command.splice(at..at, flags);
                Vec::new()
            }
            Runner::Bun => vec!["--reporter=junit".to_owned(), format!("--reporter-outfile={report}")],
            Runner::Pytest => vec![format!("--junitxml={report}"), "-o".to_owned(), "junit_family=xunit1".to_owned()],
            Runner::Dotnet => {
                vec!["--logger".to_owned(), "trx".to_owned(), "--results-directory".to_owned(), text(reports)]
            }
            Runner::Cargo => {
                // It ends with the first program in which a test fails otherwise.
                let at = command.iter().position(|word| word == "--").unwrap_or(command.len());
                command.insert(at, "--no-fail-fast".into());
                if at + 1 == command.len() {
                    command.push("--".into());
                }
                vec!["--color=always".to_owned()]
            }
            Runner::Go => vec!["-v".to_owned()],
        };
        command.extend(more);
        Ok(command)
    }

    fn debugged(&self) -> Vec<String> {
        /// A day, which nobody stays at a stop for.
        const LONG: &str = "86400000";
        let more = match self.runner {
            Runner::Vitest => vec!["--no-file-parallelism".to_owned(), "--testTimeout=0".to_owned()],
            Runner::Jest => vec!["--runInBand".to_owned(), format!("--testTimeout={LONG}")],
            Runner::Playwright => vec!["--workers=1".to_owned(), "--timeout=0".to_owned()],
            _ => Vec::new(),
        };
        self.typed().into_iter().chain(more).collect()
    }
}

/// What the script of a package that runs its tests with Node tells it besides, such as how to read TypeScript.
fn node_flags(cwd: &Path) -> Vec<String> {
    let package = std::fs::read_to_string(cwd.join("package.json")).unwrap_or_default();
    let package: Value = serde_json::from_str(&package).unwrap_or_default();
    let scripts = package["scripts"].as_object().into_iter().flatten().filter_map(|(_, script)| script.as_str());
    let own = scripts.flat_map(|script| script.split("&&")).find(|script| script.contains("--test"));
    let words: Vec<&str> = own.unwrap_or_default().split_whitespace().skip_while(|word| *word != "node").collect();
    let (mut flags, mut words) = (Vec::new(), words.into_iter().skip(1));
    while let Some(word) = words.next().filter(|word| word.starts_with('-') && *word != "--test") {
        flags.push(word.to_owned());
        if matches!(word, "--import" | "--require" | "-r" | "--loader" | "--conditions" | "-C") {
            flags.extend(words.next().map(str::to_owned));
        }
    }
    flags
}

/// The name of a .NET test or class, as the test platform has it.
pub fn full_name(test: &Test) -> String {
    let (classes, method) = match test.names.split_last() {
        Some((method, classes)) if !test.is_group => (classes, Some(method)),
        _ => (&test.names[..], None),
    };
    let class = [test.space.clone(), classes.join("+")].into_iter().filter(|it| !it.is_empty());
    class.chain(method.cloned()).collect::<Vec<_>>().join(".")
}

/// What a file of Rust is a part of: a package's program or library, and its module in that.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unit {
    pub package: String,
    pub target: Target,
    pub module: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Target {
    /// The library, or a program beside it that has modules in the same folder.
    Either,
    Library,
    Program(String),
    Test(String),
    Example(String),
}

impl Target {
    fn words(&self) -> Vec<String> {
        match self {
            Self::Either => Vec::new(),
            Self::Library => vec!["--lib".into()],
            Self::Program(name) => vec!["--bin".into(), name.clone()],
            Self::Test(name) => vec!["--test".into(), name.clone()],
            Self::Example(name) => vec!["--example".into(), name.clone()],
        }
    }
}

impl Unit {
    pub fn of(file: &Path) -> Option<Self> {
        let folder = around(file).find(|folder| folder.join("Cargo.toml").is_file())?;
        let manifest = std::fs::read_to_string(folder.join("Cargo.toml")).ok()?.parse::<toml::Table>().ok()?;
        let package = manifest.get("package")?.get("name")?.as_str()?.to_owned();
        let inside = file.strip_prefix(folder).ok()?.with_extension("");
        let parts: Vec<String> = inside.iter().map(|part| part.to_string_lossy().into_owned()).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let (target, mut module) = match parts.as_slice() {
            ["tests", name, rest @ ..] => (Target::Test((*name).to_owned()), rest.to_vec()),
            ["examples", name, rest @ ..] => (Target::Example((*name).to_owned()), rest.to_vec()),
            ["src", "bin", name, rest @ ..] => (Target::Program((*name).to_owned()), rest.to_vec()),
            ["src", rest @ ..] if folder.join("src/lib.rs").is_file() && rest != ["main"] => {
                let is_only = !folder.join("src/main.rs").is_file();
                (if is_only { Target::Library } else { Target::Either }, rest.to_vec())
            }
            ["src", rest @ ..] => {
                let programs = manifest.get("bin").and_then(toml::Value::as_array);
                let named = programs.and_then(|programs| programs.first()?.get("name")?.as_str());
                (Target::Program(named.unwrap_or(&package).to_owned()), rest.to_vec())
            }
            _ => return None,
        };
        // A folder's own file has its name, and a target's is the root.
        if matches!(module.last(), Some(&("mod" | "lib" | "main"))) {
            module.pop();
        }
        Some(Self { package, target, module: module.into_iter().map(str::to_owned).collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project with these files, and the commands that run some of its tests: `path` or `path > name > name`.
    struct Project(tempfile::TempDir);

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let project = Self(tempfile::tempdir().unwrap());
            for (path, text) in [(".git/HEAD", "")].iter().chain(files) {
                let path = project.0.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            project
        }

        fn jobs(&self, asked: &[&str]) -> Result<Vec<Job>> {
            let asked = asked.iter().map(|asked| {
                let mut parts = asked.split(" > ");
                let path = self.0.path().join(parts.next().unwrap());
                Tests { path, names: parts.map(str::to_owned).collect() }
            });
            jobs(self.0.path(), &asked.collect::<Vec<_>>(), Path::new("/reports"))
        }

        /// The commands, each with its folder in the project.
        fn typed(&self, asked: &[&str]) -> Vec<String> {
            let line = |job: Job| {
                let folder = job.cwd.strip_prefix(self.0.path()).unwrap().display().to_string();
                format!("{folder}$ {}", job.typed.join(" ")).trim_start().to_owned()
            };
            self.jobs(asked).unwrap().into_iter().map(line).collect()
        }
    }

    const SCRIPT: &str = "describe('Cart (new)', () => { it('adds %i', () => {}); it('is $name', () => {}) })";

    #[test]
    fn a_script_runs_with_what_its_package_has() {
        let project = Project::new(&[
            ("pnpm-lock.yaml", ""),
            ("web/package.json", r#"{ "devDependencies": { "vitest": "5", "@playwright/test": "1" } }"#),
            ("web/playwright.config.ts", "export default { testDir: './e2e' }"),
            ("web/src/cart.test.ts", SCRIPT),
            ("web/e2e/page.spec.ts", "import { test } from './own';\ntest('opens', () => {})"),
            ("old/package.json", r#"{ "scripts": { "test": "node --import tsx --test src/*.ts" } }"#),
            ("old/src/a.test.ts", "it('a', () => {})"),
        ]);
        assert_eq!(project.typed(&["web/src/cart.test.ts"]), ["web$ pnpm exec vitest run src/cart.test.ts"]);
        assert_eq!(
            project.typed(&["web/src/cart.test.ts > Cart (new) > adds %i"]),
            [r"web$ pnpm exec vitest run src/cart.test.ts -t ^Cart \(new\) (> )?adds .*$"]
        );
        assert_eq!(
            project.typed(&["web/src/cart.test.ts > Cart (new)"]),
            [r"web$ pnpm exec vitest run src/cart.test.ts -t ^Cart \(new\) "]
        );
        assert_eq!(
            project.typed(&["web/e2e/page.spec.ts > opens"]),
            ["web$ pnpm exec playwright test e2e/page.spec.ts:2"]
        );
        assert_eq!(
            project.typed(&["old/src/a.test.ts > a"]),
            ["old$ node --import tsx --test --test-name-pattern=^a$ src/a.test.ts"]
        );
        let all = ["web$ pnpm exec vitest run", "web$ pnpm exec playwright test", "old$ node --import tsx --test"];
        assert_eq!(project.typed(&[""]), all);
        let node = &project.jobs(&["old"]).unwrap()[0].command;
        assert_eq!(node.last().unwrap(), "--test-reporter-destination=/reports/0/report");
        let made_in_a_loop = project.typed(&["web/src/cart.test.ts > Cart (new) > is 3"]);
        assert_eq!(made_in_a_loop, ["web$ pnpm exec vitest run src/cart.test.ts"]);
        assert!(project.jobs(&["web/package.json"]).is_err());
    }

    #[test]
    fn dotnet_takes_names_with_their_namespace_and_a_solution_all_at_once() {
        let test = |class: &str| {
            let inner = "class In { [Theory] void X(int a) {} }";
            format!("namespace Shop;\nclass {class} {{ [Fact] void Is() {{}} {inner} }}")
        };
        let project = Project::new(&[
            ("Shop.slnx", ""),
            ("a/A.csproj", ""),
            ("a/One.cs", &test("One")),
            ("b/B.csproj", ""),
            ("b/Two.cs", &test("Two")),
        ]);
        assert_eq!(
            project.typed(&["a/One.cs > One > Is"]),
            ["a$ dotnet test A.csproj --filter FullyQualifiedName=Shop.One.Is"]
        );
        assert_eq!(
            project.typed(&["a/One.cs"]),
            ["a$ dotnet test A.csproj --filter FullyQualifiedName~Shop.One.|FullyQualifiedName~Shop.One+"]
        );
        assert_eq!(
            project.typed(&["a/One.cs > One > In > X"]),
            ["a$ dotnet test A.csproj --filter FullyQualifiedName~Shop.One+In.X"]
        );
        assert_eq!(project.typed(&["a"]), ["a$ dotnet test A.csproj"]);
        assert_eq!(project.typed(&[""]), ["$ dotnet test Shop.slnx"]);
    }

    #[test]
    fn python_rust_and_go_name_tests_in_their_own_ways() {
        let project = Project::new(&[
            ("py/pyproject.toml", ""),
            ("py/uv.lock", ""),
            ("py/tests/test_a.py", "def test_a(): pass\nclass TestB:\n    def test_c(self): pass\n"),
            ("Cargo.toml", "[workspace]"),
            ("Cargo.lock", ""),
            ("crates/a/Cargo.toml", "[package]\nname = \"a-b\""),
            ("crates/a/src/lib.rs", "#[test]\nfn root() {}"),
            ("crates/a/src/x/mod.rs", "mod tests { #[test]\nfn y() {} }"),
            ("crates/a/tests/whole.rs", "#[test]\nfn works() {}"),
            ("go/go.mod", ""),
            ("go/cart/a_test.go", "package a\nfunc TestA(t *testing.T) {}\nfunc TestB(t *testing.T) {}"),
        ]);
        assert_eq!(
            project.typed(&["py/tests/test_a.py > TestB > test_c"]),
            ["py$ uv run pytest tests/test_a.py::TestB::test_c"]
        );
        let one = project.typed(&["crates/a/src/x/mod.rs > tests > y"]);
        assert_eq!(one, ["$ cargo test -p a-b --lib -- --exact x::tests::y"]);
        assert_eq!(project.typed(&["crates/a/src/x/mod.rs"]), ["$ cargo test -p a-b --lib -- x::"]);
        assert_eq!(project.typed(&["crates/a/src/lib.rs > root"]), ["$ cargo test -p a-b --lib -- --exact root"]);
        assert_eq!(project.typed(&["crates/a/tests/whole.rs"]), ["$ cargo test -p a-b --test whole"]);
        let all = &project.jobs(&["crates", ""]).unwrap()[1].command;
        assert_eq!(all.join(" "), "cargo test --workspace --no-fail-fast -- --color=always");
        assert_eq!(project.typed(&["go/cart/a_test.go > TestA"]), ["go$ go test ./cart -run ^(TestA)$"]);
        assert_eq!(project.typed(&["go/cart/a_test.go"]), ["go$ go test ./cart -run ^(TestA|TestB)$"]);
        assert_eq!(project.typed(&["go"]), ["go$ go test ./..."]);
    }

    #[test]
    fn what_is_put_into_a_title_may_be_anything() {
        assert_eq!(pattern_of("costs %i for ${name}s. 100%% of $row.x"), r"costs .* for .*s\. 100% of .*");
    }
}
