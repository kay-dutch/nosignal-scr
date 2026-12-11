//! The channel line-up: the dial, how long to stay on each channel, and the
//! reception effect rolled each time a channel is tuned.

use std::time::Duration;

use crate::analogtv::Reception;
use crate::analogtv::consts::SIGNAL_LEN;

use crate::stations::Stations;

/// Which signal a receiver is tuned to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum StationRef {
    /// Nothing on the air: snow.
    Static,
    /// The colour-bar station generated locally by each set.
    ColorBars,
    /// Index into [`Stations`].
    Picture(usize),
}

/// One channel on the dial.
#[derive(Debug, Clone)]
pub struct Channel {
    /// What this channel receives.
    pub station: StationRef,
    /// Shown in logs and dumps.
    pub name: String,
    /// Pictures of the same family (e.g. a series of posters) never follow
    /// one another on the dial.
    family: String,
    /// The effect this channel always gets, when effects stick to channels.
    pub effect: Option<Effect>,
}

/// How colour bars are mixed into the line-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ColorBars {
    /// One colour-bar channel among the pictures.
    #[default]
    Normal,
    /// Static and colour bars only.
    Only,
    /// No colour bars.
    None,
}

/// How long channels are shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dwell {
    /// Time on each channel during the first pass over the dial.
    pub initial: Duration,
    /// Added every time the dial wraps around.
    pub step: Duration,
    /// Never longer than this.
    pub max: Duration,
}

impl Default for Dwell {
    fn default() -> Self {
        Self {
            initial: Duration::from_secs(20),
            step: Duration::from_secs(1),
            max: Duration::from_secs(600),
        }
    }
}

/// The dial, shared (by value) by every set.
#[derive(Debug, Clone)]
pub struct Lineup {
    /// The channels, in dial order; channel 0 is static.
    pub channels: Vec<Channel>,
    /// How long channels are shown.
    pub dwell: Dwell,
}

impl Lineup {
    /// Build the dial: static first, then the pictures (and colour bars) in
    /// a random order with no two of a family adjacent.
    pub fn generate(
        stations: &Stations,
        colorbars: ColorBars,
        dwell: Dwell,
        rng: &mut fastrand::Rng,
    ) -> Self {
        let mut rest: Vec<Channel> = Vec::new();
        if colorbars != ColorBars::Only {
            rest.extend(stations.list.iter().enumerate().map(|(i, s)| Channel {
                station: StationRef::Picture(i),
                name: s.name.clone(),
                family: family_of(&s.name),
                effect: None,
            }));
        }
        if colorbars != ColorBars::None {
            rest.push(Channel {
                station: StationRef::ColorBars,
                name: "colour bars".into(),
                family: "colour bars".into(),
                effect: None,
            });
        }
        rng.shuffle(&mut rest);
        separate_families(&mut rest, rng);

        let mut channels = vec![Channel {
            station: StationRef::Static,
            name: "static".into(),
            family: "static".into(),
            effect: None,
        }];
        channels.extend(rest);
        Self { channels, dwell }
    }

    /// A random channel other than `current`, preferring one from another
    /// family than the channel showing now.
    pub fn random_next(&self, current: usize, rng: &mut fastrand::Rng) -> usize {
        let n = self.channels.len();
        if n < 2 {
            return 0;
        }
        let family = self.channels.get(current).map(|c| c.family.as_str());
        let candidates: Vec<usize> = (0..n)
            .filter(|&i| i != current && self.channels[i].family.as_str() != family.unwrap_or(""))
            .collect();
        if candidates.is_empty() {
            let i = rng.usize(0..n - 1);
            return if i >= current { i + 1 } else { i };
        }
        candidates[rng.usize(0..candidates.len())]
    }

    /// Like [`Lineup::random_next`], but never a channel receiving one of
    /// the `busy` stations (what the other monitors show), so screens that
    /// each pick their own random channels never show the same one.  When
    /// every other channel is busy (fewer stations than screens), any
    /// random channel will do.
    pub fn random_next_avoiding(
        &self,
        current: usize,
        busy: &[StationRef],
        rng: &mut fastrand::Rng,
    ) -> usize {
        let free = |i: usize| i != current && !busy.contains(&self.channels[i].station);
        let family = self.channels.get(current).map(|c| c.family.as_str());
        let other_family: Vec<usize> = (0..self.channels.len())
            .filter(|&i| free(i) && Some(self.channels[i].family.as_str()) != family)
            .collect();
        if !other_family.is_empty() {
            return other_family[rng.usize(0..other_family.len())];
        }
        let any: Vec<usize> = (0..self.channels.len()).filter(|&i| free(i)).collect();
        if !any.is_empty() {
            return any[rng.usize(0..any.len())];
        }
        self.random_next(current, rng)
    }

    /// Deal every channel a fixed effect, for the "effects stick to the
    /// channel" mode.
    pub fn with_sticky_effects(mut self, rng: &mut fastrand::Rng) -> Self {
        for ch in &mut self.channels {
            if ch.station != StationRef::Static {
                ch.effect = Some(Effect::roll(rng));
            }
        }
        self
    }

    /// The same channels in a new random order: static stays first, and
    /// no two of a family are adjacent.  Sticky effects travel with their
    /// channels.
    pub fn reshuffled(&self, rng: &mut fastrand::Rng) -> Self {
        let mut rest: Vec<Channel> = self
            .channels
            .iter()
            .filter(|c| c.station != StationRef::Static)
            .cloned()
            .collect();
        rng.shuffle(&mut rest);
        separate_families(&mut rest, rng);
        let mut channels: Vec<Channel> = self
            .channels
            .iter()
            .filter(|c| c.station == StationRef::Static)
            .cloned()
            .collect();
        channels.extend(rest);
        Self {
            channels,
            dwell: self.dwell,
        }
    }

    /// Number of channels on the dial.
    pub fn len(&self) -> usize {
        self.channels.len()
    }

    /// Whether the dial has no channels at all.
    pub fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    /// How long to stay on `channel` during pass `cycle` (0 = first pass).
    pub fn dwell_for(&self, channel: usize, cycle: u32) -> Duration {
        let Some(ch) = self.channels.get(channel) else {
            return self.dwell.initial;
        };
        if ch.station == StationRef::Static {
            // Snow does not get more interesting with time: always short.
            return Duration::from_secs(3).min(self.dwell.initial);
        }
        (self.dwell.initial + self.dwell.step * cycle).min(self.dwell.max)
    }
}

impl Channel {
    /// The picture family: the name without its trailing number, so
    /// "use linux 3" is "use linux".
    pub fn family(&self) -> &str {
        &self.family
    }
}

/// "use linux 3" -> "use linux"; "ptv 01" -> "ptv"; "ueit" -> "ueit".
fn family_of(name: &str) -> String {
    let trimmed = name
        .trim_end()
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches([' ', '-', '_', '.']);
    let f = if trimmed.is_empty() { name } else { trimmed };
    f.to_ascii_lowercase()
}

/// Reorder so that no two neighbours (including last/first, since the dial
/// wraps) share a family, as far as the mix allows.
fn separate_families(v: &mut [Channel], rng: &mut fastrand::Rng) {
    let n = v.len();
    if n < 3 {
        return;
    }
    for _attempt in 0..8 {
        let mut clashes = 0;
        for i in 0..n {
            let prev = (i + n - 1) % n;
            if v[i].family != v[prev].family {
                continue;
            }
            // Find a j whose swap fixes i without creating a new clash.
            let fixed = (0..n).filter(|&j| j != i && j != prev).find(|&j| {
                let jp = (j + n - 1) % n;
                let jn = (j + 1) % n;
                let next = (i + 1) % n;
                v[j].family != v[prev].family
                    && (next == j || v[j].family != v[next].family)
                    && v[i].family != v[jp].family
                    && (jn == i || v[i].family != v[jn].family)
            });
            match fixed {
                Some(j) => v.swap(i, j),
                None => clashes += 1,
            }
        }
        if clashes == 0 {
            return;
        }
        rng.shuffle(v);
    }
}

/// A reception effect, rolled when a channel is tuned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Effect {
    /// Strong signal, a little snow.
    Clean,
    /// Weak signal with plenty of snow.
    Snowy,
    /// Barely there: a picture haunting the static.
    Weak,
    /// Multipath: edges echoed a few pixels to the right, drifting.
    Ghost,
    /// A second, delayed copy of the same picture sliding across.
    Echo,
    /// Scrambled: the sync pulses are missing, so the set never locks.
    Scrambled,
}

impl Effect {
    /// The effect's name, as used on the command line and in logs.
    pub fn name(self) -> &'static str {
        match self {
            Effect::Clean => "clean",
            Effect::Snowy => "snowy",
            Effect::Weak => "weak",
            Effect::Ghost => "ghost",
            Effect::Echo => "echo",
            Effect::Scrambled => "scrambled",
        }
    }

    /// Parse a name as printed by [`Effect::name`].
    pub fn parse(name: &str) -> Option<Self> {
        [
            Effect::Clean,
            Effect::Snowy,
            Effect::Weak,
            Effect::Ghost,
            Effect::Echo,
            Effect::Scrambled,
        ]
        .into_iter()
        .find(|e| e.name().eq_ignore_ascii_case(name))
    }

    /// Roll an effect for a picture or colour-bar channel.
    pub fn roll(rng: &mut fastrand::Rng) -> Self {
        match rng.u32(0..100) {
            0..=34 => Effect::Clean,
            35..=54 => Effect::Snowy,
            55..=59 => Effect::Weak,
            60..=79 => Effect::Ghost,
            80..=94 => Effect::Echo,
            _ => Effect::Scrambled,
        }
    }
}

fn make_signal(
    station: StationRef,
    level: f64,
    multipath: f64,
    freqerr: f64,
    scrambled: bool,
    rng: &mut fastrand::Rng,
) -> Signal {
    Signal {
        station,
        scrambled,
        reception: Reception {
            level,
            ofs: rng.usize(0..SIGNAL_LEN) as f64,
            multipath,
            freqerr,
            ..Reception::default()
        },
    }
}

/// One signal arriving at the set.
#[derive(Debug, Clone)]
pub struct Signal {
    /// Which station is transmitting.
    pub station: StationRef,
    /// Use the station's scrambled transmission.
    pub scrambled: bool,
    /// How the signal arrives at the set.
    pub reception: Reception,
}

/// What the set receives on a channel once an effect has been applied.
#[derive(Debug, Clone)]
pub struct Tuning {
    /// The effect in play, or none for static.
    pub effect: Option<Effect>,
    /// Zero, one or two signals arriving at once.
    pub signals: Vec<Signal>,
    /// Snow level mixed into the signal.
    pub noise_level: f64,
}

impl Tuning {
    /// Static: nothing but snow.
    pub fn static_only() -> Self {
        Self {
            effect: None,
            signals: Vec::new(),
            noise_level: 0.08,
        }
    }

    /// Tune `station` with `effect`.
    pub fn new(station: StationRef, effect: Effect, rng: &mut fastrand::Rng) -> Self {
        if station == StationRef::Static {
            return Self::static_only();
        }
        // The colour-bar generator has no scrambled transmission.
        let effect = if station == StationRef::ColorBars && effect == Effect::Scrambled {
            Effect::Clean
        } else {
            effect
        };
        let (signals, noise_level) = match effect {
            Effect::Clean => (
                vec![make_signal(
                    station,
                    0.9 + rng.f64() * 0.5,
                    0.0,
                    0.0,
                    false,
                    rng,
                )],
                0.04,
            ),
            Effect::Snowy => (
                vec![make_signal(
                    station,
                    0.28 + rng.f64() * 0.2,
                    rng.f64() * 0.3,
                    0.0,
                    false,
                    rng,
                )],
                0.09,
            ),
            Effect::Weak => (
                vec![make_signal(
                    station,
                    0.08 + rng.f64() * 0.1,
                    0.0,
                    0.0,
                    false,
                    rng,
                )],
                0.07,
            ),
            Effect::Ghost => (
                vec![make_signal(
                    station,
                    0.8 + rng.f64() * 0.4,
                    0.5 + rng.f64() * 0.5,
                    0.0,
                    false,
                    rng,
                )],
                0.05,
            ),
            Effect::Echo => (
                vec![
                    make_signal(
                        station,
                        0.9 + rng.f64() * 0.3,
                        rng.f64() * 0.2,
                        0.0,
                        false,
                        rng,
                    ),
                    // Faint, or its sync pulses tear the main picture apart.
                    make_signal(
                        station,
                        0.06 + rng.f64() * 0.1,
                        0.0,
                        (rng.f64() * 2.0 - 1.0) * 1.5,
                        false,
                        rng,
                    ),
                ],
                0.05,
            ),
            Effect::Scrambled => (
                vec![make_signal(
                    station,
                    0.9 + rng.f64() * 0.3,
                    0.0,
                    0.0,
                    true,
                    rng,
                )],
                0.05,
            ),
        };
        Self {
            effect: Some(effect),
            signals,
            noise_level,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analogtv::Input;
    use crate::stations::Station;

    fn stations(names: &[&str]) -> Stations {
        Stations {
            list: names
                .iter()
                .map(|n| Station {
                    name: n.to_string(),
                    input: Input::new(),
                    scrambled: Input::new(),
                    raster: Vec::new(),
                    clock: None,
                    monochrome: false,
                })
                .collect(),
        }
    }

    #[test]
    fn random_next_avoiding_skips_busy_stations() {
        let s = stations(&["ueit", "ptv 01", "bnt", "multiburst"]);
        let mut rng = fastrand::Rng::with_seed(1);
        let l = Lineup::generate(&s, ColorBars::Normal, Dwell::default(), &mut rng);
        let all: Vec<StationRef> = l.channels.iter().map(|c| c.station).collect();
        for seed in 0..200 {
            let mut rng = fastrand::Rng::with_seed(seed);
            // Two other screens show the first two non-static channels.
            let busy = [all[1], all[2]];
            let c = l.random_next_avoiding(3, &busy, &mut rng);
            assert_ne!(c, 3, "never the channel showing now");
            assert!(
                !busy.contains(&l.channels[c].station),
                "seed {seed}: picked a busy station"
            );
        }
        // Everything else busy: any other channel will do.
        let mut rng = fastrand::Rng::with_seed(2);
        let c = l.random_next_avoiding(0, &all, &mut rng);
        assert_ne!(c, 0);
    }

    #[test]
    fn families() {
        assert_eq!(family_of("use linux 3"), "use linux");
        assert_eq!(family_of("ptv 01"), "ptv");
        assert_eq!(family_of("ueit"), "ueit");
        assert_eq!(family_of("resolution chart 0249"), "resolution chart");
    }

    #[test]
    fn static_first_and_families_separated() {
        let s = stations(&[
            "use linux 1",
            "use linux 2",
            "use linux 3",
            "use linux 4",
            "ueit",
            "ptv 01",
            "tve 01",
            "bnt",
            "multiburst",
        ]);
        for seed in 0..40 {
            let mut rng = fastrand::Rng::with_seed(seed);
            let l = Lineup::generate(&s, ColorBars::Normal, Dwell::default(), &mut rng);
            assert_eq!(l.channels[0].station, StationRef::Static);
            assert_eq!(l.len(), s.list.len() + 2);
            let n = l.len();
            for i in 1..n {
                let prev = if i == 1 { n - 1 } else { i - 1 };
                assert_ne!(
                    l.channels[i].family,
                    l.channels[prev].family,
                    "seed {seed}: {:?}",
                    l.channels.iter().map(|c| &c.name).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn reshuffle_keeps_static_first_and_sticky_effects() {
        let s = stations(&[
            "use linux 1",
            "use linux 2",
            "ueit",
            "ptv 01",
            "tve 01",
            "bnt",
        ]);
        let mut rng = fastrand::Rng::with_seed(8);
        let l = Lineup::generate(&s, ColorBars::Normal, Dwell::default(), &mut rng)
            .with_sticky_effects(&mut rng);
        assert!(l.channels.iter().skip(1).all(|c| c.effect.is_some()));
        assert_eq!(l.channels[0].effect, None);
        let r = l.reshuffled(&mut rng);
        assert_eq!(r.len(), l.len());
        assert_eq!(r.channels[0].station, StationRef::Static);
        for c in &l.channels {
            let moved = r.channels.iter().find(|x| x.station == c.station).unwrap();
            assert_eq!(moved.effect, c.effect);
        }
    }

    #[test]
    fn random_next_avoids_current_and_family() {
        let s = stations(&["use linux 1", "use linux 2", "ueit"]);
        let mut rng = fastrand::Rng::with_seed(2);
        let l = Lineup::generate(&s, ColorBars::None, Dwell::default(), &mut rng);
        let a = l
            .channels
            .iter()
            .position(|c| c.name == "use linux 1")
            .unwrap();
        for _ in 0..50 {
            let next = l.random_next(a, &mut rng);
            assert_ne!(next, a);
            assert!(
                !l.channels[next].name.starts_with("use linux"),
                "{}",
                l.channels[next].name
            );
        }
    }

    #[test]
    fn dwell_grows_and_caps() {
        let s = stations(&["a", "b"]);
        let mut rng = fastrand::Rng::with_seed(1);
        let l = Lineup::generate(&s, ColorBars::None, Dwell::default(), &mut rng);
        assert_eq!(l.dwell_for(1, 0), Duration::from_secs(20));
        assert_eq!(l.dwell_for(1, 5), Duration::from_secs(25));
        assert_eq!(l.dwell_for(1, 10_000), Duration::from_secs(600));
        // Static never grows.
        assert_eq!(l.dwell_for(0, 0), Duration::from_secs(3));
        assert_eq!(l.dwell_for(0, 100), Duration::from_secs(3));
    }

    #[test]
    fn colorbars_only_and_none() {
        let s = stations(&["a", "b"]);
        let mut rng = fastrand::Rng::with_seed(1);
        let only = Lineup::generate(&s, ColorBars::Only, Dwell::default(), &mut rng);
        assert_eq!(only.len(), 2);
        assert_eq!(only.channels[1].station, StationRef::ColorBars);
        let none = Lineup::generate(&s, ColorBars::None, Dwell::default(), &mut rng);
        assert!(
            none.channels
                .iter()
                .all(|c| c.station != StationRef::ColorBars)
        );
    }

    #[test]
    fn effects_produce_signals() {
        let mut rng = fastrand::Rng::with_seed(4);
        let t = Tuning::new(StationRef::Picture(0), Effect::Echo, &mut rng);
        assert_eq!(t.signals.len(), 2);
        assert!(t.signals[1].reception.freqerr != 0.0);
        let t = Tuning::new(StationRef::Picture(0), Effect::Scrambled, &mut rng);
        assert!(t.signals[0].scrambled);
        let t = Tuning::new(StationRef::ColorBars, Effect::Scrambled, &mut rng);
        assert_eq!(t.effect, Some(Effect::Clean));
        assert!(
            Tuning::new(StationRef::Static, Effect::Clean, &mut rng)
                .signals
                .is_empty()
        );
    }
}
