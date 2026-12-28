//! The environments of a project: variables by their names, for each place its requests may go to. Those that are secret
//! are in files of their own, which git ignores.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::json;

pub const PUBLIC: &str = "http-client.env.json";
pub const PRIVATE: &str = "http-client.private.env.json";
/// Visual Studio's name for the private one, which it has git ignore by its ending.
const OF_USER: &str = "http-client.env.json.user";
/// The environment whose variables all others have too.
const SHARED: &str = "$shared";
/// What JetBrains' client keeps among the variables of an environment, though it is none.
const SECURITY: [&str; 2] = ["SSLConfiguration", "Security"];

/// The variables of an environment as a file sees them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Environment {
    values: HashMap<String, Known>,
    pub tls: Tls,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    pub value: Value,
    pub is_secret: bool,
    /// The file it is from.
    pub from: PathBuf,
}

/// Whom a secure connection trusts, and what it shows of itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tls {
    pub trusts_anyone: bool,
    pub certificate: Option<PathBuf>,
    pub key: Option<PathBuf>,
}

/// A file with environments.
struct Source {
    path: PathBuf,
    is_secret: bool,
    environments: Value,
}

impl Environment {
    pub fn get(&self, name: &str) -> Option<&Known> {
        self.values.get(name)
    }

    /// The names of its variables, with what each is.
    pub fn all(&self) -> impl Iterator<Item = (&String, &Known)> {
        self.values.iter()
    }
}

/// The names of the environments that files in a folder can have.
pub fn names(folder: &Path, root: &Path) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for source in sources(folder, root)? {
        for name in source.environments.as_object().into_iter().flat_map(|all| all.keys()) {
            if name != SHARED && !names.contains(name) {
                names.push(name.clone());
            }
        }
    }
    Ok(names)
}

/// The variables of an environment, or without one those that every other has too. What is nearer to the folder wins, and
/// so does what is secret.
pub fn of(folder: &Path, root: &Path, name: Option<&str>) -> Result<Environment> {
    let sources = sources(folder, root)?;
    let mut environment = Environment::default();
    for wanted in [Some(SHARED), name].into_iter().flatten() {
        for source in &sources {
            for (name, value) in source.environments[wanted].as_object().into_iter().flatten() {
                if name == SECURITY[0] {
                    environment.tls = tls(value, source.path.parent().unwrap_or(root));
                } else if !SECURITY.contains(&name.as_str()) {
                    let known = Known { value: value.clone(), is_secret: source.is_secret, from: source.path.clone() };
                    environment.values.insert(name.clone(), known);
                }
            }
        }
    }
    Ok(environment)
}

/// The files with environments that count in a folder, those that win at the end.
fn sources(folder: &Path, root: &Path) -> Result<Vec<Source>> {
    let mut folders: Vec<&Path> = folder.ancestors().take_while(|above| above.starts_with(root)).collect();
    if folders.is_empty() {
        folders.push(folder);
    }
    folders.reverse();
    let mut sources = Vec::new();
    // Where the REST Client for VS Code has them.
    if let Some(mut settings) = read(&root.join(".vscode/settings.json"))? {
        let environments = settings["rest-client.environmentVariables"].take();
        sources.push(Source { path: root.join(".vscode/settings.json"), is_secret: false, environments });
    }
    for (names, is_secret) in [(&[PUBLIC][..], false), (&[OF_USER, PRIVATE], true)] {
        for path in folders.iter().flat_map(|folder| names.iter().map(|name| folder.join(name))) {
            if let Some(environments) = read(&path)? {
                sources.push(Source { path, is_secret, environments });
            }
        }
    }
    Ok(sources)
}

fn read(path: &Path) -> Result<Option<Value>> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(None) };
    if text.trim().is_empty() {
        return Ok(None);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    serde_json::from_str(&json::strict(&text)).map(Some).with_context(|| format!("{name} is no JSON"))
}

fn tls(settings: &Value, folder: &Path) -> Tls {
    let path = |value: &Value| value["path"].as_str().or(value.as_str()).map(|path| folder.join(path));
    Tls {
        trusts_anyone: settings["verifyHostCertificate"] == false,
        certificate: path(&settings["clientCertificate"]),
        key: path(&settings["clientCertificateKey"]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_file_wins_and_a_secret_one_over_all_others() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let folder = root.join("api/requests");
        std::fs::create_dir_all(&folder).unwrap();
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        write(
            PUBLIC,
            r#"{ "$shared": { "v": 1, "host": "all" }, "dev": { "host": "far", "key": "public" }, "prod": {} }"#,
        );
        write("api/http-client.env.json", r#"{ "dev": { "host": "near" }, "test": { "host": "t" } }"#);
        write(
            PRIVATE,
            "{\n  // mine\n  \"dev\": { \"key\": \"s3cret\", \"SSLConfiguration\": { \"verifyHostCertificate\": false, \"clientCertificate\": \"c.pem\" } },\n}",
        );
        assert_eq!(names(&folder, root).unwrap(), ["dev", "prod", "test"]);
        assert_eq!(names(root, root).unwrap(), ["dev", "prod"]);

        let dev = of(&folder, root, Some("dev")).unwrap();
        let value = |environment: &Environment, name: &str| {
            environment.get(name).map(|it| (json::text(&it.value), it.is_secret))
        };
        assert_eq!(value(&dev, "host"), Some(("near".into(), false)));
        assert_eq!(value(&dev, "key"), Some(("s3cret".into(), true)));
        assert_eq!(value(&dev, "v"), Some(("1".into(), false)));
        assert_eq!(dev.tls, Tls { trusts_anyone: true, certificate: Some(root.join("c.pem")), key: None });
        assert!(dev.get("SSLConfiguration").is_none());
        assert_eq!(value(&of(&folder, root, None).unwrap(), "host"), Some(("all".into(), false)));
        assert_eq!(value(&of(&folder, root, Some("prod")).unwrap(), "host"), Some(("all".into(), false)));

        write(PRIVATE, "{ \"dev\": ");
        let wrong = format!("{:#}", of(&folder, root, Some("dev")).unwrap_err());
        assert!(wrong.starts_with("http-client.private.env.json is no JSON"), "{wrong}");
    }
}
