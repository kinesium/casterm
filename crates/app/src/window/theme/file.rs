//! A theme as its file has it. The form is Booster's own, so a theme made for one of the two works in the other: the
//! colors of the well and what lies in it, of the glass around it, of the terminal and of code. A file names only what it
//! changes of the theme it is `from`, and every chain ends at [`BASE`].

use std::collections::BTreeMap;
use std::path::Path;

use casterm_proto::paths;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::color::Color;
use crate::window::glass::Surface;

/// The one that names every color.
const BASE: &str = "deep-water";

/// The one over whose glass the air shimmers and sparks rise, where the others have water.
const EMBERS: &str = "ember";

/// Those that ship, in the order they are shown in, word for word as Booster has them.
const PRESETS: [(&str, &str); 6] = [
    ("ember", include_str!("presets/ember.json")),
    (BASE, include_str!("presets/deep-water.json")),
    ("agent-light", include_str!("presets/agent-light.json")),
    ("smoke", include_str!("presets/smoke.json")),
    ("plum", include_str!("presets/plum.json")),
    ("frost", include_str!("presets/frost.json")),
];

/// The presets Booster had before these. A theme that changes one of them changes [`BASE`] now.
const ENDED: [&str; 3] = ["tosak-dark", "tosak-dusk", "tosak-contrast"];

/// How much of the deepest ground the well has when a theme does not name it.
const WELL: f64 = 0.54;

/// Whether the desktop behind the glass is held dark, for light words on it, or light.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

/// Colors by their roles, each of which a file may leave out.
macro_rules! roles {
    ($(#[$about:meta])* $name:ident, $named:ident as $case:literal { $($role:ident),+ }) => {
        $(#[$about])*
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct $name { $(pub $role: Color),+ }

        #[derive(Clone, Copy, Debug, Default, Deserialize)]
        #[serde(default, deny_unknown_fields, rename_all = $case)]
        struct $named { $($role: Option<Color>),+ }

        impl $named {
            /// These, and those of another theme where these say nothing.
            fn or(self, other: Self) -> Self {
                Self { $($role: self.$role.or(other.$role)),+ }
            }

            fn whole(self) -> Option<$name> {
                Some($name { $($role: self.$role?),+ })
            }
        }
    };
}

roles! {
    /// The colors of the well, the island and whatever is solid.
    Colors, NamedColors as "kebab-case" {
        paper_deep, paper, paper_2, paper_3, paper_4, ink, ink_2, muted, faint, rule, rule_strong, edge, accent,
        accent_ink, focus, working, waiting, waiting_ink, idle, ok, stop, stop_ground, unsaved, git_modified,
        git_untracked
    }
}

roles! {
    /// The colors of the glass, and of what lies on it.
    Glass, NamedGlass as "kebab-case" {
        tint, light_a, light_b, ink, ink_2, muted, faint, hover, on, line, edge, card, sink, well, accent, accent_ink,
        working, waiting, waiting_text, waiting_ink, idle, ok, stop, git_modified, git_untracked
    }
}

roles! {
    Terminal, NamedTerminal as "camelCase" {
        black, red, green, yellow, blue, magenta, cyan, white, bright_black, bright_red, bright_green, bright_yellow,
        bright_blue, bright_magenta, bright_cyan, bright_white
    }
}

roles! {
    /// The colors of code.
    Syntax, NamedSyntax as "kebab-case" { keyword, string, func, r#type, comment, number }
}

/// What of the glass has the hue of the session in view, by which each color is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Turned {
    pub tint: Option<Color>,
    pub light_a: Option<Color>,
    pub light_b: Option<Color>,
    pub accent: Option<Color>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// For an editor's completion.
    #[serde(rename = "$schema")]
    _schema: Option<String>,
    name: String,
    from: Option<String>,
    #[serde(rename = "ground")]
    mode: Option<Mode>,
    #[serde(default)]
    colors: NamedColors,
    #[serde(default)]
    glass: NamedGlass,
    #[serde(default)]
    agent: Turned,
    #[serde(default)]
    terminal: NamedTerminal,
    #[serde(default)]
    syntax: NamedSyntax,
}

/// A theme with all its colors.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    /// Its file's name without `.json`, by which `config.toml` names it.
    pub id: String,
    pub name: String,
    /// Whether it is the user's own.
    pub is_own: bool,
    pub mode: Mode,
    pub colors: Colors,
    pub glass: Glass,
    pub agent: Turned,
    pub terminal: Terminal,
    pub syntax: Syntax,
    /// What is on its glass, which one has from the theme it is from.
    pub surface: Surface,
}

impl Theme {
    /// Whether the glass has the hue of the session in view.
    pub fn takes_hue(&self) -> bool {
        self.agent != Turned::default()
    }
}

/// The themes there are, those that ship first, and what is wrong with files that are none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Themes {
    pub all: Vec<Theme>,
    pub faults: Vec<String>,
}

impl Themes {
    /// Reads the user's own themes in a folder, which need not be there, beside those that ship.
    pub fn read(folder: &Path) -> Self {
        let mut faults = Vec::new();
        let mut files: BTreeMap<String, File> = BTreeMap::new();
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(id) = name.strip_suffix(".json").filter(|id| !id.is_empty() && !id.starts_with('.')) else {
                continue;
            };
            let read = if PRESETS.iter().any(|(preset, _)| *preset == id) {
                Err("a theme that ships has this name, so give the file another".into())
            } else {
                std::fs::read(entry.path()).map_err(|error| error.to_string()).and_then(|text| parsed(&text))
            };
            match read {
                Ok(file) => drop(files.insert(id.to_owned(), file)),
                Err(fault) => faults.push(format!("{name}: {fault}")),
            }
        }
        let mut own = Vec::new();
        for id in files.keys() {
            match resolved(id, &files) {
                Ok(theme) => own.push(theme),
                Err(fault) => faults.push(format!("{id}.json: {fault}")),
            }
        }
        own.sort_by_key(|theme| theme.name.to_lowercase());
        faults.sort();
        let ship = PRESETS.iter().map(|(id, _)| resolved(id, &files).expect("a theme that ships"));
        Self { all: ship.chain(own).collect(), faults }
    }

    pub fn find(&self, id: &str) -> Option<&Theme> {
        self.all.iter().find(|theme| theme.id == id)
    }
}

fn parsed(text: &[u8]) -> Result<File, String> {
    serde_json::from_slice(text).map_err(|error| error.to_string())
}

/// A theme with the colors of its whole chain.
fn resolved(id: &str, own: &BTreeMap<String, File>) -> Result<Theme, String> {
    let mut chain: Vec<File> = Vec::new();
    let mut names = vec![id.to_owned()];
    loop {
        let at = names.last().map(String::as_str).unwrap_or(BASE);
        let preset = PRESETS.iter().find(|(preset, _)| *preset == at || *preset == BASE && ENDED.contains(&at));
        let (file, is_last) = match (own.get(at), preset) {
            (Some(file), _) => (file.clone(), false),
            (None, Some((preset, text))) => (parsed(text.as_bytes())?, *preset == BASE),
            (None, None) => return Err(format!("it is from {at}, which is no theme")),
        };
        let from = file.from.clone().unwrap_or_else(|| BASE.to_owned());
        chain.push(file);
        if is_last {
            break;
        }
        if names.contains(&from) {
            return Err(format!("it goes round to {from}"));
        }
        names.push(from);
    }
    let name = chain[0].name.clone();
    let surface = if names.iter().any(|name| name == EMBERS) { Surface::Heat } else { Surface::Water };
    // What a file names counts before what the one it is from does.
    let whole = chain.into_iter().reduce(|file, from| File {
        mode: file.mode.or(from.mode),
        colors: file.colors.or(from.colors),
        glass: file.glass.or(from.glass),
        agent: Turned {
            tint: file.agent.tint.or(from.agent.tint),
            light_a: file.agent.light_a.or(from.agent.light_a),
            light_b: file.agent.light_b.or(from.agent.light_b),
            accent: file.agent.accent.or(from.agent.accent),
        },
        terminal: file.terminal.or(from.terminal),
        syntax: file.syntax.or(from.syntax),
        ..file
    });
    let all = || -> Option<Theme> {
        let file = whole?;
        let colors = file.colors.whole()?;
        let well = NamedGlass { well: Some(colors.paper_deep.at(WELL)), ..NamedGlass::default() };
        Some(Theme {
            id: id.to_owned(),
            name,
            is_own: own.contains_key(id),
            mode: file.mode.unwrap_or_default(),
            glass: file.glass.or(well).whole()?,
            agent: file.agent,
            terminal: file.terminal.or(by_roles(&colors)).whole()?,
            syntax: file.syntax.whole()?,
            surface,
            colors,
        })
    };
    all().ok_or_else(|| "it lacks a color".to_owned())
}

/// The terminal's colors, where a theme does not name them.
fn by_roles(colors: &Colors) -> NamedTerminal {
    let Colors { stop, ok, waiting, git_modified, unsaved, working, .. } = *colors;
    NamedTerminal {
        black: Some(colors.paper_3),
        red: Some(stop),
        green: Some(ok),
        yellow: Some(waiting),
        blue: Some(git_modified),
        magenta: Some(unsaved),
        cyan: Some(working),
        white: Some(colors.ink_2),
        bright_black: Some(colors.faint),
        bright_red: Some(stop),
        bright_green: Some(ok),
        bright_yellow: Some(waiting),
        bright_blue: Some(git_modified),
        bright_magenta: Some(unsaved),
        bright_cyan: Some(working),
        bright_white: Some(colors.ink),
    }
}

impl Terminal {
    /// In the order programs count them.
    pub fn in_order(&self) -> [Color; 16] {
        [
            self.black,
            self.red,
            self.green,
            self.yellow,
            self.blue,
            self.magenta,
            self.cyan,
            self.white,
            self.bright_black,
            self.bright_red,
            self.bright_green,
            self.bright_yellow,
            self.bright_blue,
            self.bright_magenta,
            self.bright_cyan,
            self.bright_white,
        ]
    }
}

/// Writes a new theme of the user's that changes nothing yet of the one it is from, and answers with its name's id.
pub fn make(folder: &Path, from: &Theme, name: &str) -> std::io::Result<String> {
    let is_taken =
        |id: &str| PRESETS.iter().any(|(preset, _)| *preset == id) || folder.join(format!("{id}.json")).exists();
    let words = name.to_lowercase();
    let words = words.split(|it: char| !it.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let plain = words.collect::<Vec<_>>().join("-");
    let plain = if plain.is_empty() { "my-theme".to_owned() } else { plain };
    let numbered = (2..).map(|number| format!("{plain}-{number}"));
    let id = std::iter::once(plain.clone()).chain(numbered).find(|id| !is_taken(id)).unwrap_or(plain);
    // Every part is there, empty, for the user to fill.
    let named = [("name", name), ("from", &from.id)].map(|(key, it)| (key.to_owned(), Value::from(it)));
    let parts = ["colors", "glass", "terminal", "syntax"].map(|part| (part.to_owned(), Value::Object(Map::new())));
    let file: Map<String, Value> = named.into_iter().chain(parts).collect();
    let text = serde_json::to_string_pretty(&file).unwrap_or_default() + "\n";
    paths::write(&folder.join(format!("{id}.json")), text)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::{BASE, Color, Mode, Themes, make};

    fn with(files: &[(&str, &str)]) -> Themes {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        Themes::read(folder.path())
    }

    #[test]
    fn a_theme_changes_only_what_it_names() {
        let themes = with(&[
            ("mine.json", r##"{"name": "Mine", "from": "ember", "colors": {"accent": "#ff0000"}}"##),
            ("deeper.json", r##"{"name": "Deeper", "from": "mine", "terminal": {"brightRed": "#00ff00"}}"##),
            ("old.json", r#"{"name": "Old", "from": "tosak-dusk"}"#),
        ]);
        assert_eq!(themes.faults, Vec::<String>::new());
        let theme = |id| themes.find(id).unwrap();
        let (ember, deeper) = (theme("ember"), theme("deeper"));
        assert_eq!(deeper.colors.accent, "#ff0000".parse::<Color>().unwrap());
        assert_eq!((deeper.colors.ink, deeper.glass), (ember.colors.ink, ember.glass));
        assert_eq!(deeper.terminal.bright_red.rgb(), [0, 255, 0]);
        // What the terminal does not name has its color from the roles of the theme itself.
        assert_eq!(deeper.terminal.black, ember.colors.paper_3);
        assert_eq!(theme("old").colors, theme(BASE).colors);
        assert!(deeper.is_own && !ember.is_own);
        assert_eq!(themes.all.last().unwrap().name, "Old", "the user's come after those that ship, by their names");
    }

    #[test]
    fn each_file_that_is_no_theme_says_why() {
        let themes = with(&[
            ("ember.json", r#"{"name": "Mine"}"#),
            ("lost.json", r#"{"name": "Lost", "from": "nowhere"}"#),
            ("one.json", r#"{"name": "One", "from": "two"}"#),
            ("typo.json", r#"{"name": "Typo", "colors": {"inc": "white"}}"#),
            ("wrong.json", r#"{"name": "Wrong", "colors": {"ink": "white"}}"#),
            ("two.json", r#"{"name": "Two", "from": "one"}"#),
            (".hidden.json", "no JSON"),
            ("notes.txt", "no theme"),
        ]);
        let whys = [
            "a theme that ships has this name",
            "from nowhere",
            "goes round to one",
            "goes round to two",
            "unknown field `inc`",
            "white is no color",
        ];
        assert_eq!(themes.faults.len(), whys.len(), "{:?}", themes.faults);
        for (fault, why) in themes.faults.iter().zip(whys) {
            assert!(fault.contains(why), "{fault}");
        }
        assert_eq!(themes.all.len(), 6);
        assert_eq!(themes.find("frost").unwrap().mode, Mode::Light);
    }

    #[test]
    fn a_new_theme_is_the_one_it_is_from() {
        let folder = tempfile::tempdir().unwrap();
        let ember = Themes::read(folder.path()).find("ember").unwrap().clone();
        let ids = ["Late Fire!", "late fire", "Ember", "火"].map(|name| make(folder.path(), &ember, name).unwrap());
        assert_eq!(ids, ["late-fire", "late-fire-2", "ember-2", "my-theme"]);
        let themes = Themes::read(folder.path());
        assert_eq!(themes.faults, Vec::<String>::new());
        let made = themes.find("late-fire").unwrap();
        assert_eq!((made.name.as_str(), made.colors, made.syntax), ("Late Fire!", ember.colors, ember.syntax));
    }
}
