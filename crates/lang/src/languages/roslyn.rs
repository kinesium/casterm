//! What Roslyn loads for a C# file: it loads what it is told to, and knows nothing of a file outside it.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use casterm_proto::paths;
use regex::Regex;
use tokio::process::Command;

use crate::tools::{around, holds};

/// Names a file that MSBuild reads at the end of every project with a list of frameworks.
const LAST_IN_PROJECTS: &str = "CustomAfterMicrosoftCommonCrossTargetingTargets";
/// Takes empty entries and spaces out of that list, which MSBuild itself does not mind: `net10.0-ios;net10.0;` builds. To
/// Roslyn each is a framework of its own, and where one does not load it gives up the project, of which it then knows
/// nothing (https://github.com/dotnet/vscode-csharp/issues/5786). What a function gives is escaped, and would be one framework of
/// a long name to the projects that refer to this one.
const TIDY: &str = r"<Project>
  <PropertyGroup>
    <TargetFrameworks>$([MSBuild]::Unescape($([System.Text.RegularExpressions.Regex]::Replace($(TargetFrameworks), '[\s;]+', ';').Trim(';'))))</TargetFrameworks>
  </PropertyGroup>
</Project>
";

/// The variable Roslyn needs to load every project that builds, unless the user has one of that name.
pub fn variable() -> io::Result<Option<(&'static str, PathBuf)>> {
    if std::env::var_os(LAST_IN_PROJECTS).is_some() {
        return Ok(None);
    }
    let file = paths::home().join("tools/roslyn.targets");
    paths::write(&file, TIDY)?;
    Ok(Some((LAST_IN_PROJECTS, file)))
}

/// What Roslyn writes to its log about a project: why it did not load, or nothing once it did.
pub fn load(said: &str) -> Option<(PathBuf, Option<String>)> {
    if let Some((_, project)) = said.split_once("Successfully completed load of ") {
        return Some((project.trim().into(), None));
    }
    let (_, failed) = said.split_once("Error while loading ")?;
    let (project, why) = failed.split_at(failed.find(".csproj: ")? + ".csproj".len());
    Some((project.into(), Some(why[": ".len()..].trim().trim_end_matches('.').to_owned())))
}

/// The project a file is in.
pub fn project(file: &Path) -> Option<PathBuf> {
    around(file).find_map(|folder| holds(folder, "*.csproj"))
}

/// The solution among those that are loaded already that holds a project.
pub fn loaded_with(project: &Path, loaded: &[PathBuf]) -> Option<PathBuf> {
    largest(loaded.iter().filter(|target| is_solution(target)).cloned(), project)
}

/// What to load for a project: the nearest solution that holds it, or the largest in the repository, or in the one that has
/// that as a submodule. Where there is none it is a project that is loaded and refers to this one, or the project itself.
pub async fn target(project: PathBuf, loaded: &[PathBuf]) -> PathBuf {
    if let Some(nearest) = around(&project).find_map(|folder| largest(solutions_in(folder), &project)) {
        return nearest;
    }
    let mut repository = around(&project).find(|folder| folder.join(".git").exists()).map(Path::to_owned);
    while let Some(root) = repository {
        if let Some(solution) = largest(solutions_of(&root).await, &project) {
            return solution;
        }
        repository = above(&root).await;
    }
    let refers = |target: &&PathBuf| !is_solution(target) && with_references(target).contains(&project);
    loaded.iter().filter(refers).min().cloned().unwrap_or(project)
}

/// A project and all that it refers to, itself or through others. Roslyn loads only those it is told of, and knows nothing
/// of what is in the others.
pub fn with_references(project: &Path) -> Vec<PathBuf> {
    static REFERENCE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"<ProjectReference\s[^>]*?Include\s*=\s*"([^"]+)""#).unwrap());
    let mut found = vec![project.to_owned()];
    let mut next = 0;
    while let Some(project) = found.get(next).cloned() {
        next += 1;
        let Some((text, folder)) = std::fs::read_to_string(&project).ok().zip(project.parent()) else { continue };
        for (_, [path]) in REFERENCE.captures_iter(&text).map(|reference| reference.extract()) {
            let path = plain(&folder.join(path.replace('\\', "/")));
            // One that is named by a variable is nowhere.
            if path.is_file() && !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// A path without the steps back in it.
fn plain(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut path, part| {
        match part {
            Component::ParentDir => drop(path.pop()),
            part => path.push(part),
        }
        path
    })
}

fn largest(solutions: impl IntoIterator<Item = PathBuf>, project: &Path) -> Option<PathBuf> {
    let sized = solutions.into_iter().filter_map(|solution| Some((projects(&solution, project)?, solution)));
    sized.max_by(|(a, left), (b, right)| a.cmp(b).then(right.cmp(left))).map(|(_, solution)| solution)
}

/// Whether a solution holds a project in a folder.
pub fn reaches(solution: &Path, folder: &Path) -> bool {
    let within =
        |from: &Path| Some(text_of(solution)?.contains(&format!("\"{}/", between(from, folder).to_lowercase())));
    solution.parent().and_then(within).unwrap_or(false)
}

fn is_solution(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending == "sln" || ending == "slnx")
}

fn solutions_in(folder: &Path) -> Vec<PathBuf> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path());
    files.filter(|path| is_solution(path)).collect()
}

async fn git(root: &Path, arguments: &[&str]) -> String {
    let output = Command::new("git").arg("-C").arg(root).args(arguments).output().await;
    String::from_utf8_lossy(&output.map(|output| output.stdout).unwrap_or_default()).into_owned()
}

async fn solutions_of(repository: &Path) -> Vec<PathBuf> {
    let list = ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "*.sln", "*.slnx"];
    git(repository, &list).await.split_terminator('\0').map(|path| repository.join(path)).collect()
}

/// The repository that has another as a submodule.
async fn above(repository: &Path) -> Option<PathBuf> {
    let root = git(repository, &["rev-parse", "--show-superproject-working-tree"]).await;
    Some(root.trim_end_matches('\n')).filter(|root| !root.is_empty()).map(Into::into)
}

/// How many projects a solution holds, where this is one of them.
fn projects(solution: &Path, project: &Path) -> Option<usize> {
    let text = text_of(solution)?;
    let path = between(solution.parent()?, project).to_lowercase();
    text.contains(&format!("\"{path}\"")).then(|| text.matches("proj\"").count())
}

/// A solution as it is searched. Both formats have a project's path from the solution's folder in quotes, the older one with
/// backslashes.
fn text_of(solution: &Path) -> Option<String> {
    Some(std::fs::read_to_string(solution).ok()?.replace('\\', "/").to_lowercase())
}

/// The way from a folder to a file, by both their whole paths.
fn between(folder: &Path, file: &Path) -> String {
    let shared = folder.components().zip(file.components()).take_while(|(a, b)| a == b).count();
    let up = folder.components().skip(shared).map(|_| "..".into());
    let down = file.components().skip(shared).map(|part| part.as_os_str().to_string_lossy());
    up.chain(down).collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r#"Project("{FAE0}") = "App", "src\App\App.csproj", "{1}""#;
    const TESTS: &str = r#"Project("{FAE0}") = "Tests", "tests\Tests.csproj", "{2}""#;

    async fn found(file: &Path, loaded: &[PathBuf]) -> Option<PathBuf> {
        let project = project(file)?;
        let loaded_already = loaded_with(&project, loaded);
        Some(if let Some(solution) = loaded_already { solution } else { target(project, loaded).await })
    }

    #[tokio::test]
    async fn a_file_is_answered_about_from_the_nearest_solution_that_holds_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let make = |path: &str, text: &str| {
            std::fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
            std::fs::write(root.join(path), text).unwrap();
        };
        make("src/App/App.csproj", "");
        make("tests/Tests.csproj", "");
        make("tools/Tool.csproj", "");
        make("App.sln", APP);
        make("All.sln", &format!("{APP}\r\n{TESTS}"));
        make("Other.slnx", r#"<Solution><Project Path="tools/Other.csproj" /></Solution>"#);
        make("build/Build.slnx", r#"<Solution><Project Path="../tools/Tool.csproj" /></Solution>"#);
        let of = async |file: &str, loaded: &[&str]| {
            let loaded: Vec<PathBuf> = loaded.iter().map(|path| root.join(path)).collect();
            let target = found(&root.join(file), &loaded).await;
            target.map(|target| target.strip_prefix(root).unwrap().display().to_string())
        };
        assert_eq!(of("src/App/Views/Home.cs", &[]).await.as_deref(), Some("All.sln"));
        assert_eq!(of("src/App/Views/Home.cs", &["App.sln"]).await.as_deref(), Some("App.sln"));
        assert_eq!(of("tests/Test.cs", &["App.sln"]).await.as_deref(), Some("All.sln"));
        assert_eq!(of("tools/Tool.cs", &[]).await.as_deref(), Some("tools/Tool.csproj"));
        assert_eq!(of("notes.cs", &[]).await, None);
        let made = Command::new("git").arg("-C").arg(root).args(["init", "-q"]).status().await.unwrap();
        assert!(made.success());
        assert_eq!(of("tools/Tool.cs", &[]).await.as_deref(), Some("build/Build.slnx"));
    }
    #[tokio::test]
    async fn a_project_in_a_submodule_is_of_the_solution_above_it() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let (shop, core) = (root.join("shop"), root.join("core"));
        for (path, text) in [
            (core.join("Core.csproj"), ""),
            (shop.join("solution/Shop.slnx"), r#"<Solution><Project Path="../parts/core/Core.csproj" /></Solution>"#),
        ] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let user = ["-c", "user.name=a", "-c", "user.email=a@a.io", "-c", "protocol.file.allow=always"];
        let from = core.display().to_string();
        for (at, arguments) in [
            (&core, vec!["init", "-q"]),
            (&core, vec!["add", "."]),
            (&core, vec!["commit", "-q", "--no-verify", "-m", "one"]),
            (&shop, vec!["init", "-q"]),
            (&shop, vec!["submodule", "--quiet", "add", &from, "parts/core"]),
        ] {
            let done = Command::new("git").arg("-C").arg(at).args(user).args(&arguments).status().await.unwrap();
            assert!(done.success(), "{arguments:?}");
        }
        let solution = shop.join("solution/Shop.slnx");
        assert_eq!(found(&shop.join("parts/core/Core.cs"), &[]).await, Some(solution.clone()));
        assert_eq!(found(&core.join("Core.cs"), &[]).await, Some(core.join("Core.csproj")));
        assert!(reaches(&solution, &shop.join("parts/core")) && !reaches(&solution, &shop.join("parts/co")));
    }

    #[tokio::test]
    async fn a_project_in_no_solution_is_loaded_with_all_it_refers_to() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        let refers_to =
            |path: &str| format!(r#"<ItemGroup><ProjectReference Private="x" Include="{path}" /></ItemGroup>"#);
        for (name, text) in [
            ("App", refers_to(r"..\Core\Core.csproj") + &refers_to("$(Extra)/Extra.csproj")),
            ("Core", refers_to("../Base/Base.csproj")),
            // One that refers back does not go on for ever.
            ("Base", refers_to("../Core/Core.csproj")),
            ("Other", String::new()),
        ] {
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join(format!("{name}.csproj")), text).unwrap();
        }
        let project = |name: &str| root.join(name).join(format!("{name}.csproj"));
        let app = project("App");
        assert_eq!(with_references(&app), [app.clone(), project("Core"), project("Base")]);
        let loaded = [app.clone()];
        assert_eq!(found(&root.join("Base/Base.cs"), &loaded).await, Some(app.clone()));
        assert_eq!(found(&root.join("Other/Other.cs"), &loaded).await, Some(project("Other")));
        // A solution that holds it comes before a project that only refers to it.
        std::fs::write(root.join("Base/All.slnx"), r#"<Project Path="Base.csproj" />"#).unwrap();
        assert_eq!(found(&root.join("Base/Base.cs"), &loaded).await, Some(root.join("Base/All.slnx")));
    }

    #[test]
    fn the_log_says_which_project_did_not_load_and_why() {
        let from = "[solution/open] [LanguageServerProjectSystem] ";
        let failed = load(&format!(
            "{from}Error while loading /a b/Shop.App.csproj: Project does not contain 'Compile' target."
        ));
        assert_eq!(
            failed,
            Some(("/a b/Shop.App.csproj".into(), Some("Project does not contain 'Compile' target".into())))
        );
        let done = load(&format!("{from}Successfully completed load of /a b/Shop.App.csproj"));
        assert_eq!(done, Some(("/a b/Shop.App.csproj".into(), None)));
        assert_eq!(load("Completed (re)load of 2 project(s) in 00:00:01"), None);
    }
}
