//! The six colours scout paints with, as one source: the picker's theme
//! and the tmux options scout sets on its own server both derive from
//! these, so the frame in the terminal and the borders around it agree.
//!
//! Owns: the palette, its rendering as `#rrggbb`, each colour's stand-in
//! in the 256-colour table, and which of the two a terminal gets. Refuses
//! to know about: ratatui, tmux, which colour means what. Exposes: the six
//! constants, `Rgb`, `Rgb::hex`, `Depth`.

/// One colour, 8 bits per channel, and its stand-in in the 256-colour
/// table. The stand-in is chosen by eye: the arithmetically nearest entry
/// to the sea green is a plain grey.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8, pub u8);

impl Rgb {
    /// `#rrggbb`, the form tmux and most tools take.
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

pub const IVORY: Rgb = Rgb(0xED, 0xE9, 0xE3, 255);
pub const NUDE: Rgb = Rgb(0xD2, 0xB5, 0x96, 180);
pub const MOCHA: Rgb = Rgb(0xA4, 0x78, 0x64, 137);
pub const BURGUNDY: Rgb = Rgb(0x67, 0x19, 0x2E, 88);
pub const GOLD: Rgb = Rgb(0xC9, 0xA4, 0x4C, 179);
pub const SEA_GREEN: Rgb = Rgb(0x3E, 0x6E, 0x58, 65);

/// How many colours the terminal is trusted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    /// 24-bit codes. A terminal that lacks them does not approximate: it
    /// misreads the code, so they are sent only on its say-so.
    True,
    /// The 256-colour table, which every current terminal has.
    Indexed,
}

impl Depth {
    /// What this process's terminal announced.
    pub fn from_env() -> Depth {
        Depth::from_colorterm(std::env::var("COLORTERM").ok().as_deref())
    }

    /// `COLORTERM` is how a terminal announces 24-bit colour. Anything
    /// else, including its absence, gets the table.
    pub fn from_colorterm(value: Option<&str>) -> Depth {
        match value {
            Some("truecolor" | "24bit") => Depth::True,
            _ => Depth::Indexed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_announced_terminal_gets_24_bit_codes() {
        assert_eq!(Depth::from_colorterm(Some("truecolor")), Depth::True);
        assert_eq!(Depth::from_colorterm(Some("24bit")), Depth::True);
        for other in [None, Some(""), Some("yes")] {
            assert_eq!(Depth::from_colorterm(other), Depth::Indexed, "{other:?}");
        }
    }

    #[test]
    fn colours_render_as_upper_case_hex() {
        assert_eq!(BURGUNDY.hex(), "#67192E");
        assert_eq!(IVORY.hex(), "#EDE9E3");
        assert_eq!(SEA_GREEN.hex(), "#3E6E58");
    }
}
