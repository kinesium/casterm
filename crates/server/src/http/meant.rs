//! Which request of a project somebody means.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use casterm_http::{File, Request, environment};
use casterm_proto::http::{Of, Which};
use casterm_proto::paths;

/// A request to be sent, with the file it is in.
pub struct Meant {
    pub of: Of,
    pub file: File,
    pub request: Request,
    pub folder: PathBuf,
}

fn read(path: &Path) -> Result<File> {
    let text = std::fs::read_to_string(path).with_context(|| format!("{} cannot be read", path.display()))?;
    Ok(casterm_http::parse(&text))
}

impl Meant {
    fn of_file(path: &Path, file: &File, request: &Request) -> Self {
        Self {
            of: Of::File { path: path.to_owned(), key: request.key.clone() },
            file: file.clone(),
            request: request.clone(),
            folder: path.parent().unwrap_or(path).to_owned(),
        }
    }

    fn of_text(text: &str, folder: &Path) -> Result<Self> {
        let file = casterm_http::parse(text);
        let request = file.requests.first().context("this is no request, such as `GET http://localhost:3000`")?.clone();
        ensure!(file.requests.len() == 1, "only one request can be sent at a time");
        Ok(Self { of: Of::Text { text: text.to_owned() }, file, request, folder: folder.to_owned() })
    }
}

/// The requests a window means.
pub fn meant(which: &Which, root: &Path) -> Result<Vec<Meant>> {
    Ok(match which {
        Which::One { path, key } => {
            let file = read(path)?;
            let request = file.by_key(key).with_context(|| format!("{key} is not in its file any more"))?;
            vec![Meant::of_file(path, &file, request)]
        }
        Which::All { path } => {
            let file = read(path)?;
            file.requests.iter().map(|request| Meant::of_file(path, &file, request)).collect()
        }
        Which::Text { text } => vec![Meant::of_text(text, root)?],
    })
}

/// The request an agent means, by its place, by its name, or as it writes it itself.
pub fn named(asked: &str, folder: &Path, root: &Path) -> Result<Meant> {
    let asked = asked.trim();
    let line = asked.rsplit_once(':').and_then(|(path, line)| Some((path, line.parse::<u32>().ok()?)));
    let (path, line) = line.map_or((asked, None), |(path, line)| (path, Some(line)));
    let places = [folder, root].map(|folder| whole(&folder.join(paths::expand(path))));
    if let Some(path) = places.iter().find(|path| casterm_http::has_requests(path) && path.is_file()) {
        let file = read(path)?;
        let request = match (line, &file.requests[..]) {
            (Some(line), _) => file.at_line(line).with_context(|| format!("there is no request at line {line}"))?,
            (None, [only]) => only,
            _ => bail!("{asked} has {} requests; say the line of one behind it, or its name", file.requests.len()),
        };
        return Ok(Meant::of_file(path, &file, request));
    }
    let files = casterm_http::all(root);
    let of_name = files.iter().flat_map(|(path, file)| file.requests.iter().map(move |request| (path, file, request)));
    let of_name = of_name.filter(|(_, _, it)| it.key == asked || it.name.as_deref() == Some(asked));
    match &of_name.collect::<Vec<_>>()[..] {
        [] => {}
        [(path, file, request)] => return Ok(Meant::of_file(path, file, request)),
        several => {
            let place = |(path, _, request): &(&PathBuf, &File, &Request)| {
                format!("{}:{}", path.strip_prefix(root).unwrap_or(path).display(), request.line)
            };
            bail!("several are called {asked}: {}", several.iter().map(place).collect::<Vec<_>>().join(", "));
        }
    }
    let is_method = |word: &str| word.len() > 2 && word.chars().all(|c| c.is_ascii_uppercase());
    let is_written = asked.contains("://")
        || asked.contains("{{")
        || asked.starts_with("localhost")
        || asked.split_whitespace().next().is_some_and(is_method);
    ensure!(is_written, "there is no request {asked}; `list` names those there are");
    // Its variables are those of the folder the agent is in, or else of the project's files.
    let of_files = files.keys().filter_map(|path| path.parent());
    let mut folders = std::iter::once(folder).chain([root]).chain(of_files);
    let has_any = |folder: &&Path| environment::names(folder, root).is_ok_and(|names| !names.is_empty());
    Meant::of_text(asked, folders.find(has_any).unwrap_or(root))
}

/// The one way to a file, by which it is known.
fn whole(path: &Path) -> PathBuf {
    if path.iter().any(|part| part == "..") {
        path.canonicalize().unwrap_or_else(|_| path.to_owned())
    } else {
        path.components().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_named_by_its_place_its_name_or_itself() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let api = root.join("api");
        std::fs::create_dir(&api).unwrap();
        std::fs::write(api.join("a.http"), "### login\nPOST http://a.io/login\n###\nGET http://a.io/orders").unwrap();
        std::fs::write(root.join("b.http"), "# @name login\nGET http://b.io").unwrap();
        std::fs::write(api.join(environment::PUBLIC), r#"{ "dev": {} }"#).unwrap();
        let named = |asked: &str| named(asked, &root, &root).map(|meant| (meant.request.url, meant.folder));
        let refused = |asked: &str| named(asked).unwrap_err().to_string();
        assert_eq!(named("api/a.http:4").unwrap(), ("http://a.io/orders".into(), api.clone()));
        assert_eq!(named("api/../b.http").unwrap(), ("http://b.io".into(), root.clone()));
        assert_eq!(named("GET http://a.io/orders").unwrap().0, "http://a.io/orders");
        let own = named("POST {{host}}/x\nA: b").unwrap();
        assert_eq!(own, ("{{host}}/x".into(), api), "its variables are where there are any");
        assert_eq!(refused("login"), "several are called login: api/a.http:2, b.http:2");
        assert!(refused("api/a.http").contains("has 2 requests"));
        assert_eq!(refused("logout"), "there is no request logout; `list` names those there are");
    }
}
