//! What Roslyn answers through all of this, asked where `CASTERM_TEST_ROSLYN` is set, as it needs to be installed. With
//! it goes a `CASTERM_HOME`, so that nothing is written to the user's.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use casterm_proto::request::Symbol;

use super::Languages;
use crate::wire::lock;

const WAIT: Duration = Duration::from_secs(120);

const SOLUTION: &str = r#"<Solution>
  <Project Path="../Core/Core.csproj" />
  <Project Path="../Popups/Popups.csproj" />
  <Project Path="../Broken/Broken.csproj" />
</Solution>"#;
const BASE: &str = "namespace Core;\n\npublic abstract partial class Base { }\n";
const REST: &str = "namespace Core;\n\npublic abstract partial class Base { public int Count; }\n";
const POPUP: &str = r#"using System.Text.Json.Serialization;
using Core;

public class Popup : Base
{
    public object Written() => Written_.Default;
    public string Name = "";
}

[JsonSerializable(typeof(Popup))]
public partial class Written_ : JsonSerializerContext { }
"#;

fn project(frameworks: &str, refers_to: &str) -> String {
    let reference =
        format!(r#"<ItemGroup><ProjectReference Include="../{refers_to}/{refers_to}.csproj" /></ItemGroup>"#);
    let reference = if refers_to.is_empty() { "" } else { &reference };
    format!(
        r#"<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><TargetFrameworks>{frameworks}</TargetFrameworks>
</PropertyGroup>{reference}</Project>"#
    )
}

/// The files that a symbol on a line is defined in.
async fn defined(languages: &Languages, path: &Path, line: u32, name: &str) -> Vec<PathBuf> {
    let symbol = Symbol { path: path.to_owned(), line, name: name.into(), occurrence: None };
    let found = languages.definition(&symbol, WAIT).await.unwrap();
    let places = found["places"].as_array().unwrap_or_else(|| panic!("{found}"));
    places.iter().map(|place| place["path"].as_str().unwrap().into()).collect()
}

fn line_of(path: &Path, words: &str) -> u32 {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().position(|line| line.contains(words)).unwrap() as u32 + 1
}

#[tokio::test(flavor = "multi_thread")]
async fn roslyn_leads_to_what_other_projects_packages_and_generators_have() {
    if std::env::var_os("CASTERM_TEST_ROSLYN").is_none() {
        return;
    }
    assert!(std::env::var_os("CASTERM_HOME").is_some(), "it needs a home of its own");
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let version = String::from_utf8(Command::new("dotnet").arg("--version").output().unwrap().stdout).unwrap();
    let framework = format!("net{}.0", version.split('.').next().unwrap());
    for (path, text) in [
        ("solution/Shop.slnx", SOLUTION.to_owned()),
        // Two projects that build, and that Roslyn does not load as they are.
        ("Core/Core.csproj", project(&format!("{framework};netstandard2.0;"), "")),
        ("Core/Base.cs", BASE.into()),
        ("Core/Base.Rest.cs", REST.into()),
        ("Popups/Popups.csproj", project(&format!("\n{framework};\n"), "Core")),
        ("Popups/Popup.cs", POPUP.into()),
        ("Broken/Broken.csproj", project("nonsense", "")),
        ("Broken/Lost.cs", "class Lost { Missing other; }".into()),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    // The solution is beside its projects, and git knows where.
    assert!(Command::new("git").arg("-C").arg(&root).args(["init", "-q"]).status().unwrap().success());
    let restored = Command::new("dotnet").args(["restore", "-v", "q"]).arg(root.join("Popups")).status().unwrap();
    assert!(restored.success());

    let languages = Languages::new(Vec::new(), tokio::sync::mpsc::unbounded_channel().0);
    let popup = root.join("Popups/Popup.cs");
    let parts = [root.join("Core/Base.Rest.cs"), root.join("Core/Base.cs")];
    assert_eq!(defined(&languages, &popup, 4, "Base").await, parts);

    let generated = defined(&languages, &popup, 6, "Default").await;
    let [generated] = generated.as_slice() else { panic!("{generated:?}") };
    assert!(std::fs::metadata(generated).unwrap().permissions().readonly());
    let line = line_of(generated, "partial class Written_");
    assert!(defined(&languages, generated, line, "Written_").await.contains(&popup), "and back again");

    let package = defined(&languages, &popup, 7, "string").await;
    let [package] = package.as_slice() else { panic!("{package:?}") };
    let further = defined(&languages, package, line_of(package, "class String"), "IComparable").await;
    assert!(further[0].ends_with("IComparable.cs"), "{further:?}");
    assert_eq!(lock(&languages.0.running).len(), 1, "one server knows all of it");

    let lost = root.join("Broken/Lost.cs");
    let why = "roslyn did not load Broken.csproj";
    let checked = languages.diagnostics(std::slice::from_ref(&lost), WAIT).await.unwrap();
    assert!(checked["text"].as_str().unwrap().contains(why), "{checked}");
    let missing = Symbol { path: lost, line: 1, name: "Missing".into(), occurrence: None };
    let error = languages.definition(&missing, WAIT).await.unwrap_err().to_string();
    assert!(error.starts_with(why), "{error}");
    languages.end().await;
}
