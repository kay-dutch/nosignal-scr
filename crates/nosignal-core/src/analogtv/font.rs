//! The "ugly" 6x10 bitmap font used for text drawn directly into the TV
//! signal (channel idents, clock, hostname).

use crate::analogtv::font_data::FONT_6X10;

/// A fixed-cell bitmap font rendered into the composite signal.
///
/// Every glyph is a `char_w` x `char_h` bitmap.  When drawn, each font pixel
/// is stretched to `x_mult` signal samples and `y_mult` scan lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Font {
    /// Glyph width in font pixels.
    pub char_w: usize,
    /// Glyph height in font pixels.
    pub char_h: usize,
    /// Signal samples per font pixel.
    pub x_mult: usize,
    /// Scan lines per font pixel.
    pub y_mult: usize,
}

impl Default for Font {
    fn default() -> Self {
        Self::ugly()
    }
}

impl Font {
    /// The built-in 7x10-cell font (xscreensaver's "6x10").
    pub const fn ugly() -> Self {
        Self {
            char_w: 7,
            char_h: 10,
            x_mult: 4,
            y_mult: 2,
        }
    }

    /// Whether font pixel `(x, y)` of glyph `c` is set.
    pub fn pixel(&self, c: u8, x: usize, y: usize) -> bool {
        if x >= self.char_w || y >= self.char_h {
            return false;
        }
        let row = FONT_6X10[usize::from(c)][y];
        (row >> (6 - x)) & 1 == 1
    }

    /// Width in signal samples of `s` when drawn.
    pub fn string_width(&self, s: &[u8]) -> usize {
        s.len() * self.char_w * self.x_mult
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capital_a_has_expected_shape() {
        let f = Font::ugly();
        // Row 1 of 'A' is a single centre pixel; row 5 is the crossbar.
        assert!(f.pixel(b'A', 3, 1));
        assert!(!f.pixel(b'A', 2, 1));
        assert!((1..=5).all(|x| f.pixel(b'A', x, 5)));
        assert!(!f.pixel(b'A', 0, 5));
    }

    #[test]
    fn out_of_range_is_clear() {
        let f = Font::ugly();
        assert!(!f.pixel(b'A', 7, 0));
        assert!(!f.pixel(b'A', 0, 10));
        assert!(!f.pixel(b' ', 3, 3));
    }
}
