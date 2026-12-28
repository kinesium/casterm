//! The colors that programs give to what they write, as terminals understand them.

use std::ops::Range;

/// How a part of a line looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ink {
    pub color: Option<Color>,
    pub ground: Option<Color>,
    pub is_bold: bool,
    pub is_faint: bool,
    pub is_italic: bool,
    pub is_underlined: bool,
    /// Whether its color and its ground change places.
    pub is_inverse: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Color {
    /// One of the 16 that a terminal's theme has.
    Named(u8),
    Rgb([u8; 3]),
}

/// The parts of a line that a program gave a look.
pub type Parts = Vec<(Range<usize>, Ink)>;

/// How far apart the stops of a terminal's tabs are.
const TAB: usize = 8;

/// A line as a terminal would have it in the end, with its colors. `ink` is what the line before it left on.
pub fn painted(line: &str, ink: &mut Ink) -> (String, Parts) {
    let (mut text, mut parts) = (String::with_capacity(line.len()), Parts::new());
    let mut chars = line.trim_end_matches(['\r', '\n']).chars();
    while let Some(char) = chars.next() {
        let start = text.len();
        match char {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    let mut parameters = String::new();
                    // A sequence ends with the first character that is no parameter.
                    let end = chars.by_ref().find(|char| {
                        let is_end = ('@'..='~').contains(char);
                        if !is_end {
                            parameters.push(*char);
                        }
                        is_end
                    });
                    if end == Some('m') {
                        ink.set(&parameters);
                    }
                }
                // A title or a link, which ends with a bell or with another sequence.
                Some(']') => {
                    if chars.by_ref().find(|char| matches!(char, '\u{7}' | '\u{1b}')) == Some('\u{1b}') {
                        chars.next();
                    }
                }
                // Another set of letters, whose name is one more.
                Some('(' | ')') => drop(chars.next()),
                _ => {}
            },
            // What comes now is written over what there was.
            '\r' => {
                text.clear();
                parts.clear();
            }
            '\t' => text.extend(std::iter::repeat_n(' ', TAB - text.chars().count() % TAB)),
            char if char.is_control() => {}
            char => text.push(char),
        }
        if text.len() > start && *ink != Ink::default() {
            match parts.last_mut() {
                Some((range, last)) if range.end == start && *last == *ink => range.end = text.len(),
                _ => parts.push((start..text.len(), *ink)),
            }
        }
    }
    (text, parts)
}

impl Ink {
    /// Takes in what a program says of its next letters, such as `1;31`.
    fn set(&mut self, parameters: &str) {
        let mut rest = parameters.split(';');
        while let Some(parameter) = rest.next() {
            // A color may be in one parameter, with colons, or go over several.
            let mut within = parameter.split(':').filter(|part| !part.is_empty()).map(|part| part.parse().unwrap_or(0));
            let code: u16 = within.next().unwrap_or(0);
            let mut color = || {
                if parameter.contains(':') {
                    return color_of(&within.by_ref().collect::<Vec<_>>());
                }
                let mut next = || rest.next().and_then(|part| part.parse().ok()).unwrap_or(0);
                match next() {
                    5 => color_of(&[5, next()]),
                    2 => color_of(&[2, next(), next(), next()]),
                    _ => None,
                }
            };
            match code {
                0 => *self = Self::default(),
                1 => self.is_bold = true,
                2 => self.is_faint = true,
                3 => self.is_italic = true,
                4 => self.is_underlined = true,
                7 => self.is_inverse = true,
                22 => (self.is_bold, self.is_faint) = (false, false),
                23 => self.is_italic = false,
                24 => self.is_underlined = false,
                27 => self.is_inverse = false,
                30..=37 => self.color = Some(Color::Named((code - 30) as u8)),
                38 => self.color = color(),
                39 => self.color = None,
                40..=47 => self.ground = Some(Color::Named((code - 40) as u8)),
                48 => self.ground = color(),
                49 => self.ground = None,
                90..=97 => self.color = Some(Color::Named((code - 90 + 8) as u8)),
                100..=107 => self.ground = Some(Color::Named((code - 100 + 8) as u8)),
                _ => {}
            }
        }
    }
}

/// A color by its place among 256, or by its parts, which may come after the name of a space of colors.
fn color_of(of: &[u16]) -> Option<Color> {
    let part = |value: u16| u8::try_from(value).unwrap_or(255);
    match *of {
        [5, index @ ..16] => Some(Color::Named(index as u8)),
        [5, index @ 16..232] => {
            let level = |of: u16| if of == 0 { 0 } else { part(55 + of * 40) };
            let index = index - 16;
            Some(Color::Rgb([level(index / 36), level(index / 6 % 6), level(index % 6)]))
        }
        [5, index] => Some(Color::Rgb([part(8 + (index.min(255) - 232) * 10); 3])),
        [2, .., red, green, blue] => Some(Color::Rgb([part(red), part(green), part(blue)])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Color, Ink, Parts, painted};

    fn lines(text: &str) -> Vec<(String, Parts)> {
        let mut ink = Ink::default();
        text.lines().map(|line| painted(line, &mut ink)).collect()
    }

    #[test]
    fn a_line_is_as_a_terminal_has_it_in_the_end() {
        let text = |line: &str| painted(line, &mut Ink::default()).0;
        assert_eq!(text("loading 10%\rloading 100%\r\n"), "loading 100%");
        assert_eq!(text("\r\u{1b}[Kweb-1 exited"), "web-1 exited");
        assert_eq!(text("a\tb\u{7}"), "a       b");
        assert_eq!(text("\u{1b}]8;;https://a.io\u{1b}\\a link\u{1b}]8;;\u{7} \u{1b}(Bend"), "a link end");
        assert_eq!(text("\u{1b}[2J\u{1b}[1;1Hcaf\u{e9}"), "caf\u{e9}");
    }

    #[test]
    fn colors_hold_until_they_are_taken_back() {
        let red = Ink { color: Some(Color::Named(1)), ..Ink::default() };
        let drawn = lines("\u{1b}[31mbad\u{1b}[0m fine\n\u{1b}[1;31mfrom here\nto here\u{1b}[22;39m no more");
        assert_eq!(drawn[0], ("bad fine".into(), vec![(0..3, red)]));
        let bold = Ink { is_bold: true, ..red };
        assert_eq!(drawn[1], ("from here".into(), vec![(0..9, bold)]));
        assert_eq!(drawn[2], ("to here no more".into(), vec![(0..7, bold)]));
    }

    #[test]
    fn a_color_may_be_any_of_a_terminals() {
        let color = |code: &str| lines(&format!("\u{1b}[{code}mx"))[0].1[0].1.color;
        assert_eq!(color("38;5;208"), Some(Color::Rgb([255, 135, 0])));
        assert_eq!(color("38;5;9"), Some(Color::Named(9)));
        assert_eq!(color("38;5;244"), Some(Color::Rgb([128; 3])));
        assert_eq!(color("38;2;1;2;300"), Some(Color::Rgb([1, 2, 255])));
        assert_eq!(color("38:2::1:2:3"), Some(Color::Rgb([1, 2, 3])));
        assert_eq!(color("38:2:1:2:3"), Some(Color::Rgb([1, 2, 3])));
        assert_eq!(color("95"), Some(Color::Named(13)));
        let ink = lines("\u{1b}[38;5;1;4;48;2;0;0;9mx")[0].1[0].1;
        assert_eq!((ink.color, ink.is_underlined), (Some(Color::Named(1)), true));
        assert_eq!(ink.ground, Some(Color::Rgb([0, 0, 9])));
    }
}
