//! The window's part of `config.toml`; the daemon reads its own.

use std::collections::BTreeMap;

use casterm_proto::paths;
use serde::Deserialize;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    pub window: Window,
    /// Key chords and the actions they run, over the built-in ones. An empty action frees a chord.
    pub keys: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Window {
    pub appearance: Appearance,
    pub theme: String,
    pub light_theme: String,
    /// How much of what lies behind the window shows through its glass, from 0 to 100.
    pub transparency: u8,
    /// How soft that is, and how much it bends, both from 0 to 100.
    pub blur: u8,
    pub refraction: u8,
    /// Whether what is on the glass moves: its water, or the sparks over embers.
    pub moving_glass: bool,
    /// The font of terminals and code.
    pub font: String,
    pub font_size: f32,
    /// The size of everything else's text.
    pub interface_size: f32,
    /// A line's height, as a share of the font's size.
    pub line_height: f32,
    /// Which Option key is Alt in terminals, rather than typing special characters.
    pub option_as_alt: OptionAsAlt,
    /// Whether links to websites open in Casterm's browser rather than the system's.
    pub open_links: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "toml::Value")]
pub enum OptionAsAlt {
    Both,
    Left,
    Right,
    Neither,
}

impl TryFrom<toml::Value> for OptionAsAlt {
    type Error = &'static str;

    fn try_from(written: toml::Value) -> Result<Self, Self::Error> {
        match (written.as_bool(), written.as_str()) {
            (Some(true), _) => Ok(Self::Both),
            (Some(false), _) => Ok(Self::Neither),
            (_, Some("left")) => Ok(Self::Left),
            (_, Some("right")) => Ok(Self::Right),
            _ => Err(r#"option-as-alt is true, false, "left" or "right""#),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    Dark,
    Light,
    #[default]
    System,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            theme: "ember".into(),
            light_theme: "frost".into(),
            transparency: 50,
            blur: 65,
            refraction: 50,
            moving_glass: true,
            font: "CommitMono".into(),
            font_size: 12.5,
            interface_size: 13.0,
            line_height: 1.6,
            option_as_alt: OptionAsAlt::Both,
            open_links: true,
        }
    }
}

impl Config {
    pub fn load() -> Result<Self, String> {
        match std::fs::read_to_string(paths::config()) {
            Ok(text) => toml::from_str(&text).map_err(|error| format!("config.toml: {error}")),
            Err(_) => Ok(Self::default()),
        }
    }
}

impl gpui_kit::Global for Config {}

/// What `config.toml` starts as when the user first opens it.
pub const TEMPLATE: &str = r##"# Casterm's settings. Everything here is optional; a change shows as soon as the file is saved.

# These and [remote] count once the daemon starts again, as with `casterm upgrade`, which ends no program:
# shell = "/bin/zsh"
# scrollback = 10000
# agent = "castro"               # what a new agent tab runs

[window]
# appearance = "dark"            # dark, light or system
# theme = "ember"                # the dark one; Appearance, in Find anything (cmd-k), shows them all
# light-theme = "frost"
# transparency = 50              # how much of what is behind the window shows through its glass, from 0 to 100
# blur = 65                      # how soft that is
# refraction = 50                # how much it bends, as under water
# moving-glass = true            # water, or the sparks over embers, move on the glass
# font = "CommitMono"
# font-size = 12.5
# interface-size = 13
# line-height = 1.6
# option-as-alt = true           # or "left" or "right", and the other one types special characters
# open-links = true              # websites open in Casterm's browser

# Chords and actions; Find anything (cmd-k) lists the actions and their chords.
[keys]
# "cmd-shift-g" = "open-git"

# [remote]
# bind = "192.168.1.5:7717"      # where remote control listens, rather than at Tailscale's address
"##;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn each_setting_of_the_template_is_where_it_is_read_once_it_is_no_comment() {
        let is_setting = |line: &&str| line.starts_with('[') || line.contains(" = ");
        let lines = TEMPLATE.lines().map(|line| line.strip_prefix("# ").unwrap_or(line)).filter(is_setting);
        let settings = lines.collect::<Vec<_>>().join("\n");
        let table: toml::Table = toml::from_str(&settings).unwrap();
        let names: BTreeSet<_> = table.keys().map(String::as_str).collect();
        assert_eq!(names, BTreeSet::from(["shell", "scrollback", "agent", "window", "keys", "remote"]));
        assert_eq!(toml::from_str::<Config>(&settings).unwrap().keys.len(), 1);
    }

    #[test]
    fn either_option_key_may_be_alt_alone() {
        let read = |written: &str| {
            let read = toml::from_str::<Config>(&format!("[window]\noption-as-alt = {written}"));
            read.map(|config| config.window.option_as_alt).map_err(|error| error.message().to_owned())
        };
        assert_eq!([read("true"), read("false")], [Ok(OptionAsAlt::Both), Ok(OptionAsAlt::Neither)]);
        assert_eq!([read("\"left\""), read("\"right\"")], [Ok(OptionAsAlt::Left), Ok(OptionAsAlt::Right)]);
        assert!(read("\"both\"").unwrap_err().contains("\"left\" or \"right\""));
    }
}
