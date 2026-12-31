//! How the mark of a session looks: its letters on its color, square where a state's mark is round. It is the same sign in
//! every theme, so it brings its own ground and ink, which is darker than any state and away from the hues of those.

use casterm_proto::Mark;
use gpui_kit::component::h_flex;
use gpui_kit::*;

use super::theme::Color;

/// The hues of the colors, each in a middle and in a deep tone, with how colorful the two can be.
const HUES: [(f64, f64, f64); 6] = [
    (255.0, 0.125, 0.094),
    (48.0, 0.12, 0.09),
    (180.0, 0.088, 0.066),
    (295.0, 0.15, 0.113),
    (116.0, 0.11, 0.083),
    (320.0, 0.14, 0.105),
];

pub fn hue(mark: &Mark) -> f64 {
    HUES[mark.color % HUES.len()].0
}

/// Its color as a light.
pub fn light(mark: &Mark) -> Hsla {
    Color::polar(0.76, 0.12, hue(mark)).into()
}

/// A mark as large as it stands before a name, in a line of text.
pub fn small(mark: &Mark) -> Div {
    plate(mark, size(px(20.0), px(16.0)), px(4.0), px(11.0))
}

/// A mark that stands for the session itself, with a little light from above.
pub fn tile(mark: &Mark, side: Pixels) -> Div {
    let light = linear_gradient(
        180.0,
        linear_color_stop(white().opacity(0.14), 0.0),
        linear_color_stop(white().opacity(0.0), 1.0),
    );
    let corner = side * 0.32;
    let shine = div().absolute().inset_0().rounded(corner).bg(light);
    plate(mark, size(side, side), corner, side * 0.44).relative().child(shine)
}

fn plate(mark: &Mark, size: Size<Pixels>, corner: Pixels, letters: Pixels) -> Div {
    let (hue, colorful, deep) = HUES[mark.color % HUES.len()];
    let is_deep = (mark.color / HUES.len()) % 2 == 1;
    let (ground, ink) = if is_deep {
        (Color::polar(0.35, deep, hue), Color::polar(0.89, 0.06, hue))
    } else {
        (Color::polar(0.5, colorful, hue), Color::polar(0.98, 0.012, hue))
    };
    h_flex()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .justify_center()
        .rounded(corner)
        .bg(Hsla::from(ground))
        .text_color(Hsla::from(ink))
        .text_size(letters)
        .line_height(size.height)
        .font_weight(FontWeight::BOLD)
        .child(SharedString::from(mark.letters.clone()))
}

#[cfg(test)]
mod tests {
    use casterm_proto::mark::COLORS;

    use super::{Color, HUES};

    #[test]
    fn there_are_as_many_colors_as_are_given_and_each_can_be_read() {
        assert_eq!(HUES.len() * 2, COLORS);
        for (hue, colorful, deep) in HUES {
            let middle = Color::polar(0.98, 0.012, hue).contrast(Color::polar(0.5, colorful, hue));
            let deep = Color::polar(0.89, 0.06, hue).contrast(Color::polar(0.35, deep, hue));
            assert!(middle >= 5.0 && deep >= 5.0, "{hue}: {middle:.2} and {deep:.2}");
        }
    }
}
