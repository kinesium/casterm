//! A project's cookies, in the file curl keeps them in. Each exchange has a copy of its own, since several may be on
//! their way at once, and what it changed goes back into the file.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// A cookie by its domain, its path and its name.
type Cookies = BTreeMap<(String, String, String), String>;

fn read(text: &str) -> Cookies {
    // The comments at the top are none, though those that no script may read begin like one.
    let lines = text.lines().filter(|line| !line.starts_with('#') || line.starts_with("#HttpOnly_"));
    let cookie = |line: &str| {
        let fields: Vec<&str> = line.split('\t').collect();
        let [domain, _, path, _, _, name, ..] = fields[..] else { return None };
        Some(((domain.to_owned(), path.to_owned(), name.to_owned()), line.to_owned()))
    };
    lines.filter_map(cookie).collect()
}

/// Takes into a project's file what one exchange set or took away of the cookies it was sent with.
pub fn merge(file: &Path, before: &str, after: &str) -> io::Result<()> {
    let (before, after) = (read(before), read(after));
    if before == after {
        return Ok(());
    }
    let mut all = read(&std::fs::read_to_string(file).unwrap_or_default());
    all.retain(|key, _| !before.contains_key(key) || after.contains_key(key));
    all.extend(after.into_iter().filter(|(key, line)| before.get(key) != Some(line)));
    let lines: String = all.values().map(|line| format!("{line}\n")).collect();
    casterm_proto::paths::write(file, format!("# Netscape HTTP Cookie File\n{lines}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exchange_that_took_long_undoes_no_cookie_of_another() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("cookies");
        let cookie = |name: &str, value: &str| format!("#HttpOnly_a.io\tFALSE\t/\tFALSE\t0\t{name}\t{value}\n");
        let head = "# Netscape HTTP Cookie File\n\n";
        let before = format!("{head}{}{}", cookie("old", "1"), cookie("theme", "dark"));
        // Meanwhile the user signed in.
        std::fs::write(&file, format!("{before}{}", cookie("session", "s"))).unwrap();
        merge(&file, &before, &format!("{head}{}{}", cookie("theme", "light"), cookie("seen", "1"))).unwrap();
        let names: Vec<_> = read(&std::fs::read_to_string(&file).unwrap())
            .into_iter()
            .map(|((_, _, name), line)| format!("{name}={}", line.rsplit('\t').next().unwrap()))
            .collect();
        assert_eq!(names, ["seen=1", "session=s", "theme=light"]);
    }
}
