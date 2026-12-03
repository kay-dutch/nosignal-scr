//! The locally generated SMPTE colour-bar station with ident and clock.

use crate::analogtv::consts::*;
use crate::analogtv::{Font, Input, lcp_to_ntsc};

/// Luma, chroma and phase for the seven top bars.
const TOP: [(f64, f64, f64); 7] = [
    (75.0, 0.0, 0.0),    // gray
    (69.0, 31.0, 167.0), // yellow
    (56.0, 44.0, 283.5), // cyan
    (48.0, 41.0, 240.5), // green
    (36.0, 41.0, 60.5),  // magenta
    (28.0, 44.0, 103.5), // red
    (15.0, 31.0, 347.0), // blue
];
const MID: [(f64, f64, f64); 7] = [
    (15.0, 31.0, 347.0),
    (7.0, 0.0, 0.0),
    (36.0, 41.0, 60.5),
    (7.0, 0.0, 0.0),
    (56.0, 44.0, 283.5),
    (7.0, 0.0, 0.0),
    (75.0, 0.0, 0.0),
];

/// Draw SMPTE colour bars with `ident` (hostname) and a timestamp.
pub fn draw(
    input: &mut Input,
    font: &Font,
    ident: &[u8],
    timestamp: &[u8],
    rng: &mut fastrand::Rng,
) {
    input.setup_sync(true, false);
    input.setup_teletext(rng);

    for (col, ((l, c, p), (ml, mc, mp))) in TOP.iter().zip(&MID).enumerate() {
        let (x0, x1) = (col as f64 / 7.0, (col + 1) as f64 / 7.0);
        input.draw_solid_rel_lcp(x0, x1, 0.00, 0.68, *l, *c, *p);
        input.draw_solid_rel_lcp(x0, x1, 0.68, 0.75, *ml, *mc, *mp);
    }
    input.draw_solid_rel_lcp(0.0, 1.0 / 6.0, 0.75, 1.0, 7.0, 40.0, 303.0); // -I
    input.draw_solid_rel_lcp(1.0 / 6.0, 2.0 / 6.0, 0.75, 1.0, 100.0, 0.0, 0.0); // white
    input.draw_solid_rel_lcp(2.0 / 6.0, 3.0 / 6.0, 0.75, 1.0, 7.0, 40.0, 33.0); // +Q
    input.draw_solid_rel_lcp(3.0 / 6.0, 4.0 / 6.0, 0.75, 1.0, 7.0, 0.0, 0.0); // black
    input.draw_solid_rel_lcp(12.0 / 18.0, 13.0 / 18.0, 0.75, 1.0, 3.0, 0.0, 0.0); // black -4
    input.draw_solid_rel_lcp(13.0 / 18.0, 14.0 / 18.0, 0.75, 1.0, 7.0, 0.0, 0.0); // black
    input.draw_solid_rel_lcp(14.0 / 18.0, 15.0 / 18.0, 0.75, 1.0, 11.0, 0.0, 0.0); // black +4
    input.draw_solid_rel_lcp(5.0 / 6.0, 1.0, 0.75, 1.0, 7.0, 0.0, 0.0); // black

    let black = lcp_to_ntsc(0.0, 0.0, 0.0);
    let x = (VIS_START + VIS_LEN / 2) as i64;
    let mut y = (V / 5) as i64;
    input.draw_string_centered(font, ident, x, y, black);
    y += (font.char_h as i64) * 5 / 2;
    y += 58;
    input.draw_string_centered(font, timestamp, x, y, black);
}

/// This machine's name, trimmed like the original (no `.local` suffix) and
/// cut to what fits across the visible picture in the ugly font.
pub fn ident() -> String {
    let mut name = hostname::get()
        .map(|h| h.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "nosignal".to_string());
    if let Some(stripped) = name.strip_suffix(".local") {
        name = stripped.to_string();
    }
    let font = Font::ugly();
    let max_chars = (VIS_LEN * 9 / 10) / (font.char_w * font.x_mult);
    name.chars().take(max_chars).collect()
}

/// The clock in the original's format, e.g. `26.11.30 12:00:00 `.
pub fn timestamp() -> String {
    chrono::Local::now()
        .format("%y.%m.%d %H:%M:%S ")
        .to_string()
}
