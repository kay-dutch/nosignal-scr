//! Everything the NoSignal screensaver does apart from windows: the stations
//! being broadcast, the channel line-up, one simulated set per monitor, and
//! the threads that drive them.

pub mod analogtv;
pub mod assets;
pub mod clock;
pub mod colorbars;
pub mod engine;
pub mod lineup;
pub mod overlay;
pub mod priority;
pub mod set;
pub mod settings;
pub mod stations;
pub mod ticker;

pub use clock::{Clock, ClockPlates, Plate, RasterBox};
pub use engine::{Choreography, Command, Engine, EngineConfig, Frame};
pub use lineup::{Channel, ColorBars, Dwell, Effect, Lineup, Signal, StationRef, Tuning};
pub use set::{Set, SetConfig};
pub use settings::{EffectsMode, Settings, Shuffle, Walk};
pub use stations::{Station, StationError, Stations};
pub use ticker::{News, Ticker};

use std::path::PathBuf;
use std::sync::Arc;

use crate::analogtv::Fit;

/// Where the pictures come from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PictureSource {
    /// The built-in test cards and billboards.
    #[default]
    Builtin,
    /// Every PNG/JPEG in a directory.
    Dir(PathBuf),
    /// One image file on every picture channel.
    File(PathBuf),
}

/// Top-level configuration shared by the app and the macOS saver.
#[derive(Debug, Clone)]
pub struct Config {
    /// Where the pictures come from.
    pub pictures: PictureSource,
    /// Maximum number of pictures to load from a directory.
    pub max_pictures: usize,
    /// How pictures are placed on the 4:3 raster.
    pub fit: Fit,
    /// Whether and how colour bars are on the dial.
    pub colorbars: ColorBars,
    /// How long channels are shown.
    pub dwell: Dwell,
    /// Threads, timing and per-set options.
    pub engine: EngineConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            pictures: PictureSource::Builtin,
            max_pictures: 12,
            fit: Fit::Letterbox,
            colorbars: ColorBars::Normal,
            dwell: Dwell::default(),
            engine: EngineConfig::default(),
        }
    }
}

impl Config {
    /// Apply the user's saved settings (walk, effects, shuffle, monitors).
    pub fn apply_settings(&mut self, settings: &Settings) {
        let settings = settings.clone().normalized();
        self.engine.walk = settings.walk;
        if settings.walk == Walk::Independent {
            self.engine.choreography = Choreography::Independent;
        }
        self.engine.effects = settings.effects;
        self.engine.shuffle = settings.shuffle;
        self.engine.enabled = settings.monitors.to_vec();
        self.engine.ripple = settings.ripple();
    }

    /// Load the pictures and generate the line-up.
    pub fn prepare(&self) -> Result<(Arc<Stations>, Arc<Lineup>), StationError> {
        let mut rng = fastrand::Rng::with_seed(self.engine.seed ^ 0x5EED);
        let stations = match &self.pictures {
            PictureSource::Builtin => Stations::builtin(self.fit, &mut rng),
            PictureSource::Dir(d) => Stations::from_dir(d, self.max_pictures, self.fit, &mut rng)?,
            PictureSource::File(f) => Stations::from_file(f, self.fit, &mut rng)?,
        };
        let mut lineup = Lineup::generate(&stations, self.colorbars, self.dwell, &mut rng);
        if self.engine.effects == EffectsMode::Stick {
            lineup = lineup.with_sticky_effects(&mut rng);
        }
        Ok((stations.shared(), Arc::new(lineup)))
    }
}
