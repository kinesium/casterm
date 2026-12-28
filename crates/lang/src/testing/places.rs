//! Finding the test in a project's files that a report names, each in its runner's way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use regex::Regex;

use super::commands::{Job, Runner, Target, Unit, full_name, pattern_of};
use super::found::Test;
use super::reports::Said;

/// A test's file, its names there, and which of several cases it is.
pub type Place = (PathBuf, Vec<String>, Option<String>);

/// The tests of a job, by what its report calls them.
pub struct Places<'a> {
    job: &'a Job,
    /// The files by their whole paths, without links.
    files: HashMap<PathBuf, &'a PathBuf>,
    /// The tests by their own names, or in .NET with those of their classes.
    tests: HashMap<String, Vec<(&'a PathBuf, &'a Test)>>,
    units: HashMap<&'a PathBuf, Unit>,
}

impl<'a> Places<'a> {
    pub fn of(job: &'a Job) -> Self {
        let mut places = Self { job, files: HashMap::new(), tests: HashMap::new(), units: HashMap::new() };
        for (path, tests) in &job.files {
            places.files.insert(whole(path), path);
            places.units.extend((job.runner == Runner::Cargo).then(|| Some((path, Unit::of(path)?))).flatten());
            for test in tests.iter().filter(|test| !test.is_group) {
                let name = match job.runner {
                    Runner::Dotnet => full_name(test),
                    _ => test.names.last().cloned().unwrap_or_default(),
                };
                places.tests.entry(name).or_default().push((path, test));
            }
        }
        places
    }

    /// The tests that have a name.
    fn named(&self, name: &str) -> impl Iterator<Item = (&'a PathBuf, &'a Test)> {
        self.tests.get(name).into_iter().flatten().copied()
    }

    pub fn find(&self, said: &Said) -> Option<Place> {
        match self.job.runner {
            Runner::Dotnet => Some(self.in_class(said)),
            Runner::Cargo => Some(self.in_program(said)),
            Runner::Go => self.in_package(said),
            _ => self.in_file(said),
        }
    }

    fn in_class(&self, said: &Said) -> Place {
        let (class, method) = (&said.place, said.names.concat());
        match self.named(&format!("{class}.{method}")).next() {
            Some((path, test)) => (path.clone(), test.names.clone(), said.case.clone()),
            // It is from a class that this one is made of.
            None => (self.job.place.clone(), vec![class.clone(), method], said.case.clone()),
        }
    }

    fn in_program(&self, said: &Said) -> Place {
        let same = |a: &str| a.replace('-', "_") == said.place.replace('-', "_");
        let is_it = |(path, test): &(&'a PathBuf, &Test)| {
            let Some(unit) = self.units.get(path) else { return false };
            let is_programs = match &unit.target {
                Target::Program(name) | Target::Test(name) | Target::Example(name) => same(name),
                Target::Library => same(&unit.package),
                Target::Either => true,
            };
            is_programs && unit.module.iter().chain(&test.names).eq(&said.names)
        };
        let own = said.names.last().map(String::as_str).unwrap_or_default();
        match self.named(own).find(is_it) {
            Some((path, test)) => (path.clone(), test.names.clone(), None),
            // It is what a macro wrote.
            None => {
                let names = [std::slice::from_ref(&said.place), &said.names].concat();
                (self.job.cwd.join("Cargo.toml"), names, None)
            }
        }
    }

    fn in_package(&self, said: &Said) -> Option<Place> {
        let is_there = |path: &Path| {
            let folder = path.parent().and_then(|folder| folder.strip_prefix(&self.job.cwd).ok());
            folder.is_some_and(|folder| folder.as_os_str().is_empty() || Path::new(&said.place).ends_with(folder))
        };
        let Some((own, within)) = said.names.split_first() else {
            // The package does not compile, and what is wrong names a file.
            let words = said.message.as_deref().unwrap_or_default();
            let is_named = |path: &&PathBuf| path.file_name().is_some_and(|it| words.contains(&*it.to_string_lossy()));
            let files = || self.job.files.keys().filter(|path| is_there(path));
            return Some((files().find(is_named).or_else(|| files().next())?.clone(), Vec::new(), None));
        };
        // Of folders whose names end alike the longest is meant.
        let there = self.named(own).filter(|(path, _)| is_there(path));
        let (path, test) = there.max_by_key(|(path, _)| path.components().count())?;
        Some((path.clone(), test.names.clone(), (!within.is_empty()).then(|| within.join("/"))))
    }

    fn in_file(&self, said: &Said) -> Option<Place> {
        let path = *self.files.get(&whole(&self.job.cwd.join(&said.place)))?;
        if said.names.is_empty() {
            return Some((path.clone(), Vec::new(), None));
        }
        let tests = || self.job.files[path].iter().filter(|test| !test.is_group);
        let is_like = |test: &&Test| {
            let mut titles = test.names.iter().zip(&said.names);
            test.names.len() == said.names.len() && titles.all(|(written, title)| fits(written, title))
        };
        let Some(test) = tests().find(|test| test.names == said.names).or_else(|| tests().find(is_like)) else {
            // Nobody wrote it down as it is, such as one that a loop makes.
            return Some((path.clone(), said.names.clone(), said.case.clone()));
        };
        let title = said.names.last().filter(|title| test.names.last() != Some(*title));
        Some((path.clone(), test.names.clone(), said.case.clone().or(title.cloned())))
    }
}

fn whole(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// Whether a title may be what became of one with something put into it.
fn fits(written: &str, title: &str) -> bool {
    written == title || Regex::new(&format!("(?s)^{}$", pattern_of(written))).is_ok_and(|it| it.is_match(title))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use casterm_proto::testing::Outcome;

    use super::*;
    use crate::testing::find;

    /// Finds tests a runner's report names in a file with a text: their names, and which case each is.
    fn found(runner: Runner, path: &str, text: &str, named: &[(&str, &[&str])]) -> Vec<(String, Option<String>)> {
        let job = Job {
            runner,
            cwd: "/p".into(),
            place: "/p/Shop.csproj".into(),
            typed: Vec::new(),
            command: Vec::new(),
            env: Vec::new(),
            debugged: Vec::new(),
            reports: PathBuf::new(),
            files: BTreeMap::from([(path.into(), find(Path::new(path), text))]),
        };
        let places = Places::of(&job);
        let find = |(place, names): &(&str, &[&str])| {
            let names = names.iter().map(|name| (*name).to_owned()).collect();
            let place = (*place).to_owned();
            places.find(&Said { place, names, case: None, outcome: Outcome::Passed, took: None, message: None })
        };
        named.iter().filter_map(find).map(|(_, names, case)| (names.join(" > "), case)).collect()
    }

    #[test]
    fn a_title_is_found_as_it_is_written_before_one_it_may_be_made_of() {
        let text = "describe('Cart', () => { it.each([1])('adds %i', () => {}); it('adds 3', () => {}) })";
        let named: [(&str, &[&str]); 4] = [
            ("/p/a.test.ts", &["Cart", "adds 3"]),
            ("a.test.ts", &["Cart", "adds 4"]),
            ("a.test.ts", &["Cart", "made"]),
            ("b.test.ts", &["Cart", "adds 3"]),
        ];
        assert_eq!(
            found(Runner::Vitest, "/p/a.test.ts", text, &named),
            [
                ("Cart > adds 3".into(), None),
                ("Cart > adds %i".into(), Some("adds 4".into())),
                ("Cart > made".into(), None),
            ]
        );
    }

    #[test]
    fn what_is_in_no_file_is_of_the_project() {
        let text = "namespace Shop; class CartTests { [Fact] void Adds() {} class In { [Fact] void Is() {} } }";
        let named: [(&str, &[&str]); 3] =
            [("Shop.CartTests", &["Adds"]), ("Shop.CartTests+In", &["Is"]), ("Shop.CartTests", &["Inherited"])];
        let names = ["CartTests > Adds", "CartTests > In > Is", "Shop.CartTests > Inherited"];
        let expected = names.map(|name| (name.to_owned(), None));
        assert_eq!(found(Runner::Dotnet, "/p/CartTests.cs", text, &named), expected);
    }

    #[test]
    fn go_names_a_package_and_what_runs_in_a_test() {
        let text = "package cart\nfunc TestTotal(t *testing.T) {}";
        let named: [(&str, &[&str]); 3] = [
            ("example.com/shop/cart", &["TestTotal", "a", "b"]),
            ("example.com/shop/cart", &[]),
            ("example.com/shop/other", &["TestTotal"]),
        ];
        let expected = [("TestTotal".into(), Some("a/b".into())), (String::new(), None)];
        assert_eq!(found(Runner::Go, "/p/cart/cart_test.go", text, &named), expected);
    }
}
