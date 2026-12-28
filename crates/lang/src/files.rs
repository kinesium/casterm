//! A project's files, without what git ignores.

use std::path::{Path, PathBuf};

use casterm_proto::paths;
use ignore::WalkBuilder;

/// More than anyone looks through.
const MOST: usize = 100_000;

/// Goes through a project. Of a folder that is none, only what lies right in it is looked at.
pub fn walk(root: &Path) -> WalkBuilder {
    let mut walk = WalkBuilder::new(root);
    walk.hidden(false).filter_entry(|entry| entry.file_name() != ".git");
    walk.max_depth((!paths::is_project(root)).then_some(1));
    walk
}

/// The project's files, as paths from its root.
pub fn all(root: &Path) -> Vec<PathBuf> {
    walk(root)
        .build()
        .flatten()
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .filter_map(|entry| entry.path().strip_prefix(root).ok().map(Path::to_owned))
        .take(MOST)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_goes_through_what_holds_everything() {
        assert!(all(Path::new("/")).iter().all(|file| file.components().count() == 1));
    }
}
