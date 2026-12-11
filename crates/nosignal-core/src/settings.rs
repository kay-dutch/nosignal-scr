//! User settings, kept between runs in a small TOML file.
//!
//! Every field has a default and unknown keys are ignored, so a file written
//! by an older or newer version still loads.  `version` records the layout
//! that wrote the file, for migrations later.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// When the dial is shuffled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Shuffle {
    /// Once, when the saver starts.
    Launch,
    /// Again every time the dial wraps around.  The default (the owner's
    /// choice, 2026-12-03).
    #[default]
    Cycle,
    /// No dial at all: every change picks a channel at random.
    Random,
}

/// How channel changes travel across several monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum Walk {
    /// The leftmost monitor retunes first.
    #[default]
    LeftToRight,
    /// The rightmost monitor retunes first.
    RightToLeft,
    /// A direction is picked for each change.
    Random,
    /// No walk: every monitor changes channel on its own, at its own
    /// times, on a dial of its own (users asked for every screen picking
    /// random channels, 2026-12-10: this with `Shuffle::Random`).
    Independent,
}

/// How reception effects are assigned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum EffectsMode {
    /// A fresh roll every time any set tunes a channel.
    Random,
    /// Each channel keeps the effect it was dealt, on every monitor and
    /// every visit.
    Stick,
    /// All monitors show the same effect at the same time.  The default
    /// (the owner's choice, 2026-12-03).
    #[default]
    Single,
}

/// The largest number of monitors the per-monitor switches cover.
pub const MAX_MONITORS: usize = 4;

/// The transition delays the dialogs offer, in seconds.
pub const RIPPLE_CHOICES: [f32; 3] = [0.5, 1.0, 3.0];

impl Shuffle {
    /// Every choice, in dialog order.
    pub const ALL: [Shuffle; 3] = [Shuffle::Launch, Shuffle::Cycle, Shuffle::Random];

    /// Position in [`Shuffle::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    /// The choice at `index` in [`Shuffle::ALL`], or the default.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

impl Walk {
    /// Every choice, in dialog order.
    pub const ALL: [Walk; 4] = [
        Walk::LeftToRight,
        Walk::RightToLeft,
        Walk::Random,
        Walk::Independent,
    ];

    /// Position in [`Walk::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    /// The choice at `index` in [`Walk::ALL`], or the default.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

impl EffectsMode {
    /// Every choice, in dialog order.
    pub const ALL: [EffectsMode; 3] =
        [EffectsMode::Random, EffectsMode::Stick, EffectsMode::Single];

    /// Position in [`EffectsMode::ALL`].
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|&s| s == self).unwrap_or(0)
    }

    /// The choice at `index` in [`EffectsMode::ALL`], or the default.
    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or_default()
    }
}

/// Everything the settings dialog edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Layout version of the file.
    pub version: u32,
    /// When the dial is shuffled.
    pub shuffle: Shuffle,
    /// How channel changes travel across monitors.
    pub walk: Walk,
    /// How reception effects are assigned.
    pub effects: EffectsMode,
    /// Whether each monitor (left to right) runs the saver.
    pub monitors: [bool; MAX_MONITORS],
    /// Seconds between one monitor retuning and the next.
    pub ripple: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            shuffle: Shuffle::default(),
            walk: Walk::default(),
            effects: EffectsMode::default(),
            monitors: [true; MAX_MONITORS],
            ripple: 0.5,
        }
    }
}

/// Why settings could not be saved.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SettingsError {
    /// No settings directory could be determined on this system.
    #[error("no settings directory on this system")]
    NoDirectory,
    /// The file or its directory could not be written.
    #[error("could not write {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The settings could not be encoded.
    #[error("could not encode settings: {0}")]
    Encode(#[from] toml::ser::Error),
}

impl Settings {
    /// Where the settings live: `~/Library/Application Support/NoSignal`
    /// on macOS, `%APPDATA%\NoSignal` on Windows, `$XDG_CONFIG_HOME/nosignal`
    /// (or `~/.config/nosignal`) elsewhere.
    pub fn path() -> Option<PathBuf> {
        let dir = if cfg!(target_os = "macos") {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join("Library/Application Support/NoSignal"))
        } else if cfg!(windows) {
            std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("NoSignal"))
        } else {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
                .map(|c| c.join("nosignal"))
        }?;
        Some(dir.join("settings.toml"))
    }

    /// Load the saved settings, or the defaults when there is no file.  A
    /// file that cannot be read or parsed is logged and treated as absent.
    pub fn load() -> Self {
        match Self::path() {
            Some(path) => Self::load_from(&path),
            None => Self::default(),
        }
    }

    /// Load from a specific file (see [`Settings::load`]).
    pub fn load_from(path: &std::path::Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).unwrap_or_else(|e| {
                tracing::warn!(path = %path.display(), error = %e, "settings file is not valid; using defaults");
                Self::default()
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "could not read settings; using defaults");
                Self::default()
            }
        }
    }

    /// Parse the TOML text of a settings file.  The result is normalised
    /// (see [`Settings::normalized`]).
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str::<Self>(text).map(Self::normalized)
    }

    /// A copy with impossible choices repaired: with every monitor switched
    /// off nothing would ever show, so the first one is switched back on;
    /// a nonsensical transition delay falls back to the default.
    pub fn normalized(mut self) -> Self {
        if !self.monitors.iter().any(|&m| m) {
            self.monitors[0] = true;
        }
        if !self.ripple.is_finite() || self.ripple < 0.0 {
            self.ripple = Self::default().ripple;
        }
        self
    }

    /// Position of the current transition delay in [`RIPPLE_CHOICES`]
    /// (the closest one).
    pub fn ripple_index(&self) -> usize {
        RIPPLE_CHOICES
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (**a - self.ripple)
                    .abs()
                    .partial_cmp(&(**b - self.ripple).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map_or(0, |(i, _)| i)
    }

    /// Set the transition delay to the choice at `index` in
    /// [`RIPPLE_CHOICES`].
    pub fn set_ripple_index(&mut self, index: usize) {
        self.ripple = RIPPLE_CHOICES
            .get(index)
            .copied()
            .unwrap_or(RIPPLE_CHOICES[0]);
    }

    /// Encode as TOML.
    pub fn to_toml(&self) -> Result<String, toml::ser::Error> {
        toml::to_string_pretty(self)
    }

    /// Write the settings file, creating its directory.  What is written is
    /// normalised (see [`Settings::normalized`]).
    pub fn save(&self) -> Result<(), SettingsError> {
        let path = Self::path().ok_or(SettingsError::NoDirectory)?;
        self.save_to(&path)
    }

    /// Write to a specific file (see [`Settings::save`]).
    pub fn save_to(&self, path: &std::path::Path) -> Result<(), SettingsError> {
        let io = |source| SettingsError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        std::fs::write(path, self.clone().normalized().to_toml()?).map_err(io)?;
        tracing::info!(path = %path.display(), "settings saved");
        Ok(())
    }

    /// The transition delay as a `Duration`, clamped to something sane.
    pub fn ripple(&self) -> std::time::Duration {
        let secs = if self.ripple.is_finite() {
            self.ripple.clamp(0.0, 10.0)
        } else {
            0.5
        };
        std::time::Duration::from_secs_f32(secs)
    }

    /// Whether monitor `index` (left to right) runs the saver.  Monitors
    /// beyond the switches always do.
    pub fn monitor_enabled(&self, index: usize) -> bool {
        self.monitors.get(index).copied().unwrap_or(true)
    }

    /// Which of `connected` monitors run the saver; see
    /// [`active_monitors`].
    pub fn monitors_for(&self, connected: usize) -> Vec<bool> {
        active_monitors(&self.monitors, connected)
    }
}

/// Which of `connected` monitors (left to right) run the saver, given the
/// per-monitor `switches`: a monitor past the end of the switches is on,
/// and when the switches leave every *connected* monitor off (monitor 1
/// unticked on a one-screen machine, say, with only 2 to 4 ticked) the
/// first one runs anyway, so the saver always shows on at least one
/// screen.  Empty when nothing is connected.
pub fn active_monitors(switches: &[bool], connected: usize) -> Vec<bool> {
    let mut on: Vec<bool> = (0..connected)
        .map(|i| switches.get(i).copied().unwrap_or(true))
        .collect();
    if !on.iter().any(|&m| m)
        && let Some(first) = on.first_mut()
    {
        *first = true;
    }
    on
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let s = Settings {
            shuffle: Shuffle::Cycle,
            walk: Walk::RightToLeft,
            effects: EffectsMode::Stick,
            monitors: [true, false, true, true],
            ripple: 3.0,
            ..Settings::default()
        };
        let text = s.to_toml().unwrap();
        assert!(text.contains("shuffle = \"cycle\""), "{text}");
        assert_eq!(Settings::parse(&text).unwrap(), s);
    }

    #[test]
    fn missing_and_unknown_keys_are_fine() {
        let s = Settings::parse("walk = \"random\"\nfuture_option = 3\n").unwrap();
        assert_eq!(s.walk, Walk::Random);
        // A missing key takes the default.
        assert_eq!(s.shuffle, Shuffle::default());
        assert_eq!(s.monitors, [true; 4]);
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
        assert!(Settings::parse("walk = \"sideways\"").is_err());
    }

    #[test]
    fn every_option_survives_text_and_file_round_trips() {
        let dir =
            std::env::temp_dir().join(format!("nosignal-settings-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut n = 0;
        for shuffle in Shuffle::ALL {
            for walk in Walk::ALL {
                for effects in EffectsMode::ALL {
                    for (k, ripple) in RIPPLE_CHOICES.into_iter().enumerate() {
                        let monitors = [true, n % 2 == 0, n % 3 == 0, n % 5 == 0];
                        let s = Settings {
                            shuffle,
                            walk,
                            effects,
                            ripple,
                            monitors,
                            ..Settings::default()
                        };
                        assert_eq!(Settings::parse(&s.to_toml().unwrap()).unwrap(), s);
                        s.save_to(&path).unwrap();
                        let back = Settings::load_from(&path);
                        assert_eq!(back, s, "file round trip");
                        assert_eq!(back.ripple_index(), k);
                        assert_eq!(
                            (
                                back.shuffle.index(),
                                back.walk.index(),
                                back.effects.index()
                            ),
                            (shuffle.index(), walk.index(), effects.index())
                        );
                        n += 1;
                    }
                }
            }
        }
        assert_eq!(
            n,
            Shuffle::ALL.len() * Walk::ALL.len() * EffectsMode::ALL.len() * RIPPLE_CHOICES.len()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn index_mappings_are_bijective() {
        for (i, s) in Shuffle::ALL.into_iter().enumerate() {
            assert_eq!(Shuffle::from_index(i), s);
            assert_eq!(s.index(), i);
        }
        for (i, w) in Walk::ALL.into_iter().enumerate() {
            assert_eq!(Walk::from_index(i), w);
            assert_eq!(w.index(), i);
        }
        for (i, e) in EffectsMode::ALL.into_iter().enumerate() {
            assert_eq!(EffectsMode::from_index(i), e);
            assert_eq!(e.index(), i);
        }
        assert_eq!(Shuffle::from_index(99), Shuffle::default());
        let mut s = Settings::default();
        s.set_ripple_index(2);
        assert_eq!(s.ripple, 3.0);
        assert_eq!(s.ripple_index(), 2);
    }

    #[test]
    fn at_least_one_connected_monitor_runs() {
        // The switches as they are when a ticked monitor is connected.
        assert_eq!(
            active_monitors(&[true, false, true, true], 3),
            [true, false, true]
        );
        assert_eq!(
            active_monitors(&[false, true, false, false], 2),
            [false, true]
        );
        // Only monitors that are not connected are ticked: the first runs.
        assert_eq!(active_monitors(&[false, true, true, true], 1), [true]);
        assert_eq!(
            active_monitors(&[false, false, true, true], 2),
            [true, false]
        );
        // More monitors than switches: the extra ones are on.
        assert_eq!(
            active_monitors(&[false, true, false, false], 6),
            [false, true, false, false, true, true]
        );
        assert!(active_monitors(&[true; 4], 0).is_empty());
        // "2 and 3" ticked: a laptop alone runs its one screen; with three
        // screens 2 and 3 run; a fourth screen past the switches runs too.
        assert_eq!(active_monitors(&[false, true, true], 1), [true]);
        assert_eq!(
            active_monitors(&[false, true, true], 3),
            [false, true, true]
        );
        assert_eq!(
            active_monitors(&[false, true, true], 4),
            [false, true, true, true]
        );
        assert!(active_monitors(&[false, true, true], 0).is_empty());
        let s = Settings {
            monitors: [false, true, true, true],
            ..Settings::default()
        };
        assert_eq!(s.monitors_for(1), [true]);
    }

    #[test]
    fn saving_with_every_screen_off_saves_the_first_on() {
        // The rule for all our savers (2026-12-11): the boxes tick freely
        // and Save always saves; none ticked saves the first one on.
        let dir = std::env::temp_dir().join(format!("nosignal-save-rule-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let none = Settings {
            monitors: [false; MAX_MONITORS],
            ..Settings::default()
        };
        none.save_to(&path).unwrap();
        assert_eq!(
            Settings::load_from(&path).monitors,
            [true, false, false, false]
        );
        // "2 only" stays "2 only".
        let two = Settings {
            monitors: [false, true, false, false],
            ..Settings::default()
        };
        two.save_to(&path).unwrap();
        assert_eq!(
            Settings::load_from(&path).monitors,
            [false, true, false, false]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn at_least_one_monitor_stays_on() {
        // Parsing repairs an all-off file.
        let s = Settings::parse("monitors = [false, false, false, false]").unwrap();
        assert_eq!(s.monitors, [true, false, false, false]);
        // Saving repairs it too.
        let dir =
            std::env::temp_dir().join(format!("nosignal-monitors-test-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let bad = Settings {
            monitors: [false; 4],
            ..Settings::default()
        };
        bad.save_to(&path).unwrap();
        assert_eq!(
            Settings::load_from(&path).monitors,
            [true, false, false, false]
        );
        std::fs::remove_dir_all(&dir).unwrap();
        // Nonsense delays fall back.
        let s = Settings::parse("ripple = -5").unwrap();
        assert_eq!(s.ripple, 0.5);
    }

    #[test]
    fn every_default_is_a_decision() {
        // Changing a default here is a no-op for anyone with a saved file;
        // bump `version` and migrate in `load` if that ever matters.
        let d = Settings::default();
        assert_eq!(d.version, 1);
        // The owner's own setup became the defaults on 2026-12-03 (saved
        // files keep whatever they hold: every save writes every field).
        assert_eq!(
            (d.shuffle, d.walk, d.effects),
            (Shuffle::Cycle, Walk::LeftToRight, EffectsMode::Single)
        );
        assert_eq!(d.monitors, [true; MAX_MONITORS]);
        assert!(d.monitor_enabled(0) && d.monitor_enabled(9));
        assert_eq!(d.ripple(), std::time::Duration::from_millis(500));
    }
}
