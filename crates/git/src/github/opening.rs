//! What a new pull request starts with: the words of its commits, or the repository's own form for them.

use super::{GitHub, Words};
use crate::Commit;

/// A pull request that is about to be opened from a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Opening {
    pub words: Words,
    /// The commits it would have, the last one first.
    pub commits: Vec<Commit>,
}

/// Where a repository may have its form, as GitHub looks for it.
const FORMS: [&str; 3] = [".github", "", "docs"];

impl GitHub {
    /// What a pull request of the checkout's branch into another one starts with.
    pub fn opening(&self, branch: &str, base: &str) -> Opening {
        let since = format!("{}/{base}..HEAD", self.remote());
        let commits = self.repo.commits(&[&since, "--no-merges"]).unwrap_or_default();
        let (title, body) = match commits.as_slice() {
            [commit] => {
                let (title, body) = commit.message.split_once('\n').unwrap_or((&commit.message, ""));
                (title.to_owned(), body.trim().to_owned())
            }
            commits => {
                let subjects = commits.iter().rev().map(|commit| format!("- {}\n", commit.subject()));
                (as_title(branch), subjects.collect())
            }
        };
        let words = Words { title, body: self.form().unwrap_or(body), base: base.to_owned() };
        Opening { words, commits }
    }

    /// The remote that is this repository, by the name git has for it.
    fn remote(&self) -> String {
        let urls = self.repo.run(&["config", "--get-regexp", r"^remote\..*\.url$"]).unwrap_or_default();
        let own = format!("{}/{}", self.owner, self.name).to_lowercase();
        let remote = urls.lines().find_map(|line| {
            let (key, url) = line.split_once(' ')?;
            let is_own = url.to_lowercase().trim_end_matches(".git").ends_with(&own);
            is_own.then(|| key.trim_start_matches("remote.").trim_end_matches(".url").to_owned())
        });
        remote.unwrap_or_else(|| "origin".into())
    }

    fn form(&self) -> Option<String> {
        let is_form = |name: &str| name.eq_ignore_ascii_case("pull_request_template.md");
        FORMS.iter().find_map(|folder| {
            let mut files = std::fs::read_dir(self.repo.root.join(folder)).ok()?.filter_map(Result::ok);
            let form = files.find(|file| is_form(&file.file_name().to_string_lossy()))?;
            std::fs::read_to_string(form.path()).ok()
        })
    }
}

/// A branch's name as a title, such as "Fix the login" of `todor/fix-the-login`.
fn as_title(branch: &str) -> String {
    let words = branch.rsplit('/').next().unwrap_or(branch).replace(['-', '_'], " ");
    let mut chars = words.trim().chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::Words;
    use crate::diff::tests::repository;
    use crate::github::GitHub;

    #[test]
    fn a_pull_request_starts_with_what_its_commits_say() {
        let (folder, repo) = repository();
        let commit = |message: &str| repo.run(&["commit", "-q", "--allow-empty", "-m", message]).map(drop).unwrap();
        commit("First");
        repo.run(&["remote", "add", "up", "git@github.com:Todor/shop.git"]).unwrap();
        repo.run(&["update-ref", "refs/remotes/up/main", "HEAD"]).unwrap();
        commit("Carts keep their items\n\nThey were lost.");
        let github =
            GitHub { repo: repo.clone(), host: "github.com".into(), owner: "todor".into(), name: "shop".into() };
        let words = |title: &str, body: &str| Words { title: title.into(), body: body.into(), base: "main".into() };
        let opening = || github.opening("todor/keep-carts", "main").words;
        assert_eq!(opening(), words("Carts keep their items", "They were lost."));
        commit("And their owners");
        assert_eq!(opening(), words("Keep carts", "- Carts keep their items\n- And their owners\n"));
        std::fs::create_dir(folder.path().join(".github")).unwrap();
        std::fs::write(folder.path().join(".github/PULL_REQUEST_TEMPLATE.md"), "## Why\n").unwrap();
        assert_eq!(opening(), words("Keep carts", "## Why\n"));
    }
}
