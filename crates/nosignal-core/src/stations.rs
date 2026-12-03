//! The pictures being broadcast.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::analogtv::{Fit, Input, RgbImage};

use crate::assets::{self, Asset};
use crate::clock::{ClockPlates, Plate, RasterBox};
use crate::overlay::{RASTER_H, RASTER_W};

/// Why a picture could not be loaded.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StationError {
    #[error("could not read {path}: {source}")]
    /// A directory could not be read.
    Io {
        /// The directory.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    #[error("could not decode {name}: {source}")]
    /// A picture could not be decoded.
    Decode {
        /// The picture's name.
        name: String,
        /// The underlying error.
        #[source]
        source: image::ImageError,
    },
    #[error("no usable pictures found in {0}")]
    /// The directory had no usable pictures.
    Empty(PathBuf),
}

/// A transmitting station: a name and the signal it sends.
#[derive(Debug)]
pub struct Station {
    /// Shown in logs and dumps.
    pub name: String,
    /// The transmitted signal.
    pub input: Input,
    /// The same picture with the sync pulses replaced by white level
    /// (SSAVI scrambling), for the "scrambled" effect.
    pub scrambled: Input,
    /// The picture as fitted onto the 4:3 raster, `RASTER_W` x `RASTER_H`
    /// RGB, for compositing overlays before encoding.
    pub raster: Vec<u8>,
    /// Where to paint a live clock, for cards with a burnt-in one.
    pub clock: Option<ClockPlates>,
    /// A black-and-white picture (no colour to speak of): it never gets the
    /// colour news overlay.
    pub monochrome: bool,
}

/// A pixel counts as coloured when its channels spread wider than this.
const CHROMA: u8 = 40;

/// Whether an RGB raster is black and white: under 1% of its pixels have
/// any colour.  The built-in cards split cleanly: the multiburst and the
/// resolution chart have none, every colour card at least 8% (BNT, whose
/// only colour is its bars).
fn is_monochrome(rgb: &[u8]) -> bool {
    let pixels = rgb.len() / 3;
    let coloured = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|&&[r, g, b]| r.max(g).max(b) - r.min(g).min(b) > CHROMA)
        .count();
    coloured * 100 < pixels
}

/// A card with a broadcaster's date and time burnt in: its plates as
/// fractions of the picture file (`x0, x1, y0, y1`) and their colours.
/// Each plate is the area repainted and the part the digits centre in.
#[derive(Debug, Clone, Copy)]
struct BurntInClock {
    stem: &'static str,
    date: [[f32; 4]; 2],
    time: [[f32; 4]; 2],
    plate: [u8; 3],
    ink: [u8; 3],
}

/// The cards that get a live clock, by file stem.
const LIVE_CLOCKS: &[BurntInClock] = &[BurntInClock {
    stem: "tve-01",
    date: [[0.117, 0.295, 0.829, 0.891]; 2],
    // The card's own time plate runs into the set's right-hand squish, so
    // the digits centre a little towards the middle to stay legible.
    time: [[0.655, 0.891, 0.829, 0.891], [0.655, 0.845, 0.829, 0.891]],
    plate: [107, 109, 108],
    ink: [226, 229, 227],
}];

/// The set of picture stations, shared read-only between all monitors.
#[derive(Debug, Default)]
pub struct Stations {
    /// Every station, in load order.
    pub list: Vec<Station>,
}

impl Stations {
    /// Encode every built-in test card and billboard.
    pub fn builtin(fit: Fit, rng: &mut fastrand::Rng) -> Self {
        let list = assets::PICTURES
            .iter()
            .filter_map(|a| match decode_asset(a) {
                Ok(img) => Some(Station::encode(a.name.to_string(), &img, fit, rng)),
                Err(_) => None,
            })
            .collect();
        Self { list }
    }

    /// Encode every PNG or JPEG in a directory (not recursive), at most
    /// `max` of them, chosen at random.
    pub fn from_dir(
        dir: &Path,
        max: usize,
        fit: Fit,
        rng: &mut fastrand::Rng,
    ) -> Result<Self, StationError> {
        let entries = std::fs::read_dir(dir).map_err(|source| StationError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| {
                let hidden = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_none_or(|n| n.starts_with('.'));
                !hidden
                    && p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
                    })
            })
            .collect();
        files.sort();
        rng.shuffle(&mut files);
        let mut list = Vec::new();
        for path in files.into_iter().take(max.max(1)) {
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let img = match image::open(&path) {
                Ok(img) => img.into_rgb8(),
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "skipping picture");
                    continue;
                }
            };
            list.push(Station::encode(name, &img, fit, rng));
        }
        if list.is_empty() {
            return Err(StationError::Empty(dir.to_path_buf()));
        }
        Ok(Self { list })
    }

    /// Encode a single image file into one station.
    pub fn from_file(path: &Path, fit: Fit, rng: &mut fastrand::Rng) -> Result<Self, StationError> {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let img = image::open(path)
            .map_err(|source| StationError::Decode {
                name: name.clone(),
                source,
            })?
            .into_rgb8();
        Ok(Self {
            list: vec![Station::encode(name, &img, fit, rng)],
        })
    }

    /// Number of stations.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Whether there are no stations.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Wrap for sharing between the monitors' threads.
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }
}

fn decode_asset(a: &Asset) -> Result<image::RgbImage, StationError> {
    image::load_from_memory(a.bytes)
        .map(|i| i.into_rgb8())
        .map_err(|source| StationError::Decode {
            name: a.name.to_string(),
            source,
        })
}

impl Station {
    /// Trim black letterbox bars baked into the file and encode the picture
    /// as a broadcast signal, both normal and scrambled.
    fn encode(name: String, img: &image::RgbImage, fit: Fit, rng: &mut fastrand::Rng) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let raw = img.as_raw();
        let (x0, x1, y0, y1) = trim_box(w, h, raw);
        let cropped = image::imageops::crop_imm(
            img,
            x0 as u32,
            y0 as u32,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
        )
        .to_image();
        let (raster, placed) = fit_raster(&cropped, fit);
        let placement = Placement {
            crop: [x0, x1, y0, y1],
            source: [w, h],
            placed,
        };
        let clock = LIVE_CLOCKS
            .iter()
            .find(|c| same_stem(c.stem, &name))
            .map(|c| ClockPlates {
                date: placement.plate(c.date),
                time: placement.plate(c.time),
                plate: c.plate,
                ink: c.ink,
            });
        let mut make = |ssavi: bool| {
            let mut input = Input::new();
            input.setup_sync(true, ssavi);
            if let Some(view) = RgbImage::new(RASTER_W, RASTER_H, &raster) {
                input.load_image(view, Fit::Stretch);
            }
            input.setup_teletext(rng);
            input
        };
        let input = make(false);
        let scrambled = make(true);
        let monochrome = is_monochrome(&raster);
        Self {
            name,
            input,
            scrambled,
            raster,
            clock,
            monochrome,
        }
    }
}

/// Whether two picture names are the same file stem, whatever the case and
/// whether dashes and underscores were turned into spaces (as the built-in
/// asset names are).
fn same_stem(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        s.chars()
            .map(|c| match c {
                '-' | '_' => ' ',
                c => c.to_ascii_lowercase(),
            })
            .collect::<String>()
    };
    plain(a) == plain(b)
}

/// How a picture file landed on the raster: the crop taken from it, its
/// size, and the rectangle the crop was scaled into.
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// `x0, x1, y0, y1` of the crop in file pixels.
    crop: [usize; 4],
    /// File width and height.
    source: [usize; 2],
    /// `x, y, width, height` of the scaled crop on the raster.
    placed: [usize; 4],
}

impl Placement {
    /// Map a plate given as `[cover, text]` boxes of file fractions.
    fn plate(&self, boxes: [[f32; 4]; 2]) -> Plate {
        Plate {
            cover: self.map(boxes[0]),
            text: self.map(boxes[1]),
        }
    }

    /// Map a box given as fractions of the file (`x0, x1, y0, y1`) to raster
    /// columns and rows.
    fn map(&self, frac: [f32; 4]) -> RasterBox {
        let [cx0, cx1, cy0, cy1] = self.crop;
        let [sw, sh] = self.source;
        let [px, py, pw, ph] = self.placed;
        let axis = |f: f32, size: usize, c0: usize, c1: usize, p0: usize, extent: usize| -> usize {
            let span = (c1 - c0).max(1) as f32;
            let rel = (f * size as f32 - c0 as f32) / span;
            (p0 as f32 + rel * extent as f32).round().max(0.0) as usize
        };
        RasterBox {
            x0: axis(frac[0], sw, cx0, cx1, px, pw),
            x1: axis(frac[1], sw, cx0, cx1, px, pw),
            y0: axis(frac[2], sh, cy0, cy1, py, ph),
            y1: axis(frac[3], sh, cy0, cy1, py, ph),
        }
    }
}

/// Scale the picture onto the 4:3 raster: stretched, or letterboxed on
/// black keeping its aspect ratio.  Also returns `x, y, width, height` of
/// where it landed.
fn fit_raster(img: &image::RgbImage, fit: Fit) -> (Vec<u8>, [usize; 4]) {
    let (w, h) = match fit {
        Fit::Stretch => (RASTER_W, RASTER_H),
        // Any fit added later keeps the aspect ratio unless it says otherwise.
        _ => {
            let rel = (f64::from(img.width()) / f64::from(img.height())) / (4.0 / 3.0);
            if rel >= 1.0 {
                (RASTER_W, ((RASTER_H as f64 / rel).round() as usize).max(1))
            } else {
                (((RASTER_W as f64 * rel).round() as usize).max(4), RASTER_H)
            }
        }
    };
    let scaled = image::imageops::resize(
        img,
        w as u32,
        h as u32,
        image::imageops::FilterType::Triangle,
    );
    let mut raster = vec![0u8; RASTER_W * RASTER_H * 3];
    let (xo, yo) = ((RASTER_W - w) / 2, (RASTER_H - h) / 2);
    for y in 0..h {
        let src = &scaled.as_raw()[y * w * 3..(y + 1) * w * 3];
        let dst = &mut raster[((yo + y) * RASTER_W + xo) * 3..((yo + y) * RASTER_W + xo + w) * 3];
        dst.copy_from_slice(src);
    }
    (raster, [xo, yo, w, h])
}

/// Bounding box of the picture without the black bars baked into the file
/// (letterboxing).  A line of pixels counts as a bar when it is flat
/// (little luma spread), dark, and close in luma to the outermost line on
/// that side.  Bars come in pairs (top and bottom, left and right): a pair
/// can take up to 40% of a side each, but a dark band on one side only is
/// trimmed just while it is a sliver from a sloppy crop (3%), because
/// wider than that it is the picture, like the black bar that ends a row
/// of colour bars.  Light borders are left alone: they may be the picture.
/// The bands to trim from two opposite sides of a picture `n` pixels
/// across: both as found when both sides have one, otherwise only a band
/// of at most 3% (a sliver), so a wide dark band on one side stays.
fn paired(a: usize, b: usize, n: usize) -> (usize, usize) {
    if a > 0 && b > 0 {
        return (a, b);
    }
    let sliver = |band: usize| if band * 100 <= n * 3 { band } else { 0 };
    (sliver(a), sliver(b))
}

fn trim_box(w: usize, h: usize, rgb: &[u8]) -> (usize, usize, usize, usize) {
    const FLAT: u32 = 40;
    const SAME: i32 = 36;
    let luma = |x: usize, y: usize| -> u32 { sum(&rgb[(y * w + x) * 3..(y * w + x) * 3 + 3]) / 3 };
    let stats = |pixels: &mut dyn Iterator<Item = u32>| -> (u32, u32, u32) {
        let (mut lo, mut hi, mut total, mut n) = (255u32, 0u32, 0u32, 0u32);
        for v in pixels {
            lo = lo.min(v);
            hi = hi.max(v);
            total += v;
            n += 1;
        }
        (lo, hi, total.checked_div(n).unwrap_or(0))
    };
    let row = |y: usize| stats(&mut (0..w).step_by(2).map(|x| luma(x, y)));
    let col = |x: usize| stats(&mut (0..h).step_by(2).map(|y| luma(x, y)));
    let is_border = |(lo, hi, mean): (u32, u32, u32), edge_mean: u32| -> bool {
        hi - lo < FLAT && (mean as i32 - edge_mean as i32).abs() < SAME
    };
    // A picture that is all one flat colour has no border to trim.
    if is_border(row(h / 2), row(0).2) && is_border(col(w / 2), col(0).2) {
        return (0, w, 0, h);
    }
    let cap = |edge_mean: u32, n: usize| if edge_mean < 40 { n * 2 / 5 } else { 0 };
    let edge = row(0).2;
    let y0 = (0..cap(edge, h))
        .take_while(|&y| is_border(row(y), edge))
        .count();
    let edge = row(h - 1).2;
    let y1 = h
        - (0..cap(edge, h))
            .take_while(|&i| is_border(row(h - 1 - i), edge))
            .count();
    let edge = col(0).2;
    let x0 = (0..cap(edge, w))
        .take_while(|&x| is_border(col(x), edge))
        .count();
    let edge = col(w - 1).2;
    let x1 = w
        - (0..cap(edge, w))
            .take_while(|&i| is_border(col(w - 1 - i), edge))
            .count();
    let (y0, bottom) = paired(y0, h - y1, h);
    let y1 = h - bottom;
    let (x0, right) = paired(x0, w - x1, w);
    let x1 = w - right;
    // Take one more pixel off any trimmed side, for the anti-aliased edge.
    let (y0, x0) = (
        if y0 > 0 { y0 + 1 } else { 0 },
        if x0 > 0 { x0 + 1 } else { 0 },
    );
    let (y1, x1) = (
        if y1 < h { y1 - 1 } else { h },
        if x1 < w { x1 - 1 } else { w },
    );
    if x1 < x0 + 4 || y1 < y0 + 4 {
        (0, w, 0, h)
    } else {
        (x0, x1, y0, y1)
    }
}

fn sum(p: &[u8]) -> u32 {
    u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_with_a_burnt_in_clock_gets_a_live_one_inside_the_raster() {
        // The TVE card is no longer built in; any picture loaded under its
        // name gets the clock, wherever its plates land after the fit.
        let mut rng = fastrand::Rng::with_seed(1);
        let img = image::RgbImage::from_pixel(1024, 768, image::Rgb([90, 90, 200]));
        let tve = Station::encode("tve-01".into(), &img, Fit::Letterbox, &mut rng);
        assert!(same_stem("TVE_01", "tve 01"));
        assert!(!same_stem("tve-02", "tve-01"));
        let c = tve.clock.expect("tve-01 has a clock");
        for b in [c.date.cover, c.date.text, c.time.cover, c.time.text] {
            assert!(b.x0 < b.x1 && b.x1 <= RASTER_W, "{b:?}");
            assert!(b.y0 < b.y1 && b.y1 <= RASTER_H, "{b:?}");
            assert!(b.y1 - b.y0 >= 8, "plate too thin: {b:?}");
        }
        assert!(c.date.cover.x1 < c.time.cover.x0);
        assert!(c.time.text.x1 <= c.time.cover.x1);
        let other = Station::encode("ueit".into(), &img, Fit::Letterbox, &mut rng);
        assert!(other.clock.is_none());
    }

    #[test]
    fn one_sided_dark_bands_stay_unless_they_are_slivers() {
        // Eight colour bars ending in black: the black bar is the picture.
        let (w, h) = (800usize, 600usize);
        let colours: [[u8; 3]; 8] = [
            [255, 255, 255],
            [192, 192, 0],
            [0, 192, 192],
            [0, 192, 0],
            [192, 0, 192],
            [192, 0, 0],
            [0, 0, 192],
            [0, 0, 0],
        ];
        let bars: Vec<u8> = (0..h)
            .flat_map(|_| (0..w).flat_map(|x| colours[x * 8 / w]))
            .collect();
        assert_eq!(trim_box(w, h, &bars), (0, w, 0, h));
        // The same picture inside a black frame on all four sides: the
        // frame goes, the black bar against it goes too (it is one band
        // with the frame on that side).
        let framed: Vec<u8> = (0..h)
            .flat_map(|y| {
                (0..w).flat_map(move |x| {
                    if x < 40 || y < 30 || y >= h - 30 {
                        [0, 0, 0]
                    } else {
                        colours[(x - 40) * 8 / (w - 40)]
                    }
                })
            })
            .collect();
        let (x0, _, y0, y1) = trim_box(w, h, &framed);
        assert!(
            x0 > 30 && y0 > 20 && y1 < h - 20,
            "{:?}",
            trim_box(w, h, &framed)
        );
        // A thin black sliver on one side only (a sloppy crop) still goes.
        let sliver: Vec<u8> = (0..h)
            .flat_map(|_| {
                (0..w).flat_map(|x| {
                    if x < 10 {
                        [0, 0, 0]
                    } else {
                        colours[x * 7 / w]
                    }
                })
            })
            .collect();
        assert!(trim_box(w, h, &sliver).0 >= 10);
    }

    #[test]
    fn placement_maps_file_fractions_through_crop_and_fit() {
        let p = Placement {
            crop: [100, 900, 50, 650],
            source: [1000, 700],
            placed: [10, 20, 400, 300],
        };
        let b = p.map([0.1, 0.9, 0.5 / 7.0, 6.5 / 7.0]);
        assert_eq!((b.x0, b.x1, b.y0, b.y1), (10, 410, 20, 320));
        let b = p.map([0.5, 0.5, 0.5, 0.5]);
        assert_eq!((b.x0, b.y0), (210, 170));
    }

    #[test]
    fn black_and_white_cards_are_recognised() {
        let mut rng = fastrand::Rng::with_seed(1);
        let s = Stations::builtin(Fit::Letterbox, &mut rng);
        let mono: Vec<&str> = s
            .list
            .iter()
            .filter(|st| st.monochrome)
            .map(|st| st.name.as_str())
            .collect();
        assert!(mono.iter().any(|n| same_stem(n, "multiburst")), "{mono:?}");
        assert!(
            mono.iter().any(|n| same_stem(n, "resolution-chart-0249")),
            "{mono:?}"
        );
        for colour in ["bnt", "ebu-colour-bars", "use-linux-1", "ntsc-test-card-01"] {
            assert!(
                !mono.iter().any(|n| same_stem(n, colour)),
                "{colour} in {mono:?}"
            );
        }
        assert!(is_monochrome(&[10, 10, 10, 200, 200, 200]));
        assert!(!is_monochrome(&[255, 0, 0, 0, 0, 0]));
    }

    #[test]
    fn builtin_pictures_all_decode() {
        let mut rng = fastrand::Rng::with_seed(1);
        let s = Stations::builtin(Fit::Letterbox, &mut rng);
        assert_eq!(s.len(), assets::PICTURES.len());
    }

    /// A `w` x `h` image with a `border`-pixel frame of `frame` colour
    /// around a noisy interior.
    fn framed(w: usize, h: usize, border: usize, frame: [u8; 3]) -> Vec<u8> {
        let mut rgb = vec![0u8; w * h * 3];
        let mut rng = fastrand::Rng::with_seed(9);
        for y in 0..h {
            for x in 0..w {
                let inside = x >= border && x < w - border && y >= border && y < h - border;
                let px = if inside {
                    [rng.u8(..), rng.u8(..), rng.u8(..)]
                } else {
                    frame
                };
                rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&px);
            }
        }
        rgb
    }

    #[test]
    fn trim_removes_black_bars() {
        let (w, h) = (200, 100);
        let mut rgb = framed(w, h, 0, [0, 0, 0]);
        for y in 0..h {
            for x in (0..50).chain(150..200) {
                rgb[(y * w + x) * 3..(y * w + x) * 3 + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
        let (x0, x1, y0, y1) = trim_box(w, h, &rgb);
        assert_eq!((y0, y1), (0, h));
        assert!(
            (50..=52).contains(&x0) && (148..=150).contains(&x1),
            "{x0} {x1}"
        );
        let black = vec![0u8; w * h * 3];
        assert_eq!(trim_box(w, h, &black), (0, w, 0, h));
    }

    #[test]
    fn trim_leaves_light_frames_and_plain_pictures_alone() {
        let (w, h) = (200, 120);
        let rgb = framed(w, h, 6, [236, 230, 220]);
        assert_eq!(trim_box(w, h, &rgb), (0, w, 0, h));
        let plain = framed(w, h, 0, [0, 0, 0]);
        assert_eq!(trim_box(w, h, &plain), (0, w, 0, h));
    }
}
