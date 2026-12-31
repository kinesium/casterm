//! What follows from a theme: the colors of each ground a thing can lie on, those of the kit's controls and of code, and
//! those programs in terminals get. The shares are Booster's (`frontend/src/theme/tokens.css` there).

use std::collections::BTreeMap;

use casterm_proto::terminal::Colors as TerminalColors;
use gpui_kit::*;
use serde_json::{Map, Value, json};

use super::color::Color;
use super::file::{Mode, Theme};
use super::ground::Ground;
use crate::window::config;
use crate::window::glass::tone::{STANDARD, Tone};

/// The island, which has the same black in every theme.
const ISLAND: [u8; 3] = [5, 6, 8];
/// What is laid over a bright page to make something stand out as shade.
const INK_OF_LIGHT: [u8; 3] = [16, 24, 36];

/// Words on a ground: what is read, what goes with it, what is quiet, and hints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks<C> {
    pub text: C,
    pub soft: C,
    pub faint: C,
    pub hint: C,
}

/// The color of a state as a mark has it, and as words have it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp<C> {
    pub light: C,
    pub ink: C,
}

/// Something that lies on a ground as a thing of its own, such as a card: at rest, and lit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plate<C> {
    pub rest: C,
    pub lit: C,
}

/// The colors of what lies on one ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette<C> {
    /// Whether words are light on it.
    pub dark: bool,
    pub ink: Inks<C>,
    /// The place the user is at, and the main thing to do, with what is written on it.
    pub accent: C,
    pub on_accent: C,
    pub asks: Lamp<C>,
    /// What is written on the color of what asks.
    pub on_asks: C,
    pub works: Lamp<C>,
    pub done: Lamp<C>,
    pub failed: Lamp<C>,
    pub idle: C,
    pub modified: C,
    pub untracked: C,
    pub unsaved: C,
    /// These lie over it: what is under the pointer, what is chosen, a line between things and a stronger one, the edge of
    /// what can be written into, and a hollow.
    pub hover: C,
    pub select: C,
    pub line: C,
    pub rule: C,
    pub edge: C,
    pub hollow: C,
    pub card: Plate<C>,
    /// Holds several things, so it is calmer than a card.
    pub sheet: C,
    /// What stays in place while something scrolls below it, which is solid.
    pub over: C,
}

pub type Tones = Palette<Hsla>;

/// The colors of the window's own ground, below everything.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    /// What the theme makes of what lies behind the window, as one color over it.
    pub tone: Color,
    /// The ground where nothing behind it shows.
    pub plain: Color,
    /// The lights in two corners: above at the left, and below at the right.
    pub lights: [Color; 2],
}

/// Everything the window wears.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub theme: Theme,
    pub backdrop: Backdrop,
    /// What the panes lie in: smoked glass for terminals and code, and for pages, which are light in a light theme.
    pub well: Hsla,
    pub page: Hsla,
    /// As dark as the well, with nothing showing through.
    pub solid: Hsla,
    /// What floats over everything is a piece of the window's glass, a little lighter, above and below.
    pub floats: [Hsla; 2],
    pub terminal: TerminalColors,
    grounds: [Tones; Ground::COUNT],
}

impl Global for Look {}

impl Look {
    /// What a theme looks like when `through` of what is behind the window shows, from 0 to 1. `hue` is that of the session
    /// in view, which some themes give to the glass.
    pub fn of(theme: &Theme, through: f64, hue: Option<f64>) -> Self {
        let theme = turned(theme, hue);
        let on = |ground| palette(&theme, ground).map(Hsla::from);
        let tone = Tone::new(theme.mode, theme.glass.tint, through).over();
        let plain = theme.glass.tint.over(plain(theme.mode));
        let well = well(&theme, through);
        let page = if theme.mode == Mode::Light { Color::WHITE.at(0.42) } else { well };
        let floats = floats(&theme);
        Self {
            backdrop: Backdrop { tone, plain, lights: [theme.glass.light_a, theme.glass.light_b] },
            well: well.into(),
            page: page.into(),
            solid: well.over(tone.over(usually_behind(theme.mode))).into(),
            floats: floats.map(Into::into),
            terminal: terminal_colors(&theme),
            grounds: Ground::ALL.map(on),
            theme,
        }
    }

    pub fn tones(&self, ground: Ground) -> &Tones {
        &self.grounds[ground as usize]
    }

    /// The kit's own theme, which it has one of. Its controls are those of pages, and its code that of the well.
    pub fn of_kit(&self, config: &config::Window) -> Value {
        json!({
            "name": self.theme.name,
            "mode": if self.theme.mode == Mode::Dark { "dark" } else { "light" },
            "font.size": config.interface_size,
            "mono_font.family": config.font,
            "mono_font.size": config.font_size,
            "radius": 8,
            "radius.lg": 15,
            "colors": controls(&self.theme),
            "highlight": code(&self.theme),
        })
    }
}

impl Look {
    /// What the page of remote control has for the same things, by its names (`page.css`). It has no window's glass to lie
    /// in, so its ground is the theme's plain one with the lights of its corners in it.
    pub fn of_page(&self) -> BTreeMap<String, String> {
        let theme = &self.theme;
        let (glass, page) = (palette(theme, Ground::Glass), palette(theme, Ground::Page));
        let [above, below] = self.backdrop.lights.map(|light| light.over(self.backdrop.plain));
        let sheet = if page.dark { theme.colors.paper_deep.at(0.62) } else { Color::WHITE.at(0.5) };
        let (sheet_above, sheet_below) = (sheet.over(above), sheet.over(below));
        let falls = |from: Color, to: Color| format!("linear-gradient({}, {})", from.hex(), to.hex());
        let lit = if page.dark {
            falls(Color::WHITE.at(0.16).over(above), Color::WHITE.at(0.09).over(above))
        } else {
            falls(Color::WHITE, Color::WHITE.at(0.86).over(above))
        };
        let (island, on_island) = (Color::of_screen(ISLAND), palette(theme, Ground::Island));
        let named = [
            ("sky", above.hex()),
            ("foot", below.hex()),
            ("shade", falls(glass.card.rest, glass.card.rest.faded(0.7))),
            ("lit", lit),
            ("page", falls(sheet_above, sheet_below)),
            ("page-top", sheet_above.hex()),
            ("page-foot", sheet_below.hex()),
            ("island", falls(island, island)),
            ("island-ink", on_island.ink.text.hex()),
            ("island-soft", on_island.ink.soft.hex()),
            ("island-label", on_island.ink.faint.hex()),
            ("island-over", on_island.hover.hex()),
            ("island-more", on_island.select.hex()),
            ("island-line", on_island.line.hex()),
            ("island-working", on_island.works.light.hex()),
            ("island-done", on_island.done.light.hex()),
            ("island-failed", on_island.failed.light.hex()),
            ("ink", page.ink.text.hex()),
            ("soft", page.ink.soft.hex()),
            ("label", page.ink.faint.hex()),
            ("cool", glass.ink.text.hex()),
            ("cool-soft", glass.ink.soft.hex()),
            ("cool-label", glass.ink.faint.hex()),
            ("blocked", page.asks.light.hex()),
            ("blocked-ink", page.asks.ink.hex()),
            ("working", page.works.light.hex()),
            ("done", page.done.light.hex()),
            ("failed", page.failed.light.hex()),
            ("over", page.hover.hex()),
            ("over-more", page.select.hex()),
            // On the phone it lies on cards too, where white would not show.
            ("well", if page.dark { page.hollow } else { page.hover }.hex()),
            ("line", page.line.hex()),
            ("plus", page.done.ink.hex()),
            ("minus", page.failed.ink.hex()),
            ("change", page.modified.hex()),
            ("yes", falls(page.asks.light, page.asks.light)),
            ("yes-ink", page.on_asks.hex()),
        ];
        named.map(|(name, color)| (name.to_owned(), color)).into()
    }
}

/// A theme some of whose glass has the hue of the session in view.
fn turned(theme: &Theme, hue: Option<f64>) -> Theme {
    let mut theme = theme.clone();
    if let Some(hue) = hue {
        let Theme { glass, agent, .. } = &mut theme;
        let roles = [
            (&mut glass.tint, agent.tint),
            (&mut glass.light_a, agent.light_a),
            (&mut glass.light_b, agent.light_b),
            (&mut glass.accent, agent.accent),
        ];
        roles
            .into_iter()
            .filter_map(|(role, turns)| Some((role, turns?)))
            .for_each(|(role, it)| *role = it.turned(hue));
    }
    theme
}

/// The ground of a window behind which nothing shows, before the theme's tint is on it.
fn plain(mode: Mode) -> Color {
    match mode {
        Mode::Dark => Color::gray(0.22),
        Mode::Light => Color::polar(0.92, 0.012, 245.0),
    }
}

/// The well for how much shows through: solid at none, the theme's own at the standard, and with two thirds of its smoke
/// at all. In a light theme it gets no clearer than its own, since the bright glass under it would make it gray.
fn well(theme: &Theme, through: f64) -> Color {
    let (own, solid) = (theme.glass.well, theme.colors.paper_deep);
    let more = through / STANDARD - 1.0;
    match theme.mode {
        _ if more < 0.0 => solid.mixed(own, 1.0 + more),
        Mode::Dark => own.faded(1.0 - more / 3.0),
        Mode::Light => own,
    }
}

/// About what there is behind a window, for what has to look like the glass and let nothing through.
fn usually_behind(mode: Mode) -> Color {
    Color::gray(if mode == Mode::Dark { 0.35 } else { 0.85 })
}

/// What floats has the window's glass without what is behind the window, which only the system can see, and some light of
/// its own.
fn floats(theme: &Theme) -> [Color; 2] {
    let ground = theme.glass.tint.over(plain(theme.mode));
    let light = if theme.mode == Mode::Dark { [0.12, 0.07] } else { [0.86, 0.6] };
    light.map(|share| Color::WHITE.at(share).over(ground))
}

fn palette(theme: &Theme, ground: Ground) -> Palette<Color> {
    let (colors, glass) = (&theme.colors, &theme.glass);
    let is_bright = theme.mode == Mode::Light && matches!(ground, Ground::Glass | Ground::Page);
    let has_glass = ground == Ground::Glass || is_bright;
    let ink = if has_glass {
        Inks { text: glass.ink, soft: glass.ink_2, faint: glass.muted, hint: glass.faint }
    } else {
        Inks { text: colors.ink, soft: colors.ink_2, faint: colors.muted, hint: colors.faint }
    };
    let own = |color: Color| Lamp { light: color, ink: color };
    let (over, shade) = (|share| ink.text.at(share), |share| Color::of_screen(INK_OF_LIGHT).at(share));
    let words = Palette {
        dark: !is_bright,
        ink,
        accent: colors.accent,
        on_accent: colors.accent_ink,
        asks: own(colors.waiting),
        on_asks: colors.waiting_ink,
        works: own(colors.working),
        done: own(colors.ok),
        failed: own(colors.stop),
        idle: colors.idle,
        modified: colors.git_modified,
        untracked: colors.git_untracked,
        unsaved: colors.unsaved,
        hover: over(0.09),
        select: over(0.13),
        line: over(0.09),
        rule: over(0.22),
        edge: colors.edge,
        hollow: colors.paper_deep.at(0.45),
        card: Plate { rest: over(0.075), lit: over(0.12) },
        sheet: over(0.055),
        over: colors.paper_2,
    };
    let words = if has_glass {
        Palette {
            accent: glass.accent,
            on_accent: glass.accent_ink,
            asks: Lamp { light: glass.waiting, ink: glass.waiting_text },
            on_asks: glass.waiting_ink,
            works: own(glass.working),
            done: own(glass.ok),
            failed: own(glass.stop),
            idle: glass.idle,
            modified: glass.git_modified,
            untracked: glass.git_untracked,
            unsaved: if is_bright { colors.unsaved.mixed(Color::BLACK, 0.35) } else { colors.unsaved },
            hover: glass.hover,
            select: glass.on,
            line: glass.line.faded(0.6),
            rule: glass.line,
            edge: glass.edge,
            hollow: glass.sink,
            card: Plate { rest: glass.card, lit: glass.on },
            sheet: glass.card,
            over: floats(theme)[1],
            ..words
        }
    } else {
        words
    };
    match ground {
        Ground::Glass | Ground::Well => words,
        Ground::Page if is_bright => Palette {
            hover: shade(0.06),
            select: shade(0.1),
            line: shade(0.09),
            rule: shade(0.22),
            hollow: Color::WHITE.at(0.62),
            card: Plate { rest: Color::WHITE.at(0.72), lit: Color::WHITE.at(0.95) },
            sheet: Color::WHITE.at(0.66),
            over: Color::polar(0.905, 0.004, 245.0),
            ..words
        },
        Ground::Page => words,
        Ground::Island => Palette {
            hover: over(0.08),
            select: over(0.14),
            hollow: over(0.05),
            over: Color::of_screen(ISLAND),
            ..words
        },
    }
}

impl<C: Copy> Palette<C> {
    fn map<D>(self, to: impl Fn(C) -> D) -> Palette<D> {
        let lamp = |lamp: Lamp<C>| Lamp { light: to(lamp.light), ink: to(lamp.ink) };
        Palette {
            dark: self.dark,
            ink: Inks {
                text: to(self.ink.text),
                soft: to(self.ink.soft),
                faint: to(self.ink.faint),
                hint: to(self.ink.hint),
            },
            accent: to(self.accent),
            on_accent: to(self.on_accent),
            asks: lamp(self.asks),
            on_asks: to(self.on_asks),
            works: lamp(self.works),
            done: lamp(self.done),
            failed: lamp(self.failed),
            idle: to(self.idle),
            modified: to(self.modified),
            untracked: to(self.untracked),
            unsaved: to(self.unsaved),
            hover: to(self.hover),
            select: to(self.select),
            line: to(self.line),
            rule: to(self.rule),
            edge: to(self.edge),
            hollow: to(self.hollow),
            card: Plate { rest: to(self.card.rest), lit: to(self.card.lit) },
            sheet: to(self.sheet),
            over: to(self.over),
        }
    }
}

/// The black of the island.
pub fn island() -> Hsla {
    Color::of_screen(ISLAND).into()
}

/// What programs may ask for. The glass lies below their text, so they are told of the smoke that is on it.
fn terminal_colors(theme: &Theme) -> TerminalColors {
    let colors = &theme.colors;
    TerminalColors {
        foreground: colors.ink.rgb(),
        background: colors.paper_deep.rgb(),
        cursor: colors.accent.rgb(),
        ansi: theme.terminal.in_order().map(Color::rgb),
        dark: true,
    }
}

/// The colors of the kit's surfaces and controls that do not follow from others by its own rules.
fn controls(theme: &Theme) -> Value {
    let page = palette(theme, Ground::Page);
    let float = floats(theme)[1];
    // What shows on a dark ground and on a bright one, since code is dark in every theme.
    let marked = if page.dark { page.accent.at(0.24) } else { theme.colors.accent.at(0.42) };
    let caret = if page.dark { page.accent } else { Color::polar(0.6, 0.19, 255.0) };
    let clear = page.ink.text.at(0.0);
    let colors = [
        // The kit lays it over the whole window, which has a ground of its own.
        ("background", float.at(0.0)),
        // Its diffs have this one alone, and lie in the well. Whatever is on a page is given its own.
        ("foreground", theme.colors.ink),
        ("border", page.line),
        ("input.border", page.rule),
        ("muted.background", page.hover),
        // Also what stands in a field before one types, which may lie in the well or on the island.
        ("muted.foreground", if page.dark { page.ink.faint } else { Color::polar(0.56, 0.012, 250.0) }),
        ("primary.background", page.accent),
        ("primary.foreground", page.on_accent),
        ("button.foreground", page.ink.text),
        ("secondary.foreground", page.ink.text),
        ("secondary.background", page.ink.text.at(0.11)),
        ("secondary.hover.background", page.ink.text.at(0.17)),
        ("secondary.active.background", page.ink.text.at(0.22)),
        ("accent.background", palette(theme, Ground::Glass).select),
        ("accent.foreground", theme.glass.ink),
        ("popover.background", float),
        ("popover.foreground", theme.glass.ink),
        ("caret", caret),
        ("selection.background", marked),
        ("info.background", page.works.ink),
        ("warning.background", page.asks.ink),
        ("success.background", page.done.ink),
        ("danger.background", page.failed.ink),
        ("link", page.modified),
        ("ring", page.accent.at(0.7)),
        ("drop_target.background", page.accent.at(0.16)),
        ("list.background", clear),
        ("list.active.background", page.select),
        ("list.hover.background", page.hover),
        ("table.background", clear),
        ("table.head.background", clear),
        ("table.head.foreground", page.ink.faint),
        ("table.even.background", clear),
        ("table.hover.background", page.hover),
        ("table.active.background", page.select),
        ("table.active.border", page.accent.at(0.6)),
        ("table.row.border", page.line.faded(0.7)),
        ("scrollbar.background", clear),
        ("scrollbar.thumb.background", page.ink.text.at(0.2)),
        ("scrollbar.thumb.hover.background", page.ink.text.at(0.34)),
        ("overlay", Color::of_screen([4, 8, 12]).at(0.46)),
        ("base.red", page.failed.ink),
        ("base.green", page.done.ink),
        ("base.yellow", page.asks.ink),
        ("base.blue", page.modified),
        ("base.magenta", page.unsaved),
        ("base.cyan", page.works.ink),
    ];
    colors.into_iter().map(|(name, color)| (name.to_owned(), json!(color.hex()))).collect::<Map<_, _>>().into()
}

/// The colors of code, which lies in the well.
fn code(theme: &Theme) -> Value {
    let (well, syntax) = (palette(theme, Ground::Well), &theme.syntax);
    let mut colors: Map<String, Value> = [
        ("editor.foreground", well.ink.text),
        ("editor.background", well.ink.text.at(0.0)),
        // The well shows through it as through the rest of the pane.
        ("editor.gutter.background", well.ink.text.at(0.0)),
        ("editor.active_line.background", well.ink.text.at(0.045)),
        ("editor.line_number", well.ink.hint),
        ("editor.active_line_number", well.ink.soft),
        ("editor.invisible", well.ink.hint.at(0.5)),
        ("conflict", well.failed.ink),
        ("created", well.done.ink),
        ("deleted", well.failed.ink),
        ("modified", well.modified),
        ("renamed", well.works.ink),
        ("error", well.failed.ink),
        ("warning", well.asks.ink),
        ("info", well.works.ink),
        ("hint", syntax.r#type),
        ("success", well.done.ink),
        ("hidden", well.ink.hint),
        ("ignored", well.ink.hint),
        ("predictive", well.ink.hint),
        ("unreachable", well.ink.hint),
    ]
    .map(|(name, color)| (name.to_owned(), json!(color.hex())))
    .into_iter()
    .collect();
    let of_syntax: Map<String, Value> = [
        (well.ink.text, &["embedded", "property", "variable"][..]),
        (well.ink.soft, &["operator", "punctuation", "punctuation.bracket", "punctuation.delimiter"]),
        (syntax.comment, &["comment", "comment.doc"]),
        (syntax.keyword, &["keyword", "tag", "variable.special"]),
        (well.accent, &["title"]),
        (syntax.func, &["function", "link_text"]),
        (syntax.string, &["string", "text.literal"]),
        (syntax.r#type, &["attribute", "constructor", "type"]),
        (syntax.number, &["boolean", "constant", "number"]),
        (well.works.ink, &["link_uri", "string.escape", "string.regex", "string.special", "string.special.symbol"]),
    ]
    .iter()
    .flat_map(|(color, names)| names.iter().map(move |name| (*name, color.hex())))
    .map(|(name, color)| {
        let style = match name {
            "comment" | "comment.doc" | "link_uri" => json!({ "color": color, "font_style": "italic" }),
            "title" => json!({ "color": color, "font_weight": 600 }),
            _ => json!({ "color": color }),
        };
        (name.to_owned(), style)
    })
    .collect();
    colors.insert("syntax".into(), of_syntax.into());
    colors.into()
}

#[cfg(test)]
mod tests {
    use super::{Color, Ground, ISLAND, Look, Mode, STANDARD, TerminalColors, Theme, Tone, config, palette, well};
    use crate::window::theme::Themes;

    fn ship() -> Vec<Theme> {
        Themes::read(std::path::Path::new("/nowhere")).all
    }

    /// What can lie behind a word on a theme's glass: black, white and strong colors in its tone, with each of its lights
    /// at its brightest and away.
    fn grounds(theme: &Theme, through: f64) -> Vec<Color> {
        let tone = Tone::new(theme.mode, theme.glass.tint, through).over();
        let part = |step: u32| [0u8, 128, 255][step as usize % 3];
        let behind = (0..27).map(|step| Color::of_screen([part(step), part(step / 3), part(step / 9)]));
        let held = behind.map(|behind| tone.over(behind));
        held.flat_map(|held| [held, theme.glass.light_a.over(held), theme.glass.light_b.over(held)]).collect()
    }

    /// The least contrast of each of a ground's words over any desktop, at rest, under the pointer and on what is chosen.
    fn least(theme: &Theme, ground: Ground, through: f64) -> Vec<(String, f64)> {
        let look = Look::of(theme, through, None);
        let tones = palette(&look.theme, ground);
        let below = match ground {
            Ground::Glass => None,
            Ground::Well => Some(well(theme, through)),
            Ground::Page if theme.mode == Mode::Light => Some(Color::WHITE.at(0.42)),
            Ground::Page => Some(well(theme, through)),
            Ground::Island => Some(Color::of_screen(ISLAND)),
        };
        let words = [
            ("text", tones.ink.text),
            ("what goes with it", tones.ink.soft),
            ("what is quiet", tones.ink.faint),
            ("a hint", tones.ink.hint),
            ("the accent", tones.accent),
            ("what asks", tones.asks.ink),
            ("what is done", tones.done.ink),
            ("what failed", tones.failed.ink),
            ("what changed", tones.modified),
            ("what is new", tones.untracked),
        ];
        let grounds: Vec<Color> =
            grounds(theme, through).iter().map(|it| below.map_or(*it, |below| below.over(*it))).collect();
        let mut all = Vec::new();
        for (name, ink) in words {
            for (place, plate) in
                [("", None), (" under the pointer", Some(tones.hover)), (" chosen", Some(tones.select))]
            {
                // A hint on something lit is written as what is quiet.
                if name == "a hint" && plate.is_some() {
                    continue;
                }
                let on = grounds.iter().map(|ground| plate.map_or(*ground, |plate| plate.over(*ground)));
                let contrast = on.map(|ground| ink.over(ground).contrast(ground)).fold(f64::MAX, f64::min);
                all.push((format!("{name}{place}"), contrast));
            }
        }
        all
    }

    #[test]
    fn words_can_be_read_over_any_desktop() {
        for theme in ship() {
            // More than the standard is the user's choice, whose cost the setting tells: a word keeps what a large one needs.
            for (through, word, lit) in
                [(0.0, 4.4, 3.9), (STANDARD / 2.0, 4.4, 3.9), (STANDARD, 4.4, 3.9), (1.0, 3.0, 0.0)]
            {
                for ground in Ground::ALL {
                    for (what, contrast) in least(&theme, ground, through) {
                        let least = if what.ends_with("pointer") || what.ends_with("chosen") { lit } else { word };
                        assert!(
                            contrast >= least,
                            "{what} on {ground:?} in {} at {through} is {contrast:.2}:1",
                            theme.id
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn code_can_be_read_over_any_desktop() {
        for theme in ship() {
            for ground in grounds(&theme, STANDARD).into_iter().map(|ground| well(&theme, STANDARD).over(ground)) {
                let syntax = theme.syntax;
                for color in [syntax.keyword, syntax.string, syntax.func, syntax.r#type, syntax.comment, syntax.number]
                {
                    assert!(color.contrast(ground) >= 4.4, "{} {}", theme.id, color.contrast(ground));
                }
            }
        }
    }

    #[test]
    fn programs_are_told_the_usual_theme_until_a_window_opens() {
        let themes = Themes::read(std::path::Path::new("/nowhere"));
        let look = Look::of(themes.find(&config::Window::default().theme).unwrap(), STANDARD, None);
        assert_eq!(look.terminal, TerminalColors::default());
    }

    #[test]
    fn the_page_of_remote_control_has_the_usual_themes_until_a_window_opens() {
        let page = include_str!("../../../../server/web/page.css");
        let themes = Themes::read(std::path::Path::new("/nowhere"));
        let usual = config::Window::default();
        for name in [&usual.theme, &usual.light_theme] {
            for (color, value) in Look::of(themes.find(name).unwrap(), STANDARD, None).of_page() {
                assert!(page.contains(&format!("--{color}: {value};")), "--{color}: {value}; of {name}");
            }
        }
    }

    #[test]
    fn the_glass_takes_the_hue_of_the_session_only_where_a_theme_says_so() {
        let themes = Themes::read(std::path::Path::new("/nowhere"));
        let look = |id: &str, hue| Look::of(themes.find(id).unwrap(), STANDARD, hue);
        assert_eq!(look("ember", Some(120.0)), look("ember", None));
        assert_ne!(look("agent-light", Some(120.0)).backdrop, look("agent-light", None).backdrop);
        // Without a session it is the theme it is from.
        assert_eq!(look("agent-light", None).backdrop, look("smoke", None).backdrop);
    }
}
