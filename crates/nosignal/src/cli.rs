//! Command line, including the Windows screensaver conventions.

use std::path::PathBuf;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use nosignal_core::analogtv::{Aspect, Controls, Fit};
use nosignal_core::{
    Choreography, ColorBars, Config, Dwell, EffectsMode, EngineConfig, News, PictureSource,
    SetConfig, Settings, Shuffle, Walk,
};
use std::sync::Arc;

/// How the program was asked to run.
#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    /// Full screen on every monitor, exit on any input.
    Saver,
    /// `n` small windows, one simulated monitor each, for development.
    Test(usize),
    /// One resizable window of the given size.
    Window { width: u32, height: u32 },
    /// Render frames to a PNG without opening a window.
    Dump {
        path: PathBuf,
        frames: usize,
        width: u32,
        height: u32,
    },
    /// Record a headless run as raw BGRA frames (for making a video).
    Record {
        path: PathBuf,
        seconds: f64,
        width: u32,
        height: u32,
    },
    /// Windows screensaver preview inside the control panel's window.
    Preview(isize),
    /// Windows screensaver settings dialog.
    Configure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AspectArg {
    /// The largest 4:3 picture that fits, like a real CRT.
    Classic,
    /// Stretch to fill wide screens, like xscreensaver.
    Fill,
}

/// When the dial is shuffled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShuffleArg {
    /// Once per launch.
    Launch,
    /// Again every full cycle of the dial.
    Cycle,
    /// No dial: every change picks a channel at random.
    Random,
}

/// Which way a channel change travels across the monitors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WalkArg {
    LeftToRight,
    RightToLeft,
    Random,
    /// Every monitor changes channel on its own
    Independent,
}

/// How effects are assigned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum EffectsArg {
    /// A fresh roll on every tune.
    Random,
    /// Each channel keeps its effect.
    Stick,
    /// The same effect on every monitor at once.
    Single,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BarsArg {
    Normal,
    Only,
    None,
}

/// NoSignal: an old analog TV set as a screensaver.
#[derive(Debug, Parser)]
#[command(name = "nosignal", version, about, long_about = None)]
pub struct Cli {
    /// Run full screen on every monitor and exit on any key or mouse
    /// movement (this is what a screensaver host does).
    #[arg(short = 's', long)]
    pub saver: bool,

    /// Open N small windows, one per simulated monitor, to try the
    /// multi-monitor choreography on a single screen.
    #[arg(short = 't', long, value_name = "N")]
    pub test: Option<usize>,

    /// Open one resizable window.
    #[arg(short = 'w', long)]
    pub window: bool,

    /// Open the settings dialog.
    #[arg(long)]
    pub configure: bool,

    /// Save the settings given on this command line (shuffle, walk,
    /// effects, monitors, ripple) so every later run uses them, and exit
    /// without starting the saver.
    #[arg(long)]
    pub save: bool,

    /// When the dial is shuffled (saved setting).
    #[arg(long, value_enum)]
    pub shuffle: Option<ShuffleArg>,

    /// Which way channel changes travel across monitors (saved setting).
    #[arg(long, value_enum)]
    pub walk: Option<WalkArg>,

    /// How effects are assigned (saved setting).
    #[arg(long, value_enum)]
    pub effects: Option<EffectsArg>,

    /// Which monitors run, left to right, e.g. `on,off,on,on` or `1,0,1,1`
    /// (saved setting).
    #[arg(long, value_parser = parse_monitors)]
    pub monitors: Option<[bool; 4]>,

    /// Seconds between one monitor retuning and the next (saved setting;
    /// 0.5, 1 or 3 in the dialog).
    #[arg(long, value_name = "SECS")]
    pub ripple: Option<f32>,

    /// Render to this PNG file instead of opening a window.
    #[arg(long, value_name = "FILE")]
    pub dump: Option<PathBuf>,

    /// Frames to simulate before writing the dump.
    #[arg(long, default_value_t = 60)]
    pub frames: usize,

    /// With --dump: change channel this many seconds in, to capture the
    /// retune transition.
    #[arg(long, value_name = "SECS")]
    pub retune_at: Option<f64>,

    /// With --dump: start on this channel (0-based).
    #[arg(long, default_value_t = 0)]
    pub channel: usize,

    /// With --dump: force a reception effect (clean, snowy, weak, ghost,
    /// echo, scrambled) instead of rolling one.
    #[arg(long, value_name = "NAME")]
    pub effect: Option<String>,

    /// Window, dump or recording size, WIDTHxHEIGHT.
    #[arg(long, default_value = "960x720", value_parser = parse_size)]
    pub size: (u32, u32),

    /// Frames per second to simulate.
    #[arg(long, default_value_t = 30.0)]
    pub fps: f64,

    /// Seconds on each channel during the first pass over the dial.
    #[arg(long, default_value_t = 20.0, value_name = "SECS")]
    pub dwell: f64,

    /// Seconds added to the dwell every time the dial wraps around.
    #[arg(long, default_value_t = 1.0, value_name = "SECS")]
    pub dwell_step: f64,

    /// The dwell never grows beyond this.
    #[arg(long, default_value_t = 600.0, value_name = "SECS")]
    pub dwell_max: f64,

    /// Broadcast the PNG/JPEG pictures in this directory instead of the
    /// built-in test cards.
    #[arg(long, value_name = "DIR")]
    pub image_dir: Option<PathBuf>,

    /// Broadcast this one picture on every picture channel.
    #[arg(long, value_name = "FILE", conflicts_with = "image_dir")]
    pub image: Option<PathBuf>,

    /// At most this many pictures from --image-dir.
    #[arg(long, default_value_t = 12)]
    pub max_pictures: usize,

    /// Stretch pictures to the full 4:3 raster instead of letterboxing.
    #[arg(long)]
    pub stretch: bool,

    /// How the picture fits the screen.
    #[arg(long, value_enum, default_value_t = AspectArg::Classic)]
    pub aspect: AspectArg,

    /// Colour bars: on station 0 (normal), on every station, or none.
    #[arg(long, value_enum, default_value_t = BarsArg::Normal)]
    pub colorbars: BarsArg,

    /// Tint knob, degrees.
    #[arg(long, default_value_t = 5.0)]
    pub tint: f32,

    /// Colour knob, 0 = black and white (nominal 0.7).
    #[arg(long, default_value_t = 0.7)]
    pub color: f32,

    /// Brightness knob (nominal 0.02).
    #[arg(long, default_value_t = 0.02)]
    pub brightness: f32,

    /// Contrast knob (nominal 1.5).
    #[arg(long, default_value_t = 1.5)]
    pub contrast: f32,

    /// Skip the warm-up when the set is switched on.
    #[arg(long)]
    pub no_warmup: bool,

    /// Let every monitor flip channels on its own, instead of all together
    /// with a ripple.
    #[arg(long)]
    pub independent: bool,

    /// Percent chance that a colour picture channel carries the news
    /// lower-third (black-and-white cards never do, the Use Linux posters
    /// always do).
    #[arg(long, default_value_t = 25, value_name = "PERCENT")]
    pub news: u32,

    /// The station logo in the corner; the last word goes on its own line,
    /// and {channel} becomes the channel's place on the dial (N51, N52...).
    #[arg(long, default_value = "N5{channel} NEWS", value_name = "TEXT")]
    pub news_logo: String,

    /// Headlines for the news ticker, one per line, instead of the
    /// built-in ones.
    #[arg(long, value_name = "FILE")]
    pub news_file: Option<PathBuf>,

    /// With --dump: force the news ticker on.
    #[arg(long)]
    pub with_news: bool,

    /// Random seed (default: from the clock).
    #[arg(long)]
    pub seed: Option<u64>,

    /// Worker threads for the simulation (default: half the cores).
    #[arg(long)]
    pub threads: Option<usize>,

    /// Quit after this many seconds (any mode).
    #[arg(long, value_name = "SECS")]
    pub exit_after: Option<f64>,

    /// Record a headless run (switch-on, the dial, transitions) as raw
    /// 32-bit BGRA frames to this file, or to stdout with `-`; pipe it into
    /// scripts/bgra2mp4.swift to get an MP4.  Size and frame rate come from
    /// --size and --fps.
    #[arg(long, value_name = "FILE")]
    pub record: Option<PathBuf>,

    /// With --record: how many seconds to record.
    #[arg(long, default_value_t = 60.0, value_name = "SECS")]
    pub seconds: f64,

    /// Name shown on the colour bars instead of this machine's hostname.
    #[arg(long, value_name = "TEXT")]
    pub ident: Option<String>,

    /// In window or test mode, save what each window shows after this many
    /// seconds to nosignal-<n>.png in the current directory (pressing `s`
    /// does the same at any time).
    #[arg(long, value_name = "SECS")]
    pub snapshot_after: Option<f64>,
}

/// Clamp a seconds value from the command line to something `Duration`
/// accepts: at least `min`, at most a day, and never NaN or infinite.
fn secs(v: f64, min: f64) -> f64 {
    if v.is_finite() {
        v.clamp(min, 86_400.0)
    } else {
        min
    }
}

fn parse_monitors(s: &str) -> Result<[bool; 4], String> {
    let mut flags = [true; 4];
    for (i, item) in s.split(',').enumerate() {
        let on = match item.trim().to_ascii_lowercase().as_str() {
            "1" | "on" | "yes" | "true" => true,
            "0" | "off" | "no" | "false" => false,
            other => return Err(format!("expected on/off or 1/0, got {other:?}")),
        };
        if i >= 4 {
            return Err("at most four monitors".into());
        }
        flags[i] = on;
    }
    Ok(flags)
}

fn parse_size(s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .ok_or_else(|| format!("expected WIDTHxHEIGHT, got {s}"))?;
    let w: u32 = w.trim().parse().map_err(|e| format!("bad width: {e}"))?;
    let h: u32 = h.trim().parse().map_err(|e| format!("bad height: {e}"))?;
    if w == 0 || h == 0 {
        return Err("size must be positive".into());
    }
    if w > 16_384 || h > 16_384 {
        return Err("size must be at most 16384x16384".into());
    }
    Ok((w, h))
}

/// Windows passes `/s`, `/c[:hwnd]` or `/p hwnd` (also `/p:hwnd`) to a
/// `.scr`.  Returns the mode if the arguments follow that convention.
pub fn windows_saver_args(args: &[String]) -> Option<Mode> {
    let first = args.first()?;
    if !first.starts_with('/') || first.len() < 2 {
        return None;
    }
    let body = &first[1..];
    let (flag, inline) = match body.split_once(':') {
        Some((f, v)) => (f, Some(v)),
        None => (body, None),
    };
    let value = inline.map(str::to_string).or_else(|| args.get(1).cloned());
    let parse_hwnd = |v: Option<String>| v.and_then(|v| v.trim().parse::<isize>().ok());
    match flag.to_ascii_lowercase().as_str() {
        "s" => Some(Mode::Saver),
        "p" | "l" => parse_hwnd(value).map(Mode::Preview),
        "c" | "a" => Some(Mode::Configure),
        _ => None,
    }
}

impl Cli {
    /// The saved settings with this command line's overrides applied.
    pub fn settings(&self, saved: Settings) -> Settings {
        let mut s = saved;
        if let Some(v) = self.shuffle {
            s.shuffle = match v {
                ShuffleArg::Launch => Shuffle::Launch,
                ShuffleArg::Cycle => Shuffle::Cycle,
                ShuffleArg::Random => Shuffle::Random,
            };
        }
        if let Some(v) = self.walk {
            s.walk = match v {
                WalkArg::LeftToRight => Walk::LeftToRight,
                WalkArg::RightToLeft => Walk::RightToLeft,
                WalkArg::Random => Walk::Random,
                WalkArg::Independent => Walk::Independent,
            };
        }
        if let Some(v) = self.effects {
            s.effects = match v {
                EffectsArg::Random => EffectsMode::Random,
                EffectsArg::Stick => EffectsMode::Stick,
                EffectsArg::Single => EffectsMode::Single,
            };
        }
        if let Some(m) = self.monitors {
            s.monitors = m;
        }
        if let Some(r) = self.ripple {
            s.ripple = r;
        }
        s
    }

    pub fn mode(&self) -> Mode {
        if self.configure {
            return Mode::Configure;
        }
        if let Some(path) = &self.record {
            return Mode::Record {
                path: path.clone(),
                seconds: self.seconds.max(1.0),
                width: self.size.0,
                height: self.size.1,
            };
        }
        if let Some(path) = &self.dump {
            return Mode::Dump {
                path: path.clone(),
                frames: self.frames,
                width: self.size.0,
                height: self.size.1,
            };
        }
        if let Some(n) = self.test {
            return Mode::Test(n.max(1));
        }
        if self.window {
            return Mode::Window {
                width: self.size.0,
                height: self.size.1,
            };
        }
        Mode::Saver
    }

    pub fn config(&self) -> Config {
        let headlines: Vec<String> = match &self.news_file {
            Some(path) => std::fs::read_to_string(path)
                .map(|t| {
                    t.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_else(|e| {
                    tracing::warn!(
                        path = %path.display(),
                        error = %e,
                        "could not read headlines; using the built-in ones"
                    );
                    nosignal_core::ticker::HEADLINES
                        .iter()
                        .map(|s| s.to_string())
                        .collect()
                }),
            None => nosignal_core::ticker::HEADLINES
                .iter()
                .map(|s| s.to_string())
                .collect(),
        };
        let pictures = match (&self.image_dir, &self.image) {
            (Some(d), _) => PictureSource::Dir(d.clone()),
            (None, Some(f)) => PictureSource::File(f.clone()),
            (None, None) => PictureSource::Builtin,
        };
        let seed = self.seed.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(1, |d| d.as_nanos() as u64)
        });
        let set = SetConfig {
            aspect: match self.aspect {
                AspectArg::Classic => Aspect::Classic,
                AspectArg::Fill => Aspect::Fill,
            },
            controls: Controls {
                tint: self.tint,
                color: self.color,
                brightness: self.brightness,
                contrast: self.contrast,
                ..Controls::default()
            },
            warmup: !self.no_warmup,
            ident: self.ident.clone(),
            news: News {
                chance: self.news.min(100),
                headlines: Arc::new(headlines),
                logo: self.news_logo.clone(),
                ..News::default()
            },
            ..SetConfig::default()
        };
        Config {
            pictures,
            max_pictures: self.max_pictures,
            fit: if self.stretch {
                Fit::Stretch
            } else {
                Fit::Letterbox
            },
            colorbars: match self.colorbars {
                BarsArg::Normal => ColorBars::Normal,
                BarsArg::Only => ColorBars::Only,
                BarsArg::None => ColorBars::None,
            },
            dwell: Dwell {
                initial: Duration::from_secs_f64(secs(self.dwell, 0.1)),
                step: Duration::from_secs_f64(secs(self.dwell_step, 0.0)),
                max: Duration::from_secs_f64(secs(self.dwell_max, secs(self.dwell, 0.1))),
            },
            engine: EngineConfig {
                fps: self.fps.clamp(1.0, 240.0),
                choreography: if self.independent {
                    Choreography::Independent
                } else {
                    Choreography::Synchronized
                },
                ripple: Duration::from_millis(500),
                walk: Walk::default(),
                effects: EffectsMode::default(),
                shuffle: Shuffle::default(),
                enabled: Vec::new(),
                set,
                seed,
                threads: self.threads,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn windows_conventions() {
        assert_eq!(windows_saver_args(&args(&["/s"])), Some(Mode::Saver));
        assert_eq!(windows_saver_args(&args(&["/S"])), Some(Mode::Saver));
        assert_eq!(windows_saver_args(&args(&["/c"])), Some(Mode::Configure));
        assert_eq!(
            windows_saver_args(&args(&["/c:1234"])),
            Some(Mode::Configure)
        );
        assert_eq!(
            windows_saver_args(&args(&["/p", "4242"])),
            Some(Mode::Preview(4242))
        );
        assert_eq!(
            windows_saver_args(&args(&["/p:4242"])),
            Some(Mode::Preview(4242))
        );
        assert_eq!(windows_saver_args(&args(&["--test", "2"])), None);
        // Short flags are ours, not the host's.
        assert_eq!(windows_saver_args(&args(&["-s", "--seed", "1"])), None);
        assert_eq!(windows_saver_args(&args(&[])), None);
    }

    #[test]
    fn settings_overrides() {
        let cli = Cli::parse_from([
            "nosignal",
            "--walk",
            "right-to-left",
            "--monitors",
            "on,off",
        ]);
        let s = cli.settings(Settings::default());
        assert_eq!(s.walk, Walk::RightToLeft);
        assert_eq!(s.monitors, [true, false, true, true]);
        // Options not given keep the saved value (here, the default).
        assert_eq!(s.shuffle, Settings::default().shuffle);
        assert!(parse_monitors("1,0,1,1,1").is_err());
    }

    #[test]
    fn size_parsing() {
        assert_eq!(parse_size("640x480"), Ok((640, 480)));
        assert!(parse_size("640").is_err());
        assert!(parse_size("0x1").is_err());
    }

    #[test]
    fn modes() {
        let cli = Cli::parse_from(["nosignal", "--test", "3"]);
        assert_eq!(cli.mode(), Mode::Test(3));
        let cli = Cli::parse_from(["nosignal", "--dump", "x.png", "--size", "320x240"]);
        assert!(matches!(
            cli.mode(),
            Mode::Dump {
                width: 320,
                height: 240,
                ..
            }
        ));
        let cli = Cli::parse_from(["nosignal"]);
        assert_eq!(cli.mode(), Mode::Saver);
        assert_eq!(cli.config().engine.choreography, Choreography::Synchronized);
    }
}
