//! What a program knows of the terminal it runs in: its size and its colors.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
    /// A cell's size in device pixels, which programs that draw images ask for; 0 from a client that does not know it.
    pub cell: (u16, u16),
}

/// The theme's colors, which programs can ask for, as red, green and blue.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Colors {
    pub foreground: [u8; 3],
    pub background: [u8; 3],
    pub cursor: [u8; 3],
    /// The 16 ANSI colors.
    pub ansi: [[u8; 3]; 16],
    pub dark: bool,
}

/// What programs are told until a window gives its theme's colors: those of Ember.
impl Default for Colors {
    fn default() -> Self {
        let rgb = |hex: u32| [(hex >> 16) as u8, (hex >> 8) as u8, hex as u8];
        Self {
            foreground: rgb(0xf9f4f2),
            background: rgb(0x150c09),
            cursor: rgb(0xffc9b4),
            ansi: [
                0x382722, 0xff958d, 0x6ed79c, 0xfcba43, 0x86c5fa, 0xc3a1ff, 0x6cd3fa, 0xdbd2d0, 0xab9c98, 0xff958d,
                0x6ed79c, 0xfcba43, 0x86c5fa, 0xc3a1ff, 0x6cd3fa, 0xf9f4f2,
            ]
            .map(rgb),
            dark: true,
        }
    }
}
