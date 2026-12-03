//! One television set: the thing shown on one monitor.

use std::sync::Arc;
use std::time::Instant;

use crate::analogtv::consts::{H, SIGNAL_LEN};
use crate::analogtv::{Aspect, Controls, Font, Input, Received, Reception, Tv};

use crate::clock::{self, Clock};
use crate::colorbars;
use crate::lineup::{Effect, Lineup, StationRef, Tuning};
use crate::stations::Stations;
use crate::ticker::{self, News, Ticker};

/// Per-set options.
#[derive(Debug, Clone)]
pub struct SetConfig {
    /// How the picture fits the window.
    pub aspect: Aspect,
    /// The front-panel knobs.
    pub controls: Controls,
    /// Simulate the set warming up after power-on.
    pub warmup: bool,
    /// Randomly detune tint and colour a little per set, like the original.
    pub randomize_knobs: bool,
    /// The news ticker.
    pub news: News,
    /// Name shown on the colour bars instead of this machine's hostname.
    pub ident: Option<String>,
}

impl Default for SetConfig {
    fn default() -> Self {
        Self {
            aspect: Aspect::Classic,
            controls: Controls::default(),
            warmup: true,
            randomize_knobs: true,
            news: News::default(),
            ident: None,
        }
    }
}

/// Samples of channel-change noise mixed into the frame after retuning.
const CHANNEL_CHANGE_CYCLES: usize = 200_000;

/// Retuning as a sync-loss transition: the old picture loses vertical hold
/// and rolls, the tuner's noise burst hits, and the new picture rolls in
/// and settles.
#[derive(Debug, Clone, Copy)]
struct Transition {
    /// Set at the first frame rendered after the retune was requested.
    started: Option<Instant>,
    to: usize,
    /// An effect chosen by the director, instead of rolling one.
    effect: Option<Effect>,
    switched: bool,
    /// Rolls up or down.
    direction: f64,
}

impl Transition {
    /// Seconds the old picture rolls before the switch.
    const ROLL_OUT: f32 = 0.6;
    /// Seconds the new picture takes to settle.
    const ROLL_IN: f32 = 1.3;
    /// Scan lines per frame the signal slips while rolling.  The set's
    /// vertical oscillator can only pull in about 32 lines per frame, so
    /// anything faster rolls.
    const SLIP: f64 = 46.0;

    /// Lines per frame of slip at `elapsed` seconds, and whether the
    /// transition is over.
    fn slip(&self, elapsed: f32) -> (f64, bool) {
        if elapsed < Self::ROLL_OUT {
            let u = (elapsed / 0.15).min(1.0) as f64;
            return (Self::SLIP * u, false);
        }
        let u = (elapsed - Self::ROLL_OUT) / Self::ROLL_IN;
        if u >= 1.0 {
            return (0.0, true);
        }
        let rate = if u < 0.5 {
            1.0
        } else {
            (1.0 - (u - 0.5) * 2.0).max(0.0) as f64
        };
        (Self::SLIP * rate, false)
    }
}

/// A television set tuned to one channel of a shared line-up.
pub struct Set {
    tv: Tv,
    stations: Arc<Stations>,
    lineup: Arc<Lineup>,
    bars: Input,
    bars_timestamp: Option<String>,
    font: Font,
    ident: String,
    rng: fastrand::Rng,
    current: usize,
    tuning: Tuning,
    /// A copy of the station's signal that the overlays (clock, ticker)
    /// are encoded into; used instead of the station's own while any
    /// overlay is on.
    overlay_signal: Input,
    /// Live clock for cards with a burnt-in one, and the station raster
    /// with it painted on.
    clock: Option<Clock>,
    clock_raster: Vec<u8>,
    /// News ticker on the current channel, and the raster it composites
    /// onto.
    ticker: Option<Ticker>,
    ticker_raster: Vec<u8>,
    news: News,
    transition: Option<Transition>,
    /// Accumulated timing slip applied to every received signal, in samples.
    roll_offset: f64,
    switched_on: Instant,
    warmup: bool,
    width: usize,
    height: usize,
}

impl std::fmt::Debug for Set {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Set")
            .field("channel", &self.current)
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}

impl Set {
    /// Build a set.  `seed` should differ per monitor so their snow and
    /// reception drift differ.
    pub fn new(stations: Arc<Stations>, lineup: Arc<Lineup>, cfg: &SetConfig, seed: u64) -> Self {
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut tv = Tv::new(fastrand::Rng::with_seed(rng.u64(..)));
        tv.controls = cfg.controls;
        tv.set_aspect(cfg.aspect);
        if cfg.randomize_knobs {
            if rng.u32(0..4) == 0 {
                tv.controls.tint += (rng.f32() * 2.0 - 1.0).powi(7) * 180.0;
            }
            tv.controls.color += rng.f32() * 0.3;
        }
        let mut set = Self {
            tv,
            stations,
            lineup,
            bars: Input::new(),
            bars_timestamp: None,
            font: Font::ugly(),
            ident: cfg.ident.clone().unwrap_or_else(colorbars::ident),
            rng,
            current: 0,
            tuning: Tuning::static_only(),
            overlay_signal: Input::new(),
            clock: None,
            clock_raster: Vec::new(),
            ticker: None,
            ticker_raster: Vec::new(),
            news: cfg.news.clone(),
            transition: None,
            roll_offset: 0.0,
            switched_on: Instant::now(),
            warmup: cfg.warmup,
            width: 0,
            height: 0,
        };
        set.tv.channel_change_cycles = CHANNEL_CHANGE_CYCLES;
        set.tuning = set.tune(0, None);
        set
    }

    /// Swap the dial (a reshuffle); the current channel index keeps
    /// pointing at whatever is there now.
    pub fn set_lineup(&mut self, lineup: Arc<Lineup>) {
        self.lineup = lineup;
    }

    /// Tune `channel` with `forced` effect, the channel's sticky effect, or a
    /// fresh roll, in that order of preference; and maybe a news ticker.
    fn tune(&mut self, channel: usize, forced: Option<Effect>) -> Tuning {
        let tuning = match self.lineup.channels.get(channel) {
            Some(ch) if ch.station != StationRef::Static => {
                let effect = forced
                    .or(ch.effect)
                    .unwrap_or_else(|| Effect::roll(&mut self.rng));
                Tuning::new(ch.station, effect, &mut self.rng)
            }
            _ => Tuning::static_only(),
        };
        let monochrome = match tuning.signals.first().map(|s| s.station) {
            Some(StationRef::Picture(i)) => {
                self.stations.list.get(i).is_some_and(|st| st.monochrome)
            }
            _ => false,
        };
        let family = self.lineup.channels.get(channel).map_or("", |c| c.family());
        let news = self.news.carries(family, monochrome, &mut self.rng);
        self.start_overlays(&tuning, news, channel);
        tuning
    }

    /// Set up the overlays for `tuning`'s picture, which is on the dial at
    /// `channel`: its live clock, if the card has one, and the news ticker
    /// when `news`.  They draw onto a private copy of the station's signal
    /// and raster.
    fn start_overlays(&mut self, tuning: &Tuning, news: bool, channel: usize) {
        self.clock = None;
        self.ticker = None;
        let Some(first) = tuning.signals.first() else {
            return;
        };
        let StationRef::Picture(i) = first.station else {
            return;
        };
        let Some(st) = self.stations.list.get(i) else {
            return;
        };
        self.clock = st.clock.map(Clock::new);
        if news {
            self.ticker = Some(Ticker::new(&self.news, channel, &mut self.rng));
        }
        if self.clock.is_none() && self.ticker.is_none() {
            return;
        }
        self.overlay_signal = if first.scrambled {
            st.scrambled.clone()
        } else {
            st.input.clone()
        };
        if self.clock.is_some() {
            self.clock_raster.clone_from(&st.raster);
        }
        if self.ticker.is_some() {
            self.ticker_raster.clone_from(&st.raster);
        }
    }

    /// Whether the current channel carries the news ticker.
    pub fn has_news(&self) -> bool {
        self.ticker.is_some()
    }

    /// Force the news ticker on or off for the current channel (previews).
    pub fn set_news(&mut self, on: bool) {
        let tuning = self.tuning.clone();
        self.start_overlays(&tuning, on, self.current);
    }

    /// Re-tune the current channel with a chosen effect (for previews).
    pub fn set_effect(&mut self, effect: Effect) {
        let station = self
            .lineup
            .channels
            .get(self.current)
            .map_or(StationRef::Static, |c| c.station);
        self.tuning = Tuning::new(station, effect, &mut self.rng);
        // The overlays' copy of the signal must follow the new effect.
        let news = self.ticker.is_some();
        self.set_news(news);
    }

    /// The reception effect on the current channel (none for static).
    pub fn effect(&self) -> Option<Effect> {
        self.tuning.effect
    }

    /// The name of the current channel.
    pub fn channel_name(&self) -> &str {
        self.lineup
            .channels
            .get(self.current)
            .map_or("", |c| c.name.as_str())
    }

    /// The window is now this many pixels.
    pub fn resize(&mut self, width: usize, height: usize) {
        if (width, height) != (self.width, self.height) {
            self.width = width;
            self.height = height;
            self.tv.resize(width, height);
        }
    }

    /// The window size last given to [`Set::resize`].
    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The channel currently shown.
    pub fn channel(&self) -> usize {
        self.current
    }

    /// The dial this set is tuned across.
    pub fn lineup(&self) -> &Lineup {
        &self.lineup
    }

    /// Number of channels on the dial.
    pub fn channel_count(&self) -> usize {
        self.lineup.len()
    }

    /// Retune: the picture loses sync and rolls, the tuner's noise burst
    /// hits, and the new channel rolls in and locks.  `effect` overrides
    /// the roll (the director uses it to keep monitors in step).
    pub fn set_channel(&mut self, channel: usize, effect: Option<Effect>) {
        if self.lineup.is_empty() {
            return;
        }
        let channel = channel % self.lineup.len();
        let target = self.transition.map_or(self.current, |t| t.to);
        if channel != target {
            self.transition = Some(Transition {
                started: None,
                to: channel,
                effect,
                switched: false,
                direction: if self.rng.bool() { 1.0 } else { -1.0 },
            });
        }
    }

    /// Retune at once, without the transition.
    pub fn set_channel_now(&mut self, channel: usize) {
        if self.lineup.is_empty() {
            return;
        }
        let channel = channel % self.lineup.len();
        self.transition = None;
        if channel != self.current {
            self.current = channel;
            self.tuning = self.tune(channel, None);
            self.tv.channel_change_cycles = CHANNEL_CHANGE_CYCLES;
        }
    }

    /// Whether a retune is in progress.
    pub fn is_retuning(&self) -> bool {
        self.transition.is_some()
    }

    /// Advance the retune transition; returns the timing slip to apply
    /// this frame, in samples.
    fn advance_transition(&mut self, now: Instant) -> f64 {
        let Some(mut t) = self.transition else {
            return 0.0;
        };
        let started = *t.started.get_or_insert(now);
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        if !t.switched && elapsed >= Transition::ROLL_OUT {
            t.switched = true;
            self.current = t.to;
            self.tuning = self.tune(t.to, t.effect);
            self.tv.channel_change_cycles = CHANNEL_CHANGE_CYCLES;
        }
        let (slip, done) = t.slip(elapsed);
        self.transition = if done { None } else { Some(t) };
        slip * t.direction * H as f64
    }

    /// Retune this many channels along the dial, with the transition.
    pub fn step_channel(&mut self, delta: i64) {
        let n = self.lineup.len() as i64;
        if n > 0 {
            let from = self.transition.map_or(self.current, |t| t.to) as i64;
            let next = (from + delta).rem_euclid(n) as usize;
            self.set_channel(next, None);
        }
    }

    /// (Re)start the warm-up from `at`.
    pub fn power_on(&mut self, at: Instant) {
        self.switched_on = at;
    }

    /// Mutable access to the knobs.
    pub fn controls_mut(&mut self) -> &mut Controls {
        &mut self.tv.controls
    }

    /// Render the current frame into `out`, which must be `width * height`
    /// `0x00RRGGBB` pixels for the size last passed to [`Set::resize`].
    pub fn render(&mut self, now: Instant, out: &mut [u32]) {
        let slip = self.advance_transition(now);
        self.roll_offset = (self.roll_offset + slip).rem_euclid(SIGNAL_LEN as f64);
        // While the picture rolls the horizontal sync wobbles at the top too.
        self.tv.flutter_horizontal_desync = slip != 0.0;

        let Self {
            tv,
            stations,
            bars,
            bars_timestamp,
            font,
            ident,
            rng,
            tuning,
            overlay_signal,
            clock,
            clock_raster,
            ticker,
            ticker_raster,
            roll_offset,
            switched_on,
            warmup,
            width,
            height,
            ..
        } = self;

        let elapsed = now.saturating_duration_since(*switched_on).as_secs_f32();
        tv.powerup = if *warmup { elapsed } else { 1000.0 };

        if tuning
            .signals
            .iter()
            .any(|s| s.station == StationRef::ColorBars)
        {
            let stamp = colorbars::timestamp();
            if bars_timestamp.as_deref() != Some(stamp.as_str()) {
                colorbars::draw(bars, font, ident.as_bytes(), stamp.as_bytes(), rng);
                *bars_timestamp = Some(stamp);
            }
        }

        let picture = match tuning.signals.first().map(|s| s.station) {
            Some(StationRef::Picture(i)) => stations.list.get(i),
            _ => None,
        };
        if let Some(st) = picture {
            if let Some(c) = clock
                && clock_raster.len() == st.raster.len()
            {
                let (date, time) = clock::stamp();
                c.draw(&st.raster, clock_raster, overlay_signal, &date, &time);
            }
            if let Some(t) = ticker
                && ticker_raster.len() == st.raster.len()
            {
                // The ticker goes over the clock, so it layers on the raster
                // that already carries it.
                let base: &[u8] = if clock.is_some() {
                    clock_raster
                } else {
                    &st.raster
                };
                t.draw(
                    base,
                    ticker_raster,
                    overlay_signal,
                    now,
                    &ticker::clock(),
                    rng,
                );
            }
        }

        for s in &mut tuning.signals {
            s.reception.drift();
            s.reception.update(rng);
        }

        // Shift every signal by the accumulated slip.
        let receptions: Vec<Reception> = tuning
            .signals
            .iter()
            .map(|s| Reception {
                ofs: s.reception.ofs + *roll_offset,
                ..s.reception.clone()
            })
            .collect();
        let received: Vec<Received<'_>> = tuning
            .signals
            .iter()
            .zip(&receptions)
            .filter_map(|(s, reception)| {
                let input = match s.station {
                    StationRef::Static => return None,
                    StationRef::ColorBars => &*bars,
                    StationRef::Picture(i) => {
                        if ticker.is_some() || clock.is_some() {
                            &*overlay_signal
                        } else {
                            let st = stations.list.get(i)?;
                            if s.scrambled {
                                &st.scrambled
                            } else {
                                &st.input
                            }
                        }
                    }
                };
                Some(Received { reception, input })
            })
            .collect();

        tv.draw(tuning.noise_level, &received);
        tv.blit(out, *width, *height);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analogtv::Fit;
    use crate::lineup::{ColorBars, Dwell};

    #[test]
    fn renders_every_channel() {
        let mut rng = fastrand::Rng::with_seed(2);
        let stations = Stations::builtin(Fit::Letterbox, &mut rng).shared();
        let lineup = Arc::new(Lineup::generate(
            &stations,
            ColorBars::Normal,
            Dwell::default(),
            &mut rng,
        ));
        let cfg = SetConfig {
            warmup: false,
            ..SetConfig::default()
        };
        let mut set = Set::new(stations, lineup, &cfg, 1);
        set.resize(320, 240);
        let mut out = vec![0u32; 320 * 240];
        let t0 = Instant::now();
        for ch in 0..set.channel_count() {
            set.set_channel_now(ch);
            set.render(t0, &mut out);
            assert!(out.iter().any(|&p| p != 0), "channel {ch} is all black");
            if ch == 0 {
                assert_eq!(set.effect(), None);
                assert_eq!(set.channel_name(), "static");
            } else {
                assert!(set.effect().is_some());
            }
        }
        let picture = (0..set.channel_count())
            .find(|&c| matches!(set.lineup.channels[c].station, StationRef::Picture(_)))
            .expect("a picture channel");
        set.set_channel_now(picture);
        set.set_news(true);
        assert!(set.has_news());
        set.render(t0, &mut out);
        set.set_news(false);
        assert!(!set.has_news());
        set.set_channel_now(0);
        set.step_channel(-1);
        assert!(set.is_retuning());
        assert_eq!(set.channel(), 0);
        // The transition clock starts at the next frame; the switch happens
        // part-way through it.
        let t1 = Instant::now();
        set.render(t1, &mut out);
        assert_eq!(set.channel(), 0);
        let later = t1 + std::time::Duration::from_secs_f32(Transition::ROLL_OUT + 0.1);
        set.render(later, &mut out);
        assert_eq!(set.channel(), set.channel_count() - 1);
        assert!(set.is_retuning());
        let done = t1
            + std::time::Duration::from_secs_f32(Transition::ROLL_OUT + Transition::ROLL_IN + 0.1);
        set.render(done, &mut out);
        assert!(!set.is_retuning());
    }
}
