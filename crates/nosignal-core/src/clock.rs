//! A live clock painted over a test card whose own clock is a still.
//!
//! Some cards were captured off air with the broadcaster's date and time
//! burnt in.  A [`Clock`] repaints those plates with the real date and time
//! and re-encodes just the affected lines, so the card keeps telling the
//! truth decades later.

use crate::analogtv::{Input, RgbImage};
use crate::overlay::{self, Face, RASTER_H, RASTER_W, Typesetter};

/// A rectangle of the raster, in columns and rows, end-exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RasterBox {
    /// First column.
    pub x0: usize,
    /// One past the last column.
    pub x1: usize,
    /// First row.
    pub y0: usize,
    /// One past the last row.
    pub y1: usize,
}

impl RasterBox {
    fn clamped(self) -> Self {
        Self {
            x0: self.x0.min(RASTER_W),
            x1: self.x1.min(RASTER_W).max(self.x0.min(RASTER_W)),
            y0: self.y0.min(RASTER_H),
            y1: self.y1.min(RASTER_H).max(self.y0.min(RASTER_H)),
        }
    }

    fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
}

/// One plate: the area repainted over the card's own digits, and the part
/// of it the new digits are centred in (the same box unless the plate runs
/// into the set's overscan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plate {
    /// Repainted area.
    pub cover: RasterBox,
    /// Where the digits go.
    pub text: RasterBox,
}

impl Plate {
    /// A plate whose digits are centred in the whole repainted area.
    pub fn plain(area: RasterBox) -> Self {
        Self {
            cover: area,
            text: area,
        }
    }

    fn clamped(self) -> Self {
        Self {
            cover: self.cover.clamped(),
            text: self.text.clamped(),
        }
    }

    fn is_empty(self) -> bool {
        self.cover.is_empty() || self.text.is_empty()
    }
}

/// Where a card's date and time plates are, and how they look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockPlates {
    /// The date plate.
    pub date: Plate,
    /// The time plate.
    pub time: Plate,
    /// Plate colour, matched to the card.
    pub plate: [u8; 3],
    /// Digit colour, matched to the card.
    pub ink: [u8; 3],
}

/// Cap height of the condensed face as a fraction of its size.
const CAP_HEIGHT: f32 = 0.7;

/// Repaints a card's clock plates with the current date and time.
pub struct Clock {
    plates: ClockPlates,
    typesetter: Typesetter,
    shown: Option<(String, String)>,
}

impl std::fmt::Debug for Clock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Clock")
            .field("plates", &self.plates)
            .field("shown", &self.shown)
            .finish()
    }
}

impl Clock {
    /// A clock for a card with these plates.
    pub fn new(plates: ClockPlates) -> Self {
        Self {
            plates: ClockPlates {
                date: plates.date.clamped(),
                time: plates.time.clamped(),
                ..plates
            },
            typesetter: Typesetter::new(),
            shown: None,
        }
    }

    /// Paint `date` and `time` over the plates of `base` (the card's
    /// raster) into `work`, and encode the affected rows into `input`.
    /// Nothing is done when both strings are what is already shown.
    /// Returns whether anything was redrawn.
    pub fn draw(
        &mut self,
        base: &[u8],
        work: &mut [u8],
        input: &mut Input,
        date: &str,
        time: &str,
    ) -> bool {
        if self
            .shown
            .as_ref()
            .is_some_and(|(d, t)| d == date && t == time)
        {
            return false;
        }
        let expected = RASTER_W * RASTER_H * 3;
        if base.len() != expected || work.len() != expected {
            return false;
        }
        let plates = [(self.plates.date, date), (self.plates.time, time)];
        let plates: Vec<_> = plates.into_iter().filter(|(p, _)| !p.is_empty()).collect();
        let (Some(top), Some(bottom)) = (
            plates.iter().map(|(p, _)| p.cover.y0).min(),
            plates.iter().map(|(p, _)| p.cover.y1).max(),
        ) else {
            self.shown = Some((date.to_string(), time.to_string()));
            return true;
        };
        // Both plates may share rows, so the span is restored from the card
        // once and both are painted before it is encoded.
        let rows = top * RASTER_W * 3..bottom * RASTER_W * 3;
        work[rows.clone()].copy_from_slice(&base[rows.clone()]);
        for (plate, text) in plates {
            overlay::fill_rect(
                work,
                plate.cover.x0,
                plate.cover.x1,
                plate.cover.y0,
                plate.cover.y1,
                self.plates.plate,
                1.0,
            );
            let plate = plate.text;
            let height = (plate.y1 - plate.y0) as f32;
            let size = height * 0.68 / CAP_HEIGHT;
            let width = self.typesetter.width(Face::Condensed, size, text);
            let x = plate.x0 as f32 + ((plate.x1 - plate.x0) as f32 - width) / 2.0;
            let baseline = plate.y0 as f32 + (height + size * CAP_HEIGHT) / 2.0;
            self.typesetter.draw(
                work,
                Face::Condensed,
                size,
                text,
                x,
                baseline,
                self.plates.ink,
                1.0,
                plate.x0 as f32..plate.x1 as f32,
            );
        }
        if let Some(img) = RgbImage::new(RASTER_W, bottom - top, &work[rows]) {
            input.load_raster_rows(img, top);
        }
        self.shown = Some((date.to_string(), time.to_string()));
        true
    }
}

/// The date and time to show, in the card's own notation: `DD-MM-YY`
/// and `HH:MM:SS`.
pub fn stamp() -> (String, String) {
    let now = chrono::Local::now();
    (
        now.format("%d-%m-%y").to_string(),
        now.format("%H:%M:%S").to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plates() -> ClockPlates {
        ClockPlates {
            date: Plate::plain(RasterBox {
                x0: 80,
                x1: 200,
                y0: 170,
                y1: 185,
            }),
            time: Plate {
                cover: RasterBox {
                    x0: 400,
                    x1: 560,
                    y0: 170,
                    y1: 185,
                },
                text: RasterBox {
                    x0: 400,
                    x1: 520,
                    y0: 170,
                    y1: 185,
                },
            },
            plate: [107, 109, 108],
            ink: [226, 229, 227],
        }
    }

    #[test]
    fn plates_are_painted_once_per_stamp() {
        let base = vec![30u8; RASTER_W * RASTER_H * 3];
        let mut work = base.clone();
        let mut input = Input::new();
        input.setup_sync(true, false);
        let mut clock = Clock::new(plates());
        assert!(clock.draw(&base, &mut work, &mut input, "01-02-26", "12:34:56"));
        assert!(!clock.draw(&base, &mut work, &mut input, "01-02-26", "12:34:56"));
        assert!(clock.draw(&base, &mut work, &mut input, "01-02-26", "12:34:57"));
        // The plate took its colour, some digits their ink, and the rest of
        // the raster is untouched.
        let at = |x: usize, y: usize| &work[(y * RASTER_W + x) * 3..(y * RASTER_W + x) * 3 + 3];
        assert_eq!(at(81, 171), &[107, 109, 108]);
        assert_eq!(at(401, 171), &[107, 109, 108]);
        assert_eq!(at(555, 171), &[107, 109, 108]);
        let inked = (80..200)
            .flat_map(|x| (170..185).map(move |y| (x, y)))
            .filter(|&(x, y)| at(x, y)[0] > 180)
            .count();
        assert!(inked > 50, "{inked} inked pixels");
        assert_eq!(at(10, 10), &[30, 30, 30]);
        assert_eq!(at(300, 177), &[30, 30, 30]);
    }

    #[test]
    fn stamp_has_the_card_notation() {
        let (d, t) = stamp();
        assert_eq!(d.len(), 8);
        assert_eq!(&d[2..3], "-");
        assert_eq!(t.len(), 8);
        assert_eq!(&t[2..3], ":");
    }

    #[test]
    fn out_of_range_plates_are_harmless() {
        let base = vec![0u8; RASTER_W * RASTER_H * 3];
        let mut work = base.clone();
        let mut input = Input::new();
        let mut clock = Clock::new(ClockPlates {
            date: Plate::plain(RasterBox {
                x0: 5000,
                x1: 6000,
                y0: 9000,
                y1: 9001,
            }),
            ..plates()
        });
        assert!(clock.draw(&base, &mut work, &mut input, "a", "b"));
        assert!(!clock.draw(&[], &mut work, &mut input, "c", "d"));
    }
}
