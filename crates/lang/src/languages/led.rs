//! Files that a server leads to outside of anybody's project, such as a package's source. Only that server knows them: another
//! one that is started for such a file loads the package as a project of its own, if there is one, and takes gigabytes.
//!
//! Some of what servers lead to is in no file, such as source that is generated. It is written to one, as editors open and
//! agents read only files.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use casterm_proto::paths;
use serde_json::Value;
use url::Url;

use super::server::{Server, path_of, uri};
use super::{Languages, lock};
use crate::tools;

/// Where Roslyn writes the source it makes of a package.
const OF_ROSLYN: &str = "MetadataAsSource";

/// Where texts are written that have no file. The system removes what nobody looked at for some days.
fn folder() -> PathBuf {
    std::env::temp_dir().join("casterm-generated")
}

/// Whether a file was written by a server or for one, and means nothing to any other.
pub fn is_written(path: &Path) -> bool {
    path.starts_with(folder()) || path.iter().any(|part| part == OF_ROSLYN)
}

/// Writes a text that a server has another name for, to be read only, and gives its file.
fn write(uri: &str, text: &str) -> io::Result<PathBuf> {
    let mut hasher = DefaultHasher::new();
    uri.hash(&mut hasher);
    let path = folder().join(format!("{:016x}", hasher.finish())).join(name_of(uri));
    if fs::read(&path).is_ok_and(|known| known == text.as_bytes()) {
        return Ok(path);
    }
    paths::write(&path, text)?;
    let mut rights = fs::metadata(&path)?.permissions();
    rights.set_readonly(true);
    fs::set_permissions(&path, rights)?;
    Ok(path)
}

/// The name of the file an address would be of, by which its language is known.
fn name_of(uri: &str) -> String {
    let last = Url::parse(uri).ok().and_then(|uri| Some(uri.path_segments()?.next_back()?.to_owned()));
    let as_file = last.and_then(|last| Url::parse(&format!("file:///{last}")).ok()?.to_file_path().ok());
    let name = as_file.as_deref().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned());
    name.unwrap_or_else(|| "generated".into())
}

impl Languages {
    /// The server that led to a file.
    pub(super) fn that_led_to(&self, path: &Path) -> Option<Arc<Server>> {
        let key = lock(&self.0.led).get(path)?.clone();
        lock(&self.0.running).get(&key).filter(|server| !server.has_ended()).cloned()
    }

    /// Takes note of the files a server's places lead to, and gives those a file that are in none.
    pub(super) async fn lead(&self, server: &Arc<Server>, answer: &mut Value) {
        let mut files: HashMap<String, Option<String>> = HashMap::new();
        let places = match answer {
            Value::Array(places) => places.as_mut_slice(),
            one => std::slice::from_mut(one),
        };
        for place in places {
            let key = if place["targetUri"].is_string() { "targetUri" } else { "uri" };
            let Some(named) = place[key].as_str().map(str::to_owned) else { continue };
            let file = match files.get(&named) {
                Some(file) => file.clone(),
                None => {
                    let file = self.file_of(server, &named).await;
                    files.insert(named, file.clone());
                    file
                }
            };
            if let Some(file) = file {
                place[key] = file.into();
            }
        }
    }

    /// The address of the file that was written of what a server names, if there was none.
    async fn file_of(&self, server: &Arc<Server>, named: &str) -> Option<String> {
        let known = path_of(named);
        let path = match &known {
            Some(path) => path.clone(),
            None => {
                let text = server.content(named).await?;
                let path =
                    write(named, &text).inspect_err(|error| eprintln!("{named} is not written: {error}")).ok()?;
                server.name(&path, named);
                path
            }
        };
        if !path.starts_with(&server.project.folder) && !tools::is_in_repository(&path) {
            let started_for = server.project.target.as_ref().unwrap_or(&server.project.folder);
            lock(&self.0.led).insert(path.clone(), (server.name.clone(), started_for.clone()));
        }
        known.is_none().then(|| uri(&path))
    }
}

#[cfg(test)]
mod tests {
    use super::name_of;

    #[test]
    fn a_text_without_a_file_gets_one_named_as_it_is() {
        let of = "roslyn-source-generated://1f/Try.Cart%601.g.cs?assemblyName=A&assemblyPath=%2Fa%2Fb.dll";
        assert_eq!(name_of(of), "Try.Cart`1.g.cs");
        assert_eq!(name_of("deno:/https/a.io%2Fmod.ts"), "mod.ts");
        assert_eq!(name_of("nothing"), "generated");
    }
}
