//! The news overlay: a LIVE badge, a station logo with the time, and a
//! ticker strip of headlines.
//! Everything is composited over the picture on the raster and encoded into
//! the signal, so it suffers the same fate as the picture.

use std::sync::Arc;
use std::time::Instant;

use crate::analogtv::{Input, RgbImage};

use crate::overlay::{self, Face, RASTER_H, RASTER_W, Typesetter};

/// The built-in headlines.  Short ones are strung together with bullets,
/// long ones get the "...BREAKING..." treatment.
pub const HEADLINES: &[&str] = &[
    "USE LINUX",
    "FREEDOM",
    "STABILITY",
    "OPENNESS",
    "NEW OPERATING SYSTEM ADOPTION RISES",
    "UNPRECEDENTED TECH SHIFT",
    "YEAR OF THE LINUX DESKTOP DECLARED, AGAIN",
    "LOCAL MAN COMPILES OWN KERNEL, FEELS GREAT",
    "UPTIME RECORD BROKEN: 4000 DAYS AND COUNTING",
    "BREAKING: IT COMPILED ON THE FIRST TRY",
    "PATCH TUESDAY CANCELLED DUE TO LACK OF PATCHES",
    "EXPERTS AGREE: IT JUST WORKS",
    "NO REBOOT REQUIRED",
    "PENGUIN SIGHTED IN DATA CENTER",
    "WEATHER: PARTLY CLOUDY WITH A CHANCE OF PACKAGES",
    "FORECAST: 100% OPEN SOURCE",
    "RTFM, SAYS LOCAL GURU",
    "SEGFAULT? NOT TODAY",
    "GNU/LINUX, ACTUALLY",
    "TUX FOR PRESIDENT",
    "USER UPGRADES WITHOUT LOSING WORK",
    "FREE AS IN FREEDOM, STILL",
    "TERMINAL VELOCITY REACHED",
];

/// Ticker settings shared by every set.
#[derive(Debug, Clone)]
pub struct News {
    /// Percent chance that a colour picture channel outside the
    /// [`News::always`] families carries the lower-third.
    pub chance: u32,
    /// The headlines, shuffled each time the strip restarts.
    pub headlines: Arc<Vec<String>>,
    /// The station logo; the last word goes on its own line, and
    /// `{channel}` becomes the channel's place on the dial (1 for the first
    /// picture after the static).  The default, "N5{channel} NEWS", reads
    /// N51 NEWS, N52 NEWS and so on.
    pub logo: String,
    /// Picture families (see [`crate::Channel::family`]) that always carry
    /// the news.
    pub always: Vec<String>,
}

/// The logo template: the channel's place on the dial replaces this.
pub const CHANNEL_PLACEHOLDER: &str = "{channel}";

impl Default for News {
    fn default() -> Self {
        Self {
            chance: 25,
            headlines: Arc::new(HEADLINES.iter().map(|s| s.to_string()).collect()),
            logo: "N5{channel} NEWS".into(),
            always: vec!["use linux".into()],
        }
    }
}

impl News {
    /// Whether a picture of `family` carries the news this time: never on
    /// a black-and-white card (a colour lower-third on a monochrome test
    /// pattern looks wrong), always for the [`News::always`] families, and
    /// otherwise with [`News::chance`].
    pub fn carries(&self, family: &str, monochrome: bool, rng: &mut fastrand::Rng) -> bool {
        if monochrome {
            return false;
        }
        let family = plain(family);
        if self.always.iter().any(|f| plain(f) == family) {
            return true;
        }
        rng.u32(0..100) < self.chance.min(100)
    }

    /// The logo for the channel at `place` on the dial.
    pub fn logo_for(&self, place: usize) -> String {
        self.logo.replace(CHANNEL_PLACEHOLDER, &place.to_string())
    }
}

/// A family name with case, dashes and underscores ignored, so the
/// built-in "use linux" matches pictures loaded as "use-linux-2.png".
fn plain(name: &str) -> String {
    name.trim()
        .chars()
        .map(|c| match c {
            '-' | '_' => ' ',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// Samples the strip text moves per second.
const SPEED: f64 = 120.0;

/// Safe span of the raster: the set overscans the edges and compresses
/// the right side, so captions stay well inside.
const VIS_X0: usize = RASTER_W * 13 / 100;
const VIS_X1: usize = RASTER_W * 84 / 100;

/// Layout in raster lines.
const TOP_ROWS: std::ops::Range<usize> = 0..60;
const STRIP_Y0: usize = 189;
const STRIP_Y1: usize = 206;
const BOTTOM_ROWS: std::ops::Range<usize> = STRIP_Y0 - 2..RASTER_H;

const WHITE: [u8; 3] = [245, 245, 250];
const RED: [u8; 3] = [222, 32, 44];
const INK: [u8; 3] = [24, 16, 48];
const STRIP_LEFT: [u8; 3] = [255, 72, 160];
const STRIP_RIGHT: [u8; 3] = [255, 168, 64];

/// A running lower-third on one set.
pub struct Ticker {
    news: News,
    /// The logo with this channel's number filled in.
    logo: String,
    typesetter: Typesetter,
    /// The current run of headlines, joined.
    text: String,
    text_width: f32,
    /// How far the run has scrolled in from the right edge, in samples.
    offset: f64,
    last: Option<Instant>,
}

impl std::fmt::Debug for Ticker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ticker")
            .field("logo", &self.logo)
            .field("offset", &self.offset)
            .finish_non_exhaustive()
    }
}

impl Ticker {
    /// Start a ticker with a shuffled run of headlines.
    pub fn new(news: &News, place: usize, rng: &mut fastrand::Rng) -> Self {
        let mut t = Self {
            logo: news.logo_for(place),
            news: news.clone(),
            typesetter: Typesetter::new(),
            text: String::new(),
            text_width: 0.0,
            offset: 0.0,
            last: None,
        };
        t.shuffle(rng);
        t
    }

    fn shuffle(&mut self, rng: &mut fastrand::Rng) {
        let mut order: Vec<&String> = self.news.headlines.iter().collect();
        rng.shuffle(&mut order);
        let mut text = String::new();
        for h in order {
            let h = h.trim().to_ascii_uppercase();
            if h.is_empty() {
                continue;
            }
            if h.split_whitespace().count() <= 3 {
                text.push_str(&h);
                text.push_str("  \u{2022}  ");
            } else {
                text.push_str("...");
                text.push_str(&h);
                text.push_str("...   ");
            }
        }
        if text.is_empty() {
            text.push_str("NO SIGNAL  \u{2022}  ");
        }
        self.text_width = self.typesetter.width(Face::Condensed, 12.0, &text);
        self.text = text;
        self.offset = 0.0;
    }

    /// Advance, composite the lower-third over `base` (the station's raster)
    /// into `work`, and encode the affected rows into `input`.
    pub fn draw(
        &mut self,
        base: &[u8],
        work: &mut [u8],
        input: &mut Input,
        now: Instant,
        clock: &str,
        rng: &mut fastrand::Rng,
    ) {
        let dt = self
            .last
            .map_or(0.0, |l| now.saturating_duration_since(l).as_secs_f64());
        self.last = Some(now);
        self.offset += SPEED * dt.min(0.5);

        for rows in [TOP_ROWS, BOTTOM_ROWS] {
            let r = rows.start * RASTER_W * 3..rows.end * RASTER_W * 3;
            work[r.clone()].copy_from_slice(&base[r]);
        }

        let t = &mut self.typesetter;

        // LIVE badge, top left.
        let (bx, by) = (VIS_X0 as f32 + 10.0, 14.0);
        let live_w = t.width(Face::Condensed, 11.0, "LIVE");
        let badge_w = live_w + 34.0;
        overlay::fill_rect(
            work,
            bx as usize,
            (bx + badge_w) as usize,
            by as usize,
            by as usize + 15,
            RED,
            0.95,
        );
        overlay::fill_dot(work, bx + 11.0, by + 7.5, 3.0, WHITE);
        t.draw(
            work,
            Face::Condensed,
            11.0,
            "LIVE",
            bx + 24.0,
            by + 13.0,
            WHITE,
            1.0,
            0.0..RASTER_W as f32,
        );

        // Station logo, top right, with the time under it.
        let (first, last) = match self.logo.rsplit_once(' ') {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (self.logo.clone(), String::new()),
        };
        let right = VIS_X1 as f32 - 10.0;
        let w1 = t.width(Face::Condensed, 20.0, &first);
        // A translucent plate behind the logo keeps it legible over busy
        // pictures.
        let stamp = format!("{clock} LOCAL TIME");
        let plate_w = w1.max(t.width(Face::Condensed, 12.0, &stamp)) + 16.0;
        overlay::fill_rect(
            work,
            (right - plate_w) as usize,
            (right + 8.0) as usize,
            10,
            60,
            [8, 10, 24],
            0.55,
        );
        t.draw(
            work,
            Face::Condensed,
            20.0,
            &first,
            right - w1,
            30.0,
            WHITE,
            1.0,
            0.0..RASTER_W as f32,
        );
        if !last.is_empty() {
            let w2 = t.width(Face::Condensed, 13.0, &last);
            t.draw(
                work,
                Face::Condensed,
                13.0,
                &last,
                right - w2,
                43.0,
                WHITE,
                1.0,
                0.0..RASTER_W as f32,
            );
        }
        let w3 = t.width(Face::Condensed, 12.0, &stamp);
        t.draw(
            work,
            Face::Condensed,
            12.0,
            &stamp,
            right - w3,
            56.0,
            WHITE,
            0.95,
            0.0..RASTER_W as f32,
        );

        // The strip.
        overlay::gradient_rect(
            work,
            0,
            RASTER_W,
            STRIP_Y0,
            STRIP_Y1,
            STRIP_LEFT,
            STRIP_RIGHT,
            1.0,
        );
        if VIS_X1 as f64 - self.offset + f64::from(self.text_width) < VIS_X0 as f64 {
            self.shuffle(rng);
        }
        let x = VIS_X1 as f32 - self.offset as f32;
        let t = &mut self.typesetter;
        t.draw(
            work,
            Face::Condensed,
            12.0,
            &self.text,
            x,
            202.5,
            INK,
            1.0,
            VIS_X0 as f32..VIS_X1 as f32,
        );

        for rows in [TOP_ROWS, BOTTOM_ROWS] {
            let r = rows.start * RASTER_W * 3..rows.end * RASTER_W * 3;
            if let Some(img) = RgbImage::new(RASTER_W, rows.end - rows.start, &work[r]) {
                input.load_raster_rows(img, rows.start);
            }
        }
    }
}

/// The clock shown under the logo.
pub fn clock() -> String {
    chrono::Local::now().format("%H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analogtv::consts::*;

    #[test]
    fn logo_carries_the_channel_number() {
        let news = News::default();
        assert_eq!(news.logo_for(1), "N51 NEWS");
        assert_eq!(news.logo_for(4), "N54 NEWS");
        assert_eq!(news.logo_for(11), "N511 NEWS");
        let fixed = News {
            logo: "KTV 7".into(),
            ..News::default()
        };
        assert_eq!(fixed.logo_for(3), "KTV 7");
        let rng = &mut fastrand::Rng::with_seed(1);
        assert!(Ticker::new(&news, 2, rng).logo == "N52 NEWS");
    }

    #[test]
    fn news_never_on_monochrome_always_on_posters() {
        let news = News::default();
        let rng = &mut fastrand::Rng::with_seed(7);
        for _ in 0..200 {
            assert!(!news.carries("multiburst", true, rng));
            assert!(!news.carries("use linux", true, rng));
            assert!(news.carries("use linux", false, rng));
            assert!(news.carries("Use-Linux", false, rng));
            assert!(news.carries("use_linux", false, rng));
        }
        // The rest: about a quarter.
        let hits = (0..4000)
            .filter(|_| news.carries("ptv", false, rng))
            .count();
        assert!((800..1200).contains(&hits), "{hits}");
        let never = News {
            chance: 0,
            ..News::default()
        };
        assert!((0..100).all(|_| !never.carries("ptv", false, rng)));
    }

    #[test]
    fn lower_third_is_drawn_and_scrolls() {
        let mut rng = fastrand::Rng::with_seed(3);
        let news = News::default();
        let mut t = Ticker::new(&news, 4, &mut rng);
        let base = vec![40u8; RASTER_W * RASTER_H * 3];
        let mut work = base.clone();
        let mut input = Input::new();
        input.setup_sync(true, false);
        let t0 = Instant::now();
        for i in 0..60 {
            t.draw(
                &base,
                &mut work,
                &mut input,
                t0 + std::time::Duration::from_millis(33 * i),
                "12:34",
                &mut rng,
            );
        }
        // Strip rows are bright (the gradient), the picture above is darker.
        let strip_line = TOP - 5 + (STRIP_Y0 + STRIP_Y1) / 2;
        let band_line = TOP - 5 + STRIP_Y0 - 20;
        let mean = |l: usize| {
            let s = input.line(l);
            s[PIC_START + 300..PIC_START + 400]
                .iter()
                .map(|&v| i32::from(v))
                .sum::<i32>()
                / 100
        };
        assert!(
            mean(strip_line) > mean(band_line) + 10,
            "{} vs {}",
            mean(strip_line),
            mean(band_line)
        );
        // Nothing outside the picture area was touched.
        assert_eq!(input.line(strip_line)[0], SYNC_LEVEL);
        assert_eq!(input.line(band_line)[PIC_START - 10], BLANK_LEVEL);
        // Text has scrolled in: some ink-coloured (dark) samples in the strip.
        let dark = input.line(strip_line)[VIS_X0 + PIC_START + 40..VIS_X1 + PIC_START - 40]
            .iter()
            .filter(|&&v| v < 40)
            .count();
        assert!(dark > 5, "{dark}");
    }
}
