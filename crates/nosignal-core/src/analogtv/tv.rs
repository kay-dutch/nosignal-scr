//! The television set: receives one or more signals plus noise, tracks sync,
//! demodulates colour and paints the phosphor.
//!
//! Each frame runs in four stages:
//!
//! 1. **Mix** — noise is generated and every received signal is added into
//!    `received`, with multipath ghosting.  Runs in parallel over chunks.
//! 2. **Sync** — the horizontal and vertical oscillators lock onto the sync
//!    pulses, and the colourburst phase is tracked per line.
//! 3. **CRT load** — the total beam current per line is integrated to model
//!    bloom (horizontal shrink/brighten with picture content).
//! 4. **Draw** — each visible scan line is demodulated into YIQ, converted to
//!    RGB, and resampled onto screen pixels.  Runs in parallel over lines.

use rayon::prelude::*;

use crate::analogtv::consts::*;
use crate::analogtv::input::Input;
use crate::analogtv::reception::Reception;
use crate::analogtv::rng;

/// The front-panel knobs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Controls {
    /// Hue shift in degrees.
    pub tint: f32,
    /// Chroma gain; 0 is black and white, 0.7 is nominal.
    pub color: f32,
    /// Black level offset; nominal 0.02 (useful range about -0.75..1.0).
    pub brightness: f32,
    /// Gain; nominal 1.5 (useful range about 0..5).
    pub contrast: f32,
    /// Vertical size.
    pub height: f32,
    /// Horizontal size.
    pub width: f32,
    /// Extra right-side compression.
    pub squish: f32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            tint: 5.0,
            color: 0.70,
            brightness: 0.02,
            contrast: 1.5,
            height: 1.0,
            width: 1.0,
            squish: 0.0,
        }
    }
}

/// How the picture is fitted into the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Aspect {
    /// The largest 4:3 box that fits, like a real CRT.
    #[default]
    Classic,
    /// xscreensaver's policy: fill the window if its aspect is anywhere
    /// between 4:3 and 16:9 (stretching the picture), otherwise letterbox.
    Fill,
}

/// Where the rendered picture sits inside the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Placement {
    /// Left edge inside the window, in pixels.
    pub x: usize,
    /// Top edge inside the window, in pixels.
    pub y: usize,
    /// Picture width in pixels.
    pub width: usize,
    /// Picture height in pixels.
    pub height: usize,
}

/// A signal as it arrives at the set.
#[derive(Debug, Clone, Copy)]
pub struct Received<'a> {
    /// How the signal arrives.
    pub reception: &'a Reception,
    /// The station's transmitted signal.
    pub input: &'a Input,
}

#[derive(Debug, Clone, Copy, Default)]
struct Yiq {
    y: f32,
    i: f32,
    q: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Level {
    index: usize,
    value: f32,
}

#[derive(Debug, Clone, Copy)]
struct ScanLine {
    lineno: usize,
    slineno: usize,
    ytop: usize,
    ybot: usize,
    signal_offset: usize,
}

const MAXDELAY: usize = 32;
const DELAY_BASE: usize = PIC_LEN + MAXDELAY;
const DELAY_LEN: usize = DELAY_BASE + 2 * MAXDELAY;
const LEVELFAC: [f32; 3] = [-7.5, 5.5, 24.5];
/// Work on 8 KB blocks of signal; these fit in L1.
const MIX_CHUNK: usize = 2048;

/// Power-up amplitude curve: 0 before `start` seconds, rising with time
/// constant `tc` towards 1 (overshooting by `over` before clamping).
fn power_ramp(powerup: f32, tc: f32, start: f32, over: f32) -> f32 {
    let pt = powerup - start;
    if pt < 0.0 {
        return 0.0;
    }
    if pt > 900.0 || pt / tc > 8.0 {
        return 1.0;
    }
    let ret = (1.0 - (-pt / tc).exp()) * over;
    if ret > 1.0 { 1.0 } else { ret * ret }
}

/// The state of the CRT `t` seconds after switching on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PowerOn {
    /// Vertical size of the raster, 0..1.
    height: f32,
    /// Horizontal extent of the scan, 0..1.
    width: f32,
    /// Brightness multiplier: the beam's energy concentrated on few lines.
    boost: f32,
    /// How washed out towards white the picture is, 0..1.
    flash: f32,
}

/// Switch-on keyframes measured from a real set: `(seconds, height, width,
/// flash)`.  A short bright line snaps open to a white screen in about a
/// tenth of a second, the vertical deflection overshoots and collapses to a
/// quarter height, then opens again over a fifth of a second while the
/// white fades and the picture shows through.
const POWER_ON: [(f32, f32, f32, f32); 12] = [
    (0.000, 0.030, 0.40, 1.0),
    (0.067, 0.065, 0.55, 1.0),
    (0.100, 0.190, 1.00, 1.0),
    (0.133, 0.880, 1.00, 1.0),
    (0.233, 1.000, 1.00, 1.0),
    (0.267, 0.860, 1.00, 0.9),
    (0.300, 0.240, 1.00, 0.8),
    (0.333, 0.390, 1.00, 0.85),
    (0.400, 0.600, 1.00, 0.7),
    (0.433, 0.690, 1.00, 0.45),
    (0.467, 0.850, 1.00, 0.2),
    (0.500, 1.000, 1.00, 0.0),
];

fn power_on(t: f32) -> PowerOn {
    let (last_t, ..) = POWER_ON[POWER_ON.len() - 1];
    let (height, width, flash) = if t >= last_t {
        (1.0, 1.0, 0.0)
    } else if t <= 0.0 {
        let (_, h, w, f) = POWER_ON[0];
        (h, w, f)
    } else {
        let i = POWER_ON
            .iter()
            .position(|k| k.0 > t)
            .unwrap_or(POWER_ON.len() - 1);
        let (t0, h0, w0, f0) = POWER_ON[i - 1];
        let (t1, h1, w1, f1) = POWER_ON[i];
        let u = (t - t0) / (t1 - t0);
        (h0 + (h1 - h0) * u, w0 + (w1 - w0) * u, f0 + (f1 - f0) * u)
    };
    let boost = (0.5 / height).clamp(1.0, 40.0);
    PowerOn {
        height,
        width,
        boost,
        flash,
    }
}

/// A simulated analog television.
pub struct Tv {
    /// The front-panel knobs.
    pub controls: Controls,
    /// Horizontal sync error at the top of the picture, in samples.
    pub horizontal_desync: f32,
    /// Vertical squeeze at the bottom of the picture.
    pub bottom_squeeze: f32,
    /// Seconds since the set was switched on; drives the warm-up effects.
    /// Set to a large value to skip warm-up.
    pub powerup: f32,
    /// Jitter the horizontal sync at the top of the picture every frame.
    pub flutter_horizontal_desync: bool,
    /// Allow occasional "someone switched on the blender" pulses.
    pub blender_pulses: bool,
    /// Samples of channel-change noise to mix into the next frame.  Set this
    /// when switching channels; it is cleared after the next draw.
    pub channel_change_cycles: usize,

    rng: fastrand::Rng,
    aspect: Aspect,
    pulse_latched: bool,
    shrink_pulse_line: Option<usize>,

    window_width: usize,
    window_height: usize,
    picture_width: usize,
    picture_height: usize,
    pixel_repeat: usize,
    columns: usize,
    offset_x: usize,
    offset_y: usize,
    image: Vec<u32>,

    red_values: Vec<u32>,
    green_values: Vec<u32>,
    blue_values: Vec<u32>,

    agc_gain: f32,
    received_level: f64,
    crt_load: Vec<f32>,
    tint_i: f32,
    tint_q: f32,
    raster_height: f32,
    raster_width: f32,
    boost: f32,
    flash: f32,

    hsync_sample: usize,
    line_hsync_sample: Vec<usize>,
    vsync_line: usize,
    cb_phase: [f32; 4],
    line_cb_phase: Vec<[f32; 4]>,

    received: Vec<f32>,
    received_sums: Vec<f32>,
    row_levels: [[Level; MAX_LINEHEIGHT + 1]; MAX_LINEHEIGHT + 1],
}

impl std::fmt::Debug for Tv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tv")
            .field("controls", &self.controls)
            .field("powerup", &self.powerup)
            .field("window", &(self.window_width, self.window_height))
            .field("picture", &(self.picture_width, self.picture_height))
            .finish_non_exhaustive()
    }
}

impl Tv {
    /// A new set with default knob settings, already warmed up.
    pub fn new(mut rng: fastrand::Rng) -> Self {
        let gamma = |shift: u32| -> Vec<u32> {
            (0..CV_MAX)
                .map(|i| {
                    let intensity = ((i as f64 / 256.0).powf(0.8) * 65535.0) as u32;
                    (intensity.min(65535) >> 8) << shift
                })
                .collect()
        };
        let rx_len = SIGNAL_LEN + 2 * H;
        Self {
            controls: Controls::default(),
            horizontal_desync: rng.f32() * 10.0 - 5.0,
            bottom_squeeze: rng.f32() * 5.0 - 1.0,
            powerup: 1000.0,
            flutter_horizontal_desync: false,
            blender_pulses: true,
            channel_change_cycles: 0,
            rng,
            aspect: Aspect::default(),
            pulse_latched: false,
            shrink_pulse_line: None,
            window_width: 0,
            window_height: 0,
            picture_width: 0,
            picture_height: 0,
            pixel_repeat: 1,
            columns: 0,
            offset_x: 0,
            offset_y: 0,
            image: Vec::new(),
            red_values: gamma(16),
            green_values: gamma(8),
            blue_values: gamma(0),
            agc_gain: 1.0,
            received_level: 0.0,
            crt_load: vec![0.0; V],
            tint_i: 0.0,
            tint_q: 0.0,
            raster_height: 1.0,
            raster_width: 1.0,
            boost: 1.0,
            flash: 0.0,
            hsync_sample: 0,
            line_hsync_sample: vec![0; V],
            vsync_line: 0,
            cb_phase: [0.0; 4],
            line_cb_phase: vec![[0.0; 4]; V],
            received: vec![0.0; rx_len],
            received_sums: vec![0.0; rx_len / SUBTOTAL_LEN],
            row_levels: [[Level::default(); MAX_LINEHEIGHT + 1]; MAX_LINEHEIGHT + 1],
        }
    }

    /// Choose how the picture is fitted into the window.
    pub fn set_aspect(&mut self, aspect: Aspect) {
        self.aspect = aspect;
        self.configure();
    }

    /// Tell the set the window size changed.
    pub fn resize(&mut self, width: usize, height: usize) {
        self.window_width = width;
        self.window_height = height;
        self.configure();
    }

    /// Where the picture sits inside the window.
    pub fn placement(&self) -> Placement {
        Placement {
            x: self.offset_x,
            y: self.offset_y,
            width: self.picture_width,
            height: self.picture_height,
        }
    }

    /// The rendered picture, `placement().width * placement().height`
    /// pixels of `0x00RRGGBB`.
    pub fn image(&self) -> &[u32] {
        &self.image
    }

    /// Copy the picture into a window-sized `0x00RRGGBB` buffer, with black
    /// around it.  `dst` must be `width * height` long, matching the size
    /// last passed to [`Tv::resize`].
    pub fn blit(&self, dst: &mut [u32], width: usize, height: usize) {
        if width == 0
            || height == 0
            || self.image.is_empty()
            || width != self.window_width
            || height != self.window_height
            || dst.len() != width * height
        {
            dst.fill(0);
            return;
        }
        let p = self.placement();
        // The picture is never smaller than 266x200, so in a tiny window
        // (the Windows preview tile, say) it is cropped to the top-left.
        let cols = p.width.min(width.saturating_sub(p.x));
        let rows = p.height.min(height.saturating_sub(p.y));
        let full = p.x == 0 && cols == width;
        if !full {
            dst.fill(0);
        } else {
            dst[..p.y * width].fill(0);
            dst[(p.y + rows) * width..].fill(0);
        }
        for (dst_row, src_row) in dst
            .chunks_exact_mut(width)
            .skip(p.y)
            .take(rows)
            .zip(self.image.chunks_exact(p.width))
        {
            dst_row[p.x..p.x + cols].copy_from_slice(&src_row[..cols]);
        }
    }

    fn configure(&mut self) {
        let (oldwidth, oldheight) = (self.picture_width, self.picture_height);
        let mut wlim = self.window_width as f32;
        let mut hlim = self.window_height as f32;
        if wlim < 1.0 || hlim < 1.0 {
            return;
        }
        let ratio = wlim / hlim;

        match self.aspect {
            Aspect::Classic => {
                if ratio > 4.0 / 3.0 {
                    wlim = hlim * 4.0 / 3.0;
                } else {
                    hlim = wlim * 3.0 / 4.0;
                }
            }
            Aspect::Fill => {
                // If the aspect ratio is close to 4:3 or 16:9, or completely
                // weird, fill the window; otherwise letterbox or pillarbox.
                let percent = 0.15;
                let min_ratio = 4.0 / 3.0 * (1.0 - percent);
                let max_ratio = 16.0 / 9.0 * (1.0 + percent);
                let crazy_wide = 10.0;
                let crazy_tall = 1.0 / crazy_wide;
                if ratio > min_ratio && ratio < max_ratio {
                    // close enough
                } else if ratio >= max_ratio {
                    wlim = hlim * max_ratio;
                } else {
                    hlim = wlim / min_ratio;
                }
                // A completely weird shape just fills the window.
                if ratio > crazy_wide {
                    wlim = self.window_width as f32;
                } else if ratio < crazy_tall {
                    hlim = self.window_height as f32;
                }
            }
        }
        let mut wlim = wlim as usize;
        let mut hlim = hlim as usize;
        if wlim < 266 || hlim < 200 {
            wlim = 266;
            hlim = 200;
        }

        // If the height is very close (2.5%) to a multiple of VISLINES, make
        // it exact, so scan lines map to a whole number of pixels.
        let height_diff = ((hlim + VISLINES / 2) % VISLINES) as i64 - (VISLINES / 2) as i64;
        if height_diff != 0 && height_diff.unsigned_abs() < (hlim as f32 * 0.025) as u64 {
            hlim = (hlim as i64 - height_diff) as usize;
        }

        if wlim != oldwidth || hlim != oldheight {
            self.picture_width = wlim;
            self.picture_height = hlim;
            self.pixel_repeat = (1 + self.picture_width / 640).min(2);
            self.columns = self.picture_width / self.pixel_repeat;
            self.image = vec![0; self.picture_width * self.picture_height];
        }
        self.offset_x = self.window_width.saturating_sub(self.picture_width) / 2;
        self.offset_y = self.window_height.saturating_sub(self.picture_height) / 2;
    }

    fn begin_frame(&mut self) {
        if self.flutter_horizontal_desync {
            // Horizontal sync instability during vertical sync.
            let r = |rng: &mut fastrand::Rng| rng.i32(0..256) - 0x80;
            let j = r(&mut self.rng) * r(&mut self.rng) * r(&mut self.rng);
            self.horizontal_desync += -0.10 * (self.horizontal_desync - 3.0) + j as f32 * 0.000001;
        }
        if self.blender_pulses && !self.pulse_latched && self.rng.u32(0..10000) == 0 {
            self.pulse_latched = true;
            self.shrink_pulse_line = Some(self.rng.usize(0..V));
        }
        if self.rng.u32(0..1000) == 0 {
            self.pulse_latched = false;
        }
        if self.received_level != 0.0 {
            self.agc_gain = (1.0 / self.received_level) as f32;
        }
    }

    /// Render one frame.  `noiselevel` is the snow level (0.06 is a typical
    /// slightly snowy picture); `signals` are the stations being received
    /// on this channel (possibly none, for pure static).
    pub fn draw(&mut self, noiselevel: f64, signals: &[Received<'_>]) {
        if self.image.is_empty() {
            return;
        }

        self.received_level = noiselevel;
        for s in signals {
            let rec = s.reception;
            let g: f64 = rec.ghostfir.iter().sum();
            self.received_level = (self.received_level * self.received_level
                + rec.level * rec.level * (1.0 + 4.0 * g))
                .max(0.0)
                .sqrt();
        }

        self.begin_frame();

        let random0 = self.rng.u32(..);
        let random1 = self.rng.u32(..);
        let channel_change_cycles = self.channel_change_cycles & !3;
        self.channel_change_cycles = 0;

        mix_signals(
            &mut self.received[..SIGNAL_LEN],
            &mut self.received_sums[..SIGNAL_LEN / SUBTOTAL_LEN],
            noiselevel,
            random0,
            random1,
            channel_change_cycles,
            signals,
        );

        // received has an extra 2 lines at the end, where we copy the first
        // 2 lines so we can index into it while only worrying about
        // wraparound on a per-line level.
        self.received.copy_within(0..2 * H, SIGNAL_LEN);
        self.received_sums
            .copy_within(0..2 * H / SUBTOTAL_LEN, SIGNAL_LEN / SUBTOTAL_LEN);

        self.sync();

        let mut baseload = 0.5f32;
        self.crt_load[TOP - 1] = baseload;
        let po = power_on(self.powerup);
        self.boost = po.boost;
        self.flash = po.flash;
        self.raster_width = po.width;
        self.raster_height = po.height * self.controls.height;

        self.update_row_levels(
            f64::from(self.raster_height) * self.picture_height as f64 / VISLINES as f64,
        );

        // Christopher Mosher argues that this should use 33 degrees instead
        // of 103 degrees, but that makes all the colours go green. -- jwz
        let tint = ((103.0 + self.controls.tint) as f64).to_radians();
        self.tint_i = -(tint.cos()) as f32;
        self.tint_q = tint.sin() as f32;

        // Integrate the beam current along each line to get the CRT load,
        // which drives the bloom.
        for lineno in TOP..BOT {
            let Some(job) = self.scan_line(lineno) else {
                continue;
            };
            if self.shrink_pulse_line == Some(lineno) {
                baseload += 0.4;
                self.shrink_pulse_line = None;
            }
            let so = job.signal_offset;
            let mut totsignal = 0.0f32;
            let frac = so & (SUBTOTAL_LEN - 1);
            let p = &self.received[so & !(SUBTOTAL_LEN - 1)..];
            for &v in &p[..frac] {
                totsignal -= v;
            }
            let end0 = so + PIC_LEN;
            let end1 = end0 / SUBTOTAL_LEN;
            for &v in &self.received_sums[so / SUBTOTAL_LEN..end1] {
                totsignal += v;
            }
            let frac = end0 & (SUBTOTAL_LEN - 1);
            let p = &self.received[end0 & !(SUBTOTAL_LEN - 1)..];
            for &v in &p[..frac] {
                totsignal += v;
            }
            totsignal *= self.agc_gain;
            let sl = job.slineno as f32;
            let squeeze = if job.slineno > 184 {
                (sl - 184.0) * (lineno as f32 - 184.0) * 0.001 * self.bottom_squeeze
            } else {
                0.0
            };
            let ncl = 0.95 * self.crt_load[lineno - 1]
                + 0.05 * (baseload + (totsignal - 30000.0) / 100000.0 + squeeze);
            self.crt_load[lineno] = ncl;
        }

        self.paint_lines();
    }

    /// Track horizontal and vertical sync and the colourburst phase.
    fn sync(&mut self) {
        let mut hsync_sample = self.hsync_sample;
        let mut vsync_line = self.vsync_line;
        let cbfc = 1.0f32 / 128.0;

        // Vertical: look for the long sync pulses.
        let mut i: i64 = -32;
        while i < 32 {
            let lineno = (vsync_line as i64 + i).rem_euclid(V as i64) as usize;
            let sp = &self.received[lineno * H..(lineno + 1) * H];
            let filt: f32 = sp.iter().step_by(H / 16).sum::<f32>() * self.agc_gain;
            let osc = (V as i64 + i) as f32 / V as f32;
            if osc >= 1.05 + 0.0002 * filt {
                break;
            }
            i += 1;
        }
        vsync_line = (vsync_line as i64 + i).rem_euclid(V as i64) as usize;

        for lineno in 0..V {
            if lineno > 5 && lineno < V - 3 {
                // Horizontal: find the sync pulse near where we expect it.
                let mut lineno2 = (lineno + vsync_line) % V;
                if lineno2 == 0 {
                    lineno2 = V;
                }
                let base = (lineno2 * H + hsync_sample) as i64;
                let mut i: i64 = -8;
                while i < 8 {
                    let osc = (H as i64 + i) as f32 / H as f32;
                    let at = |k: i64| self.received[(base + k) as usize];
                    let filt = (at(i - 3) + at(i - 2) + at(i - 1) + at(i)) * self.agc_gain;
                    if osc >= 1.005 + 0.0001 * filt {
                        break;
                    }
                    i += 1;
                }
                hsync_sample = (hsync_sample as i64 + i).rem_euclid(H as i64) as usize;
            }

            self.line_hsync_sample[lineno] = (hsync_sample + PIC_START) % H;

            // Now look for the colourburst, which is a few cycles after the
            // H sync pulse, and track its phase.  The burst is 9 cycles
            // long; we look at the middle 5.
            if lineno > 15 {
                let start = lineno * H + (hsync_sample & !3);
                let burst = &self.received[start + CB_START + 8..start + CB_START + (36 - 8)];
                for (i, &sample) in burst.iter().enumerate() {
                    let phase = (CB_START + 8 + i) & 3;
                    self.cb_phase[phase] =
                        self.cb_phase[phase] * (1.0 - cbfc) + sample * self.agc_gain * cbfc;
                }
            }

            let tot: f32 = 0.1 + self.cb_phase.iter().map(|c| c * c).sum::<f32>();
            let cbgain = 32.0 / tot.sqrt();
            for (dst, src) in self.line_cb_phase[lineno].iter_mut().zip(&self.cb_phase) {
                *dst = src * cbgain;
            }
        }

        self.hsync_sample = hsync_sample;
        self.vsync_line = vsync_line;
    }

    /// When the screen height is not a multiple of VISLINES, scan lines map
    /// to different numbers of pixel rows.  This table keeps the total
    /// brightness of each scan line the same regardless.
    fn update_row_levels(&mut self, avgheight: f64) {
        let pu = power_ramp(self.powerup, 3.0, 6.0, 1.0);
        let mut height = 0;
        while (height as f64) < avgheight + 2.0 && height <= MAX_LINEHEIGHT {
            let row = &mut self.row_levels[height];
            for l in row.iter_mut().take(height) {
                l.index = 2;
            }
            if avgheight >= 3.0 {
                row[0].index = 0;
            }
            if avgheight >= 5.0 && height >= 1 {
                row[height - 1].index = 0;
            }
            if avgheight >= 7.0 {
                row[1].index = 1;
                if height >= 2 {
                    row[height - 2].index = 1;
                }
            }
            for l in row.iter_mut().take(height) {
                l.value = (40.0 + LEVELFAC[l.index] * pu) / 256.0;
            }
            height += 1;
        }
    }

    fn scan_line(&self, lineno: usize) -> Option<ScanLine> {
        let slineno = lineno - TOP;
        let uh = self.picture_height as i64;
        let row = |sl: i64| -> i64 {
            ((sl * uh / VISLINES as i64 - uh / 2) as f32 * self.raster_height) as i64 + uh / 2
        };
        let mut ytop = row(slineno as i64);
        let mut ybot = row(slineno as i64 + 1);
        let signal_offset = ((lineno + self.vsync_line) % V) * H + self.line_hsync_sample[lineno];
        if ytop == ybot || ybot < 0 || ytop > uh {
            return None;
        }
        ytop = ytop.max(0);
        ybot = ybot.min(uh).min(ytop + MAX_LINEHEIGHT as i64);
        Some(ScanLine {
            lineno,
            slineno,
            ytop: ytop as usize,
            ybot: ybot as usize,
            signal_offset,
        })
    }

    fn paint_lines(&mut self) {
        let jobs: Vec<ScanLine> = (TOP..BOT).filter_map(|l| self.scan_line(l)).collect();

        // Hand each scan line its own disjoint block of pixel rows.  Rows
        // nothing maps to (above, below, or in gaps) are painted black.
        let w = self.picture_width;
        let mut tasks: Vec<(ScanLine, &mut [u32])> = Vec::with_capacity(jobs.len());
        let mut rest: &mut [u32] = &mut self.image;
        let mut consumed = 0usize;
        for job in jobs {
            if job.ytop < consumed || job.ybot <= job.ytop {
                continue;
            }
            let (gap, r) = rest.split_at_mut((job.ytop - consumed) * w);
            gap.fill(0);
            let (rows, r) = r.split_at_mut((job.ybot - job.ytop) * w);
            rest = r;
            consumed = job.ybot;
            tasks.push((job, rows));
        }
        rest.fill(0);

        let ctx = LineRenderer {
            controls: &self.controls,
            powerup: self.powerup,
            horizontal_desync: self.horizontal_desync,
            raster_height: self.raster_height,
            raster_width: self.raster_width,
            boost: self.boost,
            flash: self.flash,
            tint_i: self.tint_i,
            tint_q: self.tint_q,
            agc_gain: self.agc_gain,
            picture_width: self.picture_width,
            columns: self.columns,
            pixel_repeat: self.pixel_repeat,
            crt_load: &self.crt_load,
            line_cb_phase: &self.line_cb_phase,
            received: &self.received,
            row_levels: &self.row_levels,
            red_values: &self.red_values,
            green_values: &self.green_values,
            blue_values: &self.blue_values,
        };
        let columns = self.columns;
        tasks.into_par_iter().for_each_init(
            || LineBuffers {
                rgb: vec![0.0; columns * 3],
                yiq: vec![Yiq::default(); PIC_LEN + 10],
                delay: vec![0.0; DELAY_LEN],
                level_rows: vec![vec![0u32; w]; 3],
            },
            |scratch, (job, rows)| ctx.draw_line(job, rows, scratch),
        );
    }
}

struct LineBuffers {
    rgb: Vec<f32>,
    yiq: Vec<Yiq>,
    delay: Vec<f32>,
    level_rows: Vec<Vec<u32>>,
}

/// Read-only view of the set's state needed to draw one scan line.
struct LineRenderer<'a> {
    controls: &'a Controls,
    powerup: f32,
    horizontal_desync: f32,
    raster_height: f32,
    raster_width: f32,
    boost: f32,
    flash: f32,
    tint_i: f32,
    tint_q: f32,
    agc_gain: f32,
    picture_width: usize,
    columns: usize,
    pixel_repeat: usize,
    crt_load: &'a [f32],
    line_cb_phase: &'a [[f32; 4]],
    received: &'a [f32],
    row_levels: &'a [[Level; MAX_LINEHEIGHT + 1]; MAX_LINEHEIGHT + 1],
    red_values: &'a [u32],
    green_values: &'a [u32],
    blue_values: &'a [u32],
}

impl LineRenderer<'_> {
    /// Demodulate the composite signal of one line into Y, I and Q.
    ///
    /// Y is the signal low-pass filtered below 3.5 MHz.  I and Q are the
    /// in-phase and quadrature components of the 3.58 MHz subcarrier,
    /// obtained by multiplying by the tracked colourburst reference and
    /// low-pass filtering (I at 1.5 MHz, Q at 0.5 MHz).
    #[allow(clippy::too_many_arguments)]
    fn ntsc_to_yiq(
        &self,
        lineno: usize,
        signal: &[f32],
        phase_correction: usize,
        start: usize,
        end: usize,
        yiq: &mut [Yiq],
        delay: &mut [f32],
    ) {
        // The power-on flash lifts everything towards white.
        let brightness_offset =
            self.controls.brightness * 100.0 - f32::from(BLACK_LEVEL) + self.flash * 120.0;
        let cb = &self.line_cb_phase[lineno];
        let cb_i = (cb[(2 + phase_correction) & 3] - cb[phase_correction & 3]) / 16.0;
        let cb_q = (cb[(3 + phase_correction) & 3] - cb[(1 + phase_correction) & 3]) / 16.0;
        let has_color = cb_i * cb_i + cb_q * cb_q > 2.8;
        let mut demod = [0.0f32; 4];
        if has_color {
            demod[0] = (cb_i * self.tint_i - cb_q * self.tint_q) * self.controls.color;
            demod[1] = (cb_q * self.tint_i + cb_i * self.tint_q) * self.controls.color;
            demod[2] = -demod[0];
            demod[3] = -demod[1];
        }

        // The filters below are infinite impulse response filters designed
        // with mkfilter (http://www-users.cs.york.ac.uk/~fisher/mkfilter).
        // `delay` is walked backwards one sample per step so that d[k] is
        // the value from k samples ago.

        // Filter Y with a 4-pole low-pass Butterworth filter at 3.5 MHz with
        // an extra zero at 3.5 MHz:
        // mkfilter -Bu -Lp -o 4 -a 2.1428571429e-01 0 -Z 2.5e-01 -l
        delay.fill(0.0);
        for (n, i) in (start..end).enumerate() {
            let d = DELAY_BASE - n;
            delay[d] = signal[i] * 0.046_990_424 * self.agc_gain;
            let y = (delay[d + 6] + delay[d])
                + 4.0 * (delay[d + 5] + delay[d + 1])
                + 7.0 * (delay[d + 4] + delay[d + 2])
                + 8.0 * delay[d + 3]
                - 0.017_664_8 * delay[d + 12]
                - 0.486_028_8 * delay[d + 10];
            delay[d + 8] = y;
            yiq[i].y = y + brightness_offset;
        }

        if has_color {
            // Filter I and Q with a 3-pole low-pass Butterworth filter at
            // 1.5 MHz with an extra zero at 3.5 MHz:
            // mkfilter -Bu -Lp -o 3 -a 1.0714285714e-01 0 -Z 2.5000000000e-01 -l
            delay.fill(0.0);
            for (n, i) in (start..end).enumerate() {
                let d = DELAY_BASE - n;
                let sig = signal[i];
                delay[d] = sig * demod[i & 3] * 0.083_333_336;
                let iv = (delay[d + 5] + delay[d])
                    + 3.0 * (delay[d + 4] + delay[d + 1])
                    + 4.0 * (delay[d + 3] + delay[d + 2])
                    - 0.333_333_34 * delay[d + 10];
                delay[d + 8] = iv;
                yiq[i].i = iv;

                delay[d + 16] = sig * demod[(i + 3) & 3] * 0.083_333_336;
                let qv = (delay[d + 21] + delay[d + 16])
                    + 3.0 * (delay[d + 20] + delay[d + 17])
                    + 4.0 * (delay[d + 19] + delay[d + 18])
                    - 0.333_333_34 * delay[d + 26];
                delay[d + 24] = qv;
                yiq[i].q = qv;
            }
        } else {
            for v in &mut yiq[start..end] {
                v.i = 0.0;
                v.q = 0.0;
            }
        }
    }

    fn draw_line(&self, job: ScanLine, rows: &mut [u32], scratch: &mut LineBuffers) {
        let c = self.controls;
        let signal = &self.received[job.signal_offset..];
        let phase_correction = job.signal_offset & 3;

        // Bloom: variations in the horizontal scan width with brightness.
        // Period TVs had a single oscillator generating both the horizontal
        // scan and (during retrace) the high voltage for the beam.  More
        // brightness meant more load, which decreased the deflection.
        let bloom = (-10.0 * self.crt_load[job.lineno]).clamp(-10.0, 2.0);
        // Sync is poor just after vertical retrace, so the top of the
        // picture bends a bit left or right.
        let sl = job.slineno as f32;
        let shift = if job.slineno < 16 {
            self.horizontal_desync * ((-0.17 * sl).exp() * (0.7 + (sl * 0.6).cos()))
        } else {
            0.0
        };

        let visible_width = PIC_LEN as f32 * 0.79 - 5.0 * bloom;
        let middle = (PIC_LEN / 2) as f32 - shift;
        let scan_width = c.width * self.raster_width;

        let scan_columns = ((self.columns as f32 * scan_width) as usize).min(self.columns);
        let scan_left = self.columns / 2 - scan_columns / 2;
        let scan_right = self.columns / 2 + scan_columns / 2;

        let sample_step =
            (((visible_width * 65536.0) / self.columns as f32) as i32 as f32 / scan_width) as i32;
        let scan_start = ((middle - visible_width * 0.5) * 65536.0) as i32;
        let scan_end = (PIC_LEN as i32 - 1) * 65536;
        // Compression and brightening on the right side of the screen, as
        // the beam slows down near the end of the sweep.
        let squish_start = ((middle
            + visible_width * (0.25 + 0.25 * power_ramp(self.powerup, 2.0, 0.0, 1.1) - c.squish))
            * 65536.0) as i32;
        let squish_rate = (self.columns / 15).max(1) as i32;

        let start = ((scan_start >> 16) - 10).max(0) as usize;
        let end = ((scan_end >> 16) + 10) as usize;
        self.ntsc_to_yiq(
            job.lineno,
            signal,
            phase_correction,
            start,
            end,
            &mut scratch.yiq,
            &mut scratch.delay,
        );
        let yiq = &scratch.yiq;

        // Contrast comes up over the first second or two as the tube warms,
        // but the switch-on flash is at full beam current from the start.
        let ramp = power_ramp(self.powerup, 0.6, 0.0, 1.0).max(self.flash);
        let mut gain =
            c.contrast * ramp / (0.5 + 0.5 * self.raster_height) * self.boost * 1024.0 / 100.0;
        let mut step = sample_step;
        let mut i = scan_start;

        let rgb = &mut scratch.rgb;
        rgb[..scan_left * 3].fill(0.0);
        rgb[scan_right * 3..].fill(0.0);
        let mut x = scan_left;
        while i < 0 && x < scan_right {
            rgb[x * 3..x * 3 + 3].fill(0.0);
            i += step;
            x += 1;
        }
        while i < scan_end && x < scan_right {
            let frac = (i & 0xffff) as f32 / 65536.0;
            let inv_frac = 1.0 - frac;
            let sample = (i >> 16) as usize;
            let (a, b) = (yiq[sample], yiq[sample + 1]);
            let luma = a.y * inv_frac + b.y * frac;
            let in_phase = a.i * inv_frac + b.i * frac;
            let quadrature = a.q * inv_frac + b.q * frac;

            // r = y + 0.948 i + 0.624 q
            // g = y - 0.276 i - 0.639 q
            // b = y - 1.105 i + 1.729 q
            let r = (luma + 0.948 * in_phase + 0.624 * quadrature) * gain;
            let g = (luma - 0.276 * in_phase - 0.639 * quadrature) * gain;
            let bl = (luma - 1.105 * in_phase + 1.729 * quadrature) * gain;
            rgb[x * 3] = r.max(0.0);
            rgb[x * 3 + 1] = g.max(0.0);
            rgb[x * 3 + 2] = bl.max(0.0);

            if i >= squish_start {
                step += step / squish_rate;
                gain += gain / squish_rate as f32 / 2.0;
            }
            i += step;
            x += 1;
        }
        rgb[x * 3..scan_right * 3].fill(0.0);

        self.paint_rows(rgb, rows, job.ybot - job.ytop, &mut scratch.level_rows);
    }

    /// Convert one line's linear RGB into pixels for each of the pixel rows
    /// it covers, applying the per-row intensity profile and gamma.
    fn paint_rows(
        &self,
        rgb_row: &[f32],
        pixels: &mut [u32],
        row_count: usize,
        level_rows: &mut [Vec<u32>],
    ) {
        let row_count = row_count.min(MAX_LINEHEIGHT);
        let w = self.picture_width;
        let mut have = [false; 3];
        for (line, row) in pixels.chunks_exact_mut(w).enumerate() {
            let Level { index, value } = self.row_levels[row_count][line];
            if !have[index] {
                let out = &mut level_rows[index];
                out.fill(0);
                let mut px = 0;
                for p in rgb_row.as_chunks::<3>().0 {
                    let ri = ((p[0] * value) as usize).min(CV_MAX - 1);
                    let gi = ((p[1] * value) as usize).min(CV_MAX - 1);
                    let bi = ((p[2] * value) as usize).min(CV_MAX - 1);
                    let pix = self.red_values[ri] | self.green_values[gi] | self.blue_values[bi];
                    out[px..px + self.pixel_repeat].fill(pix);
                    px += self.pixel_repeat;
                }
                have[index] = true;
            }
            row.copy_from_slice(&level_rows[index]);
        }
    }
}

/// Stage 1: fill `rx` with noise plus every received signal, and compute the
/// per-`SUBTOTAL_LEN` sums used for the CRT load.
fn mix_signals(
    rx: &mut [f32],
    subtotals: &mut [f32],
    noiselevel: f64,
    random0: u32,
    random1: u32,
    channel_change_cycles: usize,
    signals: &[Received<'_>],
) {
    rx.par_chunks_mut(MIX_CHUNK)
        .zip(subtotals.par_chunks_mut(MIX_CHUNK / SUBTOTAL_LEN))
        .enumerate()
        .for_each(|(ci, (chunk, sub))| {
            let start = ci * MIX_CHUNK;
            fill_noise(chunk, start, noiselevel, random0);
            for (i, s) in signals.iter().enumerate() {
                let ec = if i == 0 { channel_change_cycles } else { 0 };
                add_station(chunk, start, s, ec, random1);
            }
            for (sum, block) in sub.iter_mut().zip(chunk.as_chunks::<SUBTOTAL_LEN>().0) {
                *sum = block.iter().sum();
            }
        });
}

/// Fill a chunk with snow: the product of two successive uniform samples.
fn fill_noise(chunk: &mut [f32], start: usize, noiselevel: f64, seed: u32) {
    let mut state = rng::seek(rng::FASTRND_A, rng::FASTRND_C, seed, start as u32);
    let noisemul = (noiselevel * 150.0).sqrt() as f32 / 0x7fff_ffff as f32;
    let mut nm1 = rng::centred(state) as f32 * noisemul;
    for p in chunk {
        let nm2 = nm1;
        state = rng::step(state);
        nm1 = rng::centred(state) as f32 * noisemul;
        *p = nm1 * nm2;
    }
}

/// Add one station's signal into a chunk, with ghosting from the reception's
/// FIR filter and, for the first `ec` samples of the frame, the big noisy
/// transition of a channel change.
fn add_station(chunk: &mut [f32], start: usize, s: &Received<'_>, ec: usize, seed: u32) {
    let rec = s.reception;
    let ss = s.input.signal();
    let len = SIGNAL_LEN;
    let end = start + chunk.len();
    let mut si = (start as f64 + rec.ofs).rem_euclid(len as f64) as usize % len;
    let level = rec.level as f32;
    let hfloss = rec.hfloss as f32;
    let mut state = rng::seek(rng::FASTRND_A, rng::FASTRND_C, seed, start as u32);

    let noise_decay = 0.99995f32;
    let mut noise_ampl = 1.3 * noise_decay.powi(start as i32);
    let ec = ec.min(end);

    let mut idx = 0usize;
    // Channel-change transition: noise of constant strength regardless of
    // signal strength, decaying over the frame.
    let mut i = start;
    while i < ec {
        let sig0 = f32::from(ss[si]);
        let noise = rng::centred(state) as f32 * (50.0 / 0x7fff_ffff as f32);
        state = rng::step(state);
        chunk[idx] += sig0 * level * (1.0 - noise_ampl) + noise * noise_ampl;
        noise_ampl *= noise_decay;
        idx += 1;
        si += 1;
        if si >= len {
            si = 0;
        }
        i += 1;
    }

    // Prime the ghosting delay line with the previous four groups of four.
    let mut dp = [0.0f32; 5];
    let mut s2 = si;
    for d in dp.iter_mut().skip(1) {
        s2 = (s2 + len - 4) % len;
        *d = (0..4).map(|k| i32::from(ss[(s2 + k) % len])).sum::<i32>() as f32;
    }

    debug_assert_eq!((chunk.len() - idx) % 4, 0);
    let ghost: [f32; 4] = std::array::from_fn(|k| rec.ghostfir[k] as f32);
    while idx + 4 <= chunk.len() {
        let [sig0, sig1, sig2, sig3] = if si + 4 <= len {
            [ss[si], ss[si + 1], ss[si + 2], ss[si + 3]].map(f32::from)
        } else {
            std::array::from_fn(|k| f32::from(ss[(si + k) % len]))
        };
        dp[0] = sig0 + sig1 + sig2 + sig3;

        // Ghosting typical of RF monitor cables: this corresponds to a
        // pretty long cable.
        let sigr = dp[1] * ghost[0] + dp[2] * ghost[1] + dp[3] * ghost[2] + dp[4] * ghost[3];
        dp[4] = dp[3];
        dp[3] = dp[2];
        dp[2] = dp[1];
        dp[1] = dp[0];

        chunk[idx] += (sig0 + sigr + sig2 * hfloss) * level;
        chunk[idx + 1] += (sig1 + sigr + sig3 * hfloss) * level;
        chunk[idx + 2] += (sig2 + sigr + sig0 * hfloss) * level;
        chunk[idx + 3] += (sig3 + sigr + sig1 * hfloss) * level;

        idx += 4;
        si += 4;
        if si >= len {
            si -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analogtv::input::{Fit, RgbImage};

    fn station(rgb: [u8; 3]) -> Input {
        let mut inp = Input::new();
        inp.setup_sync(true, false);
        let data: Vec<u8> = (0..64 * 48).flat_map(|_| rgb).collect();
        inp.load_image(RgbImage::new(64, 48, &data).unwrap(), Fit::Stretch);
        inp
    }

    fn mean_rgb(tv: &Tv) -> (f64, f64, f64) {
        let p = tv.placement();
        let img = tv.image();
        let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
        let mut n = 0.0;
        for y in p.height / 3..p.height * 2 / 3 {
            for x in p.width / 3..p.width * 2 / 3 {
                let px = img[y * p.width + x];
                r += f64::from((px >> 16) & 0xff);
                g += f64::from((px >> 8) & 0xff);
                b += f64::from(px & 0xff);
                n += 1.0;
            }
        }
        (r / n, g / n, b / n)
    }

    fn run(tv: &mut Tv, inp: &Input, frames: usize) {
        let mut rec = Reception::default();
        rec.update(&mut fastrand::Rng::with_seed(1));
        for _ in 0..frames {
            tv.draw(
                0.0,
                &[Received {
                    reception: &rec,
                    input: inp,
                }],
            );
        }
    }

    #[test]
    fn placement_is_four_by_three() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(7));
        tv.resize(1920, 1080);
        let p = tv.placement();
        assert_eq!(p.height, 1080);
        assert_eq!(p.width, 1440);
        assert_eq!(p.x, 240);
        assert_eq!(p.y, 0);
        assert_eq!(tv.image().len(), 1440 * 1080);
    }

    #[test]
    fn fill_mode_letterboxes_tall_windows() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(7));
        tv.set_aspect(Aspect::Fill);
        tv.resize(600, 1200);
        let p = tv.placement();
        assert_eq!(p.width, 600);
        assert!(p.height < 1200, "{}", p.height);
    }

    #[test]
    fn zero_size_is_harmless() {
        let tv = Tv::new(fastrand::Rng::with_seed(7));
        let mut dst = Vec::new();
        tv.blit(&mut dst, 0, 0);
        let mut tv = tv;
        tv.resize(0, 0);
        tv.draw(0.06, &[]);
        tv.blit(&mut dst, 0, 0);
    }

    #[test]
    fn fill_mode_stretches_widescreen() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(7));
        tv.set_aspect(Aspect::Fill);
        tv.resize(1280, 720);
        let p = tv.placement();
        assert_eq!((p.width, p.height), (1280, 720));
    }

    #[test]
    fn colours_come_through() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(3));
        tv.resize(640, 480);
        let red = station([220, 30, 30]);
        run(&mut tv, &red, 6);
        let (r, g, b) = mean_rgb(&tv);
        assert!(
            r > 120.0 && r > g * 2.0 && r > b * 2.0,
            "red station: {r} {g} {b}"
        );

        let green = station([30, 220, 30]);
        run(&mut tv, &green, 6);
        let (r, g, b) = mean_rgb(&tv);
        assert!(
            g > 100.0 && g > r * 1.3 && g > b * 1.3,
            "green station: {r} {g} {b}"
        );

        let black = station([0, 0, 0]);
        run(&mut tv, &black, 6);
        let (r, g, b) = mean_rgb(&tv);
        assert!(
            r < 30.0 && g < 30.0 && b < 30.0,
            "black station: {r} {g} {b}"
        );
    }

    #[test]
    fn static_is_grey_noise() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(9));
        tv.resize(400, 300);
        for _ in 0..3 {
            tv.draw(0.06, &[]);
        }
        let (r, g, b) = mean_rgb(&tv);
        assert!(r > 10.0, "{r} {g} {b}");
        assert!((r - g).abs() < 25.0 && (g - b).abs() < 25.0, "{r} {g} {b}");
        // and it is not flat
        let p = tv.placement();
        let row = &tv.image()[(p.height / 2) * p.width..(p.height / 2 + 1) * p.width];
        let distinct = row.iter().collect::<std::collections::HashSet<_>>().len();
        assert!(distinct > 20, "{distinct}");
    }

    #[test]
    fn blit_into_a_window_smaller_than_the_picture() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(3));
        tv.resize(64, 48);
        let white = station([255, 255, 255]);
        run(&mut tv, &white, 2);
        let p = tv.placement();
        assert_eq!((p.width, p.height), (266, 200));
        let mut dst = vec![0u32; 64 * 48];
        tv.blit(&mut dst, 64, 48);
        assert!(dst.iter().any(|&px| px != 0));
    }

    #[test]
    fn blit_centres_picture() {
        let mut tv = Tv::new(fastrand::Rng::with_seed(3));
        tv.resize(800, 300);
        let white = station([255, 255, 255]);
        run(&mut tv, &white, 4);
        let mut dst = vec![0xffu32; 800 * 300];
        tv.blit(&mut dst, 800, 300);
        let p = tv.placement();
        assert_eq!((p.width, p.height), (400, 300));
        assert_eq!(dst[150 * 800], 0);
        assert_eq!(dst[150 * 800 + 799], 0);
        assert!(dst[150 * 800 + 400] > 0x404040);
    }
}
