//! What tells a session's folder from the others before its name is read: two letters no other folder has, on a color.
//!
//! A mark helps only while it stays, so a folder gets it once and keeps it, also while no session is open there. The
//! letters and the order of the colors are Booster's (`internal/project/marks.go`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// How many colors there are: six hues, then the same ones deep.
pub const COLORS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Mark {
    pub letters: String,
    /// The place of its color among the colors.
    pub color: usize,
}

impl Default for Mark {
    fn default() -> Self {
        Self { letters: "?".into(), color: 0 }
    }
}

/// Every mark that was ever given, with the folder it is of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marks(Vec<(PathBuf, Mark)>);

impl Marks {
    /// The mark of a folder, which gets one if it has none yet.
    pub fn of(&mut self, folder: &Path) -> Mark {
        if let Some((_, mark)) = self.0.iter().find(|(of, _)| of == folder) {
            return mark.clone();
        }
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let taken: BTreeSet<&str> = self.0.iter().map(|(_, mark)| mark.letters.as_str()).collect();
        let letters = letters_of(&name).find(|letters| !taken.contains(letters.as_str())).unwrap_or_default();
        let uses = |color| self.0.iter().filter(|(_, mark)| mark.color % COLORS == color).count();
        // The one the fewest have, the first of several.
        let color = (0..COLORS).min_by_key(|color| uses(*color)).unwrap_or_default();
        let mark = Mark { letters, color };
        self.0.push((folder.to_owned(), mark.clone()));
        mark
    }
}

/// The letters a name can have, the best first: the first ones of its two first words, or else its first two, then its first
/// with each later one, and then with what no name has.
fn letters_of(name: &str) -> impl Iterator<Item = String> {
    let mut words: Vec<Vec<char>> = Vec::new();
    let mut last: Option<char> = None;
    for letter in name.chars() {
        // A capital after a small letter begins a word, as in fieldNotes.
        let begins = last.is_none_or(|last| !last.is_alphanumeric() || last.is_lowercase() && letter.is_uppercase());
        if letter.is_alphanumeric() {
            if begins {
                words.push(Vec::new());
            }
            words.last_mut().into_iter().for_each(|word| word.extend(letter.to_lowercase()));
        }
        last = Some(letter);
    }
    if words.is_empty() {
        words.push(vec!['?']);
    }
    let first = words[0][0];
    let second = words.get(1).map(|word| word[0]);
    let all: Vec<char> = words.concat();
    let spare = "23456789abcdefghijklmnopqrstuvwxyz".chars();
    let seconds = second.into_iter().chain(all.into_iter().skip(1)).chain(spare).map(String::from);
    seconds.chain((10..).map(|number: u32| number.to_string())).map(move |second| format!("{first}{second}"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{COLORS, Marks};

    #[test]
    fn a_folder_keeps_its_mark_and_no_other_one_has_its_letters() {
        let mut marks = Marks::default();
        let mut letters = |folder: &str| marks.of(Path::new(folder)).letters;
        let given = ["/a/harbor", "/a/field-notes", "/b/fieldNotes", "/b/harbor", "/b/hz", "/c/h", "/", "/d/hz"];
        assert_eq!(given.map(&mut letters), ["ha", "fn", "fi", "hr", "hz", "h2", "?2", "h3"]);
        assert_eq!(given.map(&mut letters), ["ha", "fn", "fi", "hr", "hz", "h2", "?2", "h3"]);
    }

    #[test]
    fn every_color_is_given_before_one_comes_again() {
        let mut marks = Marks::default();
        let colors: Vec<_> = (0..COLORS + 2).map(|at| marks.of(Path::new(&format!("/{at}"))).color).collect();
        assert_eq!(colors, (0..COLORS).chain([0, 1]).collect::<Vec<_>>());
    }
}
