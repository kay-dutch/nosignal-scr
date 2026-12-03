//! NoSignal: an old analog TV set as a screensaver.
//!
//! The main thread owns the windows and presents frames; everything else
//! happens on the engine's threads (see `nosignal_core::engine`).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod cli;
mod present;
mod ui;

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use clap::Parser;
use nosignal_core::engine::{Schedule, ScheduleConfig};
use nosignal_core::{Command, Config, Engine, Frame, Set, Settings};
use tracing::{error, info};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, NamedKey};
use winit::monitor::MonitorHandle;
use winit::window::{Fullscreen, Window, WindowAttributes, WindowId, WindowLevel};

use cli::{Cli, Mode};

/// Log lines go to stderr and to `nosignal.log` beside the settings file:
/// the Windows build has no console, and a saver started by the system has
/// nowhere else to say why it ended.  Runs append, so a run that another
/// follows (the host relaunches its preview after the full-screen one)
/// stays readable; the file starts over past a megabyte.
#[derive(Clone)]
struct Tee {
    file: Option<Arc<std::sync::Mutex<std::fs::File>>>,
}

impl Tee {
    fn open() -> Self {
        let file = Settings::path()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .and_then(|dir| {
                std::fs::create_dir_all(&dir).ok()?;
                let path = dir.join("nosignal.log");
                let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20);
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(!too_big)
                    .truncate(too_big)
                    .write(true)
                    .open(path)
                    .ok()
            })
            .map(|f| Arc::new(std::sync::Mutex::new(f)));
        Self { file }
    }
}

impl std::io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = std::io::stderr().write_all(buf);
        if let Some(file) = &self.file
            && let Ok(mut f) = file.lock()
        {
            let _ = f.write_all(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(file) = &self.file
            && let Ok(mut f) = file.lock()
        {
            let _ = f.flush();
        }
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Tee {
    type Writer = Tee;

    fn make_writer(&'a self) -> Tee {
        self.clone()
    }
}

/// Log to stderr and the log file (see [`Tee`]); `NOSIGNAL_LOG` (e.g.
/// `debug`, `nosignal_core=trace`) picks the level, `info` by default.
fn init_logging() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("NOSIGNAL_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(Tee::open())
        .with_ansi(false)
        .with_target(false)
        .compact()
        .init();
    // A panic would otherwise vanish with the missing console.
    std::panic::set_hook(Box::new(|info| {
        tracing::error!(%info, "panic");
    }));
    info!(
        version = env!("CARGO_PKG_VERSION"),
        args = ?std::env::args().skip(1).collect::<Vec<_>>(),
        "nosignal starting"
    );
}

/// Whether `key` is a modifier on its own (Alt, AltGr, Ctrl, Shift, the
/// Windows or Command key, Fn): those do not end the saver.  Utilities that
/// hook a modifier (layout switchers on Right Alt, overlays on Alt) report
/// it as pressed, again and again, with nobody at the keyboard; Drivey's
/// logs showed a saver ended by `AltGraph` 1.1 s after every start.  Any
/// other key, a click or a movement still ends it.
fn is_modifier(key: &Key) -> bool {
    matches!(
        key,
        Key::Named(
            NamedKey::Alt
                | NamedKey::AltGraph
                | NamedKey::Control
                | NamedKey::Shift
                | NamedKey::Super
                | NamedKey::Meta
                | NamedKey::Hyper
                | NamedKey::Fn
                | NamedKey::FnLock
                | NamedKey::Symbol
        )
    )
}

/// How far the pointer must move to end the saver, in logical pixels
/// (times the display scale for physical ones).  Windows' own classic
/// threshold was 50; 10 physical pixels proved too eager on touchpads,
/// where a tap or a resting finger moves the cursor.
const MOVE_THRESHOLD: f64 = 30.0;

/// Whether the pointer has moved more than `threshold` pixels from
/// `origin`: a real movement, not the jitter of a mouse on a desk.
fn moved_far(origin: (f64, f64), pos: (f64, f64), threshold: f64) -> bool {
    let (dx, dy) = (pos.0 - origin.0, pos.1 - origin.1);
    dx * dx + dy * dy > threshold * threshold
}

/// Input in the first moments after the windows appear is the host's
/// (synthetic key states, a stray Alt from the control panel's Preview
/// button, the click that launched us), not the user's.
const INPUT_GRACE: Duration = Duration::from_millis(1000);

/// Sent from a worker thread when a frame is ready for monitor `i`.
#[derive(Debug, Clone, Copy)]
struct FrameReady(usize);

fn main() -> Result<()> {
    init_logging();
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (mode, cli) = match cli::windows_saver_args(&raw) {
        Some(mode) => {
            // The screensaver host passes only /s or /p; the user's options
            // come from the registry.
            let saved = present::saved_args();
            let args = std::iter::once("nosignal".to_string()).chain(saved);
            (mode, Cli::parse_from(args))
        }
        None => {
            let cli = Cli::parse();
            (cli.mode(), cli)
        }
    };
    let settings = cli.settings(Settings::load()).normalized();
    if cli.save {
        settings.save().context("saving settings")?;
        if let Some(path) = Settings::path() {
            info!(path = %path.display(), "settings saved; not starting the saver");
        }
        return Ok(());
    }
    let mut config = cli.config();
    config.apply_settings(&settings);
    info!(
        shuffle = ?settings.shuffle,
        walk = ?settings.walk,
        effects = ?settings.effects,
        monitors = ?settings.monitors,
        "settings"
    );
    let snapshot_after = cli.snapshot_after.map(Duration::from_secs_f64);
    let exit_after = cli.exit_after.map(Duration::from_secs_f64);

    match mode {
        Mode::Dump {
            path,
            frames,
            width,
            height,
        } => {
            let effect = match cli.effect.as_deref() {
                Some(name) => Some(nosignal_core::Effect::parse(name).with_context(|| {
                    format!(
                        "unknown effect {name:?}; use clean, snowy, weak, ghost, echo or scrambled"
                    )
                })?),
                None => None,
            };
            dump(
                &config,
                &path,
                frames,
                width,
                height,
                cli.retune_at,
                cli.channel,
                effect,
                cli.with_news,
            )
        }
        Mode::Record {
            path,
            seconds,
            width,
            height,
        } => record(&config, &path, seconds, width, height),
        Mode::Configure => ui::run(settings, exit_after, snapshot_after).map(|_| ()),
        mode => run(mode, config, snapshot_after, exit_after),
    }
}

/// Headless render: useful for checking the simulation on a machine with
/// no display, and for screenshots.
#[allow(clippy::too_many_arguments)]
fn dump(
    config: &Config,
    path: &std::path::Path,
    frames: usize,
    width: u32,
    height: u32,
    retune_at: Option<f64>,
    channel: usize,
    effect: Option<nosignal_core::Effect>,
    with_news: bool,
) -> Result<()> {
    let (stations, lineup) = config.prepare().context("loading pictures")?;
    for (i, ch) in lineup.channels.iter().enumerate() {
        info!(channel = i, name = %ch.name, "on the dial");
    }
    let mut set = Set::new(stations, lineup, &config.engine.set, config.engine.seed);
    set.set_channel_now(channel);
    if let Some(effect) = effect {
        set.set_effect(effect);
    }
    if with_news {
        set.set_news(true);
    }
    set.resize(width as usize, height as usize);
    let t0 = Instant::now();
    let step = Duration::from_secs_f64(1.0 / config.engine.fps);
    let mut out = vec![0u32; width as usize * height as usize];
    let start = Instant::now();
    let retune_frame = retune_at.map(|s| (s * config.engine.fps) as usize);
    for i in 0..frames.max(1) {
        if retune_frame == Some(i) {
            set.step_channel(1);
        }
        set.render(t0 + step * i as u32, &mut out);
    }
    let per = start.elapsed().as_secs_f64() * 1000.0 / frames.max(1) as f64;
    let rgb: Vec<u8> = out
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    image::save_buffer(path, &rgb, width, height, image::ColorType::Rgb8)
        .with_context(|| format!("writing {}", path.display()))?;
    info!(
        path = %path.display(),
        width,
        height,
        channel = set.channel(),
        name = set.channel_name(),
        effect = set.effect().map_or("none", nosignal_core::Effect::name),
        news = set.has_news(),
        ms_per_frame = format_args!("{per:.2}"),
        "wrote dump"
    );
    Ok(())
}

/// Headless recording of a real run: switch-on, the static channel, then
/// round the dial with the retune transitions, driven by the same
/// [`Schedule`] as the director thread.  Frames are written as raw BGRA.
fn record(
    config: &Config,
    path: &std::path::Path,
    seconds: f64,
    width: u32,
    height: u32,
) -> Result<()> {
    use std::io::Write;
    let (stations, lineup) = config.prepare().context("loading pictures")?;
    let mut set = Set::new(
        stations,
        Arc::clone(&lineup),
        &config.engine.set,
        config.engine.seed,
    );
    set.resize(width as usize, height as usize);
    let fps = config.engine.fps;
    let frames = (seconds * fps).round() as usize;
    let step = Duration::from_secs_f64(1.0 / fps);
    let t0 = Instant::now();

    // One monitor, always on, whatever the saved monitor switches say.
    let mut schedule_cfg = ScheduleConfig::from_engine(&config.engine);
    schedule_cfg.enabled.clear();
    let mut schedule = Schedule::new(
        schedule_cfg,
        lineup,
        1,
        t0,
        fastrand::Rng::with_seed(config.engine.seed ^ 0xD1EC),
    );

    let mut out: Box<dyn Write> = if path.as_os_str() == "-" {
        Box::new(std::io::BufWriter::with_capacity(
            1 << 22,
            std::io::stdout().lock(),
        ))
    } else {
        Box::new(std::io::BufWriter::with_capacity(
            1 << 22,
            std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?,
        ))
    };

    let mut shown = usize::MAX;
    let mut buf = vec![0u32; width as usize * height as usize];
    let mut bytes = vec![0u8; buf.len() * 4];
    for i in 0..frames {
        let now = t0 + step * i as u32;
        for (_, command) in schedule.tick(now) {
            match command {
                Command::PowerOn(at) => set.power_on(at),
                Command::Tune { channel, effect } => set.set_channel(channel, effect),
                Command::Lineup(lineup) => set.set_lineup(lineup),
                _ => {}
            }
        }
        set.render(now, &mut buf);
        if set.channel() != shown {
            shown = set.channel();
            info!(
                t = format_args!("{:.1}s", now.duration_since(t0).as_secs_f64()),
                channel = shown,
                name = set.channel_name(),
                effect = set.effect().map_or("static", nosignal_core::Effect::name),
                news = set.has_news(),
                "tuned"
            );
        }
        for (dst, px) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(&buf) {
            *dst = px.to_le_bytes();
        }
        out.write_all(&bytes).context("writing frames")?;
    }
    out.flush().context("flushing frames")?;
    info!(frames, seconds, fps, width, height, "recorded");
    Ok(())
}

fn run(
    mode: Mode,
    config: Config,
    snapshot_after: Option<Duration>,
    exit_after: Option<Duration>,
) -> Result<()> {
    nosignal_core::priority::lower_process_priority();
    let (stations, lineup) = config.prepare().context("loading pictures")?;
    let event_loop = EventLoop::<FrameReady>::with_user_event()
        .build()
        .context("creating event loop")?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = App {
        mode,
        config,
        stations: Some(stations),
        lineup: Some(lineup),
        proxy,
        engine: None,
        windows: Vec::new(),
        started: Instant::now(),
        cursor_origin: None,
        snapshot_after,
        snapshots_taken: false,
        exit_after,
        global_origin: None,
        covered: Vec::new(),
        monitors: 0,
        modifier_logged: false,
    };
    event_loop.run_app(&mut app).context("running event loop")?;
    info!("finished");
    Ok(())
}

struct WindowState {
    window: Arc<Window>,
    /// Which monitor (left to right) this window shows, which is also the
    /// engine's index for it: monitors switched off get no window in saver
    /// mode, so the two can differ.
    monitor: usize,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    /// The last frame shown, kept so the window can repaint on expose.
    last: Option<Frame>,
}

struct App {
    mode: Mode,
    config: Config,
    stations: Option<Arc<nosignal_core::Stations>>,
    lineup: Option<Arc<nosignal_core::Lineup>>,
    proxy: EventLoopProxy<FrameReady>,
    engine: Option<Engine>,
    windows: Vec<WindowState>,
    started: Instant,
    cursor_origin: Option<PhysicalPosition<f64>>,
    snapshot_after: Option<Duration>,
    snapshots_taken: bool,
    exit_after: Option<Duration>,
    global_origin: Option<(f64, f64)>,
    /// Desktop rectangles (x, y, width, height, physical pixels) the saver
    /// windows cover; the pointer moving elsewhere does not end the saver.
    covered: Vec<(f64, f64, f64, f64)>,
    /// How many monitors the engine drives (windows or not).
    monitors: usize,
    /// Whether an ignored modifier key has been logged yet.
    modifier_logged: bool,
}

impl App {
    fn exits_on_input(&self) -> bool {
        matches!(self.mode, Mode::Saver)
    }

    /// Whether monitor `i` runs the saver (the others stay black).
    fn monitor_enabled(&self, i: usize) -> bool {
        self.config.engine.enabled.get(i).copied().unwrap_or(true)
    }

    /// Fit the monitor switches to the `self.monitors` actually there, so
    /// the windows, the engine and its scheduler agree: when the switches
    /// leave every connected monitor off, the first one runs.
    fn settle_monitors(&mut self) {
        let switches = self.config.engine.enabled.clone();
        let active = nosignal_core::settings::active_monitors(&switches, self.monitors);
        if !switches.is_empty() && switches.iter().take(self.monitors).ne(active.iter()) {
            info!(
                ?switches,
                ?active,
                "no connected monitor was switched on; the first one runs"
            );
        }
        info!(monitors = self.monitors, enabled = ?active, "screens");
        self.config.engine.enabled = active;
    }

    fn index_of(&self, id: WindowId) -> Option<usize> {
        self.windows.iter().position(|w| w.window.id() == id)
    }

    fn create_windows(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let mode = self.mode.clone();
        let plan: Vec<(usize, WindowAttributes)> = match &mode {
            Mode::Saver => {
                let mut monitors: Vec<MonitorHandle> = event_loop.available_monitors().collect();
                monitors.sort_by_key(|m| (m.position().x, m.position().y));
                if monitors.is_empty() {
                    monitors.extend(event_loop.primary_monitor());
                }
                self.monitors = monitors.len();
                self.settle_monitors();
                // A monitor switched off in the settings gets no window at
                // all: the desktop stays visible and usable there.
                monitors
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| self.monitor_enabled(*i))
                    .map(|(i, m)| {
                        let attrs = Window::default_attributes()
                            .with_title("NoSignal")
                            .with_decorations(false)
                            .with_position(m.position())
                            .with_inner_size(m.size())
                            .with_window_level(WindowLevel::AlwaysOnTop);
                        // On macOS the window is put into "simple" fullscreen
                        // after creation instead (no Spaces animation); winit
                        // ignores that when native fullscreen is already set.
                        let attrs = if cfg!(target_os = "macos") {
                            attrs
                        } else {
                            attrs.with_fullscreen(Some(Fullscreen::Borderless(Some(m.clone()))))
                        };
                        (i, attrs)
                    })
                    .collect()
            }
            Mode::Test(n) => {
                let (w, h) = (480u32, 360u32);
                self.monitors = *n;
                self.settle_monitors();
                (0..*n)
                    .map(|i| {
                        let attrs = Window::default_attributes()
                            .with_title(format!("NoSignal monitor {}", i + 1))
                            .with_inner_size(PhysicalSize::new(w, h))
                            .with_position(PhysicalPosition::new(
                                40 + (i as i32 % 3) * (w as i32 + 20),
                                60 + (i as i32 / 3) * (h as i32 + 60),
                            ));
                        (i, attrs)
                    })
                    .collect()
            }
            Mode::Window { width, height } => {
                // One window is not a monitor: the switches do not apply.
                self.monitors = 1;
                self.config.engine.enabled.clear();
                vec![(
                    0,
                    Window::default_attributes()
                        .with_title("NoSignal")
                        .with_inner_size(PhysicalSize::new(*width, *height)),
                )]
            }
            Mode::Preview(_) => {
                // The control panel's little picture always shows the set.
                self.monitors = 1;
                self.config.engine.enabled.clear();
                vec![(
                    0,
                    Window::default_attributes()
                        .with_title("NoSignal preview")
                        .with_decorations(false)
                        .with_visible(false),
                )]
            }
            Mode::Dump { .. } | Mode::Record { .. } | Mode::Configure => Vec::new(),
        };

        for (monitor, attrs) in plan {
            if self.exits_on_input()
                && let (Some(pos), Some(size)) = (attrs.position, attrs.inner_size)
            {
                let pos = pos.to_physical::<f64>(1.0);
                let size = size.to_physical::<f64>(1.0);
                self.covered.push((pos.x, pos.y, size.width, size.height));
            }
            let window = Arc::new(event_loop.create_window(attrs).context("creating window")?);
            present::black_background(&window);
            if let Mode::Preview(parent) = self.mode {
                present::embed_in_parent(&window, parent);
            }
            if self.exits_on_input() {
                window.set_cursor_visible(false);
                present::simple_fullscreen(&window);
            }
            if !matches!(self.mode, Mode::Preview(_)) {
                window.focus_window();
            }
            let context = softbuffer::Context::new(Arc::clone(&window))
                .map_err(|e| anyhow::anyhow!("softbuffer context: {e}"))?;
            let surface = softbuffer::Surface::new(&context, Arc::clone(&window))
                .map_err(|e| anyhow::anyhow!("softbuffer surface: {e}"))?;
            self.windows.push(WindowState {
                window,
                monitor,
                surface,
                last: None,
            });
        }
        Ok(())
    }

    fn start_engine(&mut self) {
        let (Some(stations), Some(lineup)) = (self.stations.take(), self.lineup.take()) else {
            return;
        };
        let proxy = self.proxy.clone();
        let engine = Engine::start(
            &self.config.engine,
            stations,
            lineup,
            self.monitors.max(self.windows.len()),
            move |i| {
                let _ = proxy.send_event(FrameReady(i));
            },
        );
        for w in &self.windows {
            if !self.monitor_enabled(w.monitor) {
                continue;
            }
            let size = w.window.inner_size();
            engine.send(
                w.monitor,
                Command::Resize {
                    width: size.width,
                    height: size.height,
                },
            );
        }
        self.engine = Some(engine);
    }

    fn present(&mut self, i: usize) {
        let Some(engine) = &self.engine else { return };
        let Some(win) = self.windows.get_mut(i) else {
            return;
        };
        if let Some(frame) = engine.take_frame(win.monitor)
            && let Some(old) = win.last.replace(frame)
        {
            engine.recycle(win.monitor, old.buf);
        }
        let size = win.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if let Err(e) = win.surface.resize(w, h) {
            error!(error = %e, "surface resize failed");
            return;
        }
        let mut buffer = match win.surface.buffer_mut() {
            Ok(b) => b,
            Err(e) => {
                error!(error = %e, "could not get the window buffer");
                return;
            }
        };
        let Some(frame) = &win.last else {
            // Nothing rendered (a monitor switched off in the settings, or
            // the first frame is still coming): plain black.
            buffer.fill(0);
            win.window.pre_present_notify();
            let _ = buffer.present();
            return;
        };
        if frame.width == size.width
            && frame.height == size.height
            && frame.buf.len() == buffer.len()
        {
            buffer.copy_from_slice(&frame.buf);
        } else {
            // Window size changed since this frame was rendered; show black
            // until the next frame at the new size arrives.
            buffer.fill(0);
        }
        win.window.pre_present_notify();
        if let Err(e) = buffer.present() {
            error!(error = %e, "present failed");
        }

        if let Some(after) = self.snapshot_after
            && !self.snapshots_taken
            && self.started.elapsed() >= after
        {
            self.snapshots_taken = true;
            self.snapshot();
        }
    }

    /// Save what every window currently shows to `nosignal-<n>.png`.
    fn snapshot(&self) {
        for w in &self.windows {
            let Some(frame) = &w.last else { continue };
            let path = format!("nosignal-{}.png", w.monitor + 1);
            let rgb: Vec<u8> = frame
                .buf
                .iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
                .collect();
            match image::save_buffer(
                &path,
                &rgb,
                frame.width,
                frame.height,
                image::ColorType::Rgb8,
            ) {
                Ok(()) => info!(path, channel = frame.channel, "saved snapshot"),
                Err(e) => error!(path, error = %e, "could not save snapshot"),
            }
        }
    }

    fn step(&self, delta: i64) {
        if let Some(engine) = &self.engine {
            engine.step(delta);
        }
    }

    /// Poll the desktop-wide pointer position (every frame notification):
    /// true once it has moved far from where it was after start-up.  This
    /// catches movement that no window hears (focus elsewhere).
    fn mouse_moved_globally(&mut self) -> bool {
        // A failed read (another desktop, say) is no sample, not a jump.
        let Some(pos) = present::global_mouse_position() else {
            return false;
        };
        if self.started.elapsed() < INPUT_GRACE {
            self.global_origin = Some(pos);
            return false;
        }
        // On a monitor the saver leaves uncovered the mouse is the user's
        // to use; only its arrival on a covered one counts, from there.
        // (Windows only: there the poll and the windows share physical
        // desktop coordinates; macOS reports points from the bottom left.)
        if cfg!(windows)
            && !self.covered.is_empty()
            && !self
                .covered
                .iter()
                .any(|&(x, y, w, h)| pos.0 >= x && pos.0 < x + w && pos.1 >= y && pos.1 < y + h)
        {
            self.global_origin = Some(pos);
            return false;
        }
        match self.global_origin {
            None => {
                self.global_origin = Some(pos);
                false
            }
            Some(origin) => {
                let threshold = self.move_threshold();
                let far = moved_far(origin, pos, threshold);
                if far {
                    info!(
                        detector = "cursor poll",
                        dx = pos.0 - origin.0,
                        dy = pos.1 - origin.1,
                        threshold,
                        elapsed_s = self.started.elapsed().as_secs_f64(),
                        "pointer moved, exiting"
                    );
                }
                far
            }
        }
    }

    /// [`MOVE_THRESHOLD`] in physical pixels, at the first window's scale.
    fn move_threshold(&self) -> f64 {
        let scale = self
            .windows
            .first()
            .map_or(1.0, |w| w.window.scale_factor());
        MOVE_THRESHOLD * scale
    }

    /// Whether this is a `/p` preview whose host window has gone (the
    /// control panel closed, or another saver was picked): then it must
    /// exit instead of lingering as a hidden process.
    fn preview_orphaned(&self) -> bool {
        let Mode::Preview(parent) = self.mode else {
            return false;
        };
        let gone = !present::parent_alive(parent);
        if gone {
            info!("the host's preview window is gone, exiting");
        }
        gone
    }

    /// Whether saver-mode input now counts (past the start-up grace).
    fn input_counts(&self) -> bool {
        self.exits_on_input() && self.started.elapsed() >= INPUT_GRACE
    }
}

impl ApplicationHandler<FrameReady> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.windows.is_empty() {
            if let Err(e) = self.create_windows(event_loop) {
                error!(error = format_args!("{e:#}"), "could not create windows");
                event_loop.exit();
                return;
            }
            self.started = Instant::now();
            self.start_engine();
            if !self.exits_on_input() {
                let sizes: Vec<String> = self
                    .windows
                    .iter()
                    .map(|w| {
                        let s = w.window.inner_size();
                        format!("{}x{}", s.width, s.height)
                    })
                    .collect();
                info!(
                    windows = self.windows.len(),
                    sizes = sizes.join(", "),
                    "windows open; Space/arrows change channel, s saves a snapshot, Esc quits"
                );
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: FrameReady) {
        if let Some(after) = self.exit_after
            && self.started.elapsed() >= after
        {
            event_loop.exit();
            return;
        }
        if self.preview_orphaned() {
            event_loop.exit();
            return;
        }
        if self.exits_on_input() && self.mouse_moved_globally() {
            event_loop.exit();
            return;
        }
        if let Some(w) = self.windows.iter().find(|w| w.monitor == event.0) {
            w.window.request_redraw();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(i) = self.index_of(id) else { return };
        match event {
            WindowEvent::RedrawRequested => self.present(i),
            WindowEvent::Resized(size) => {
                let monitor = self.windows[i].monitor;
                if let Some(engine) = &self.engine
                    && self.monitor_enabled(monitor)
                {
                    engine.send(
                        monitor,
                        Command::Resize {
                            width: size.width,
                            height: size.height,
                        },
                    );
                }
            }
            WindowEvent::CloseRequested | WindowEvent::Destroyed => event_loop.exit(),
            WindowEvent::Occluded(hidden) => {
                info!(window = i + 1, hidden, "window occlusion changed");
            }
            WindowEvent::Focused(focused) => {
                info!(window = i + 1, focused, "window focus changed");
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        physical_key,
                        location,
                        repeat,
                        state: ElementState::Pressed,
                        ..
                    },
                is_synthetic,
                ..
            } => {
                if self.exits_on_input() {
                    // Windows reports keys already down when the window gains
                    // focus (the Enter that pressed the host's Preview button);
                    // those, anything in the first moments, and the auto-repeat
                    // of a key held since before, do not count.
                    if is_synthetic || repeat || !self.input_counts() {
                        tracing::debug!(is_synthetic, repeat, ?logical_key, "ignoring key");
                        return;
                    }
                    if is_modifier(&logical_key) {
                        // Once in the log, for diagnosis; then quietly.
                        if !self.modifier_logged {
                            self.modifier_logged = true;
                            info!(
                                ?logical_key,
                                ?physical_key,
                                ?location,
                                "modifier key alone, ignored"
                            );
                        }
                        return;
                    }
                    info!(
                        ?logical_key,
                        ?physical_key,
                        ?location,
                        elapsed_s = self.started.elapsed().as_secs_f64(),
                        "key pressed, exiting"
                    );
                    event_loop.exit();
                    return;
                }
                match logical_key {
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Character(c) if c == "q" => event_loop.exit(),
                    Key::Character(c) if c == "s" => self.snapshot(),
                    Key::Named(
                        NamedKey::Space
                        | NamedKey::ArrowRight
                        | NamedKey::ArrowUp
                        | NamedKey::PageUp
                        | NamedKey::Enter
                        | NamedKey::Tab,
                    ) => self.step(1),
                    Key::Named(
                        NamedKey::Backspace
                        | NamedKey::ArrowLeft
                        | NamedKey::ArrowDown
                        | NamedKey::PageDown,
                    ) => self.step(-1),
                    _ => {}
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                device_id,
            } => {
                if !self.exits_on_input() {
                    self.step(if button == MouseButton::Left { 1 } else { -1 });
                } else if self.input_counts() {
                    info!(?button, ?device_id, "mouse button, exiting");
                    event_loop.exit();
                }
            }
            WindowEvent::MouseWheel {
                delta, device_id, ..
            } => {
                if self.input_counts() {
                    info!(?delta, ?device_id, "mouse wheel, exiting");
                    event_loop.exit();
                }
            }
            // Only a touch that begins: a pen hovering over a convertible's
            // screen reports moves, and those are not a user's touch.
            WindowEvent::Touch(touch) => {
                if self.input_counts() && touch.phase == winit::event::TouchPhase::Started {
                    info!(device_id = ?touch.device_id, "touch, exiting");
                    event_loop.exit();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !self.exits_on_input() {
                    return;
                }
                // The first events after the windows appear are synthetic;
                // only a real movement counts.
                let pos = (position.x, position.y);
                if !self.input_counts() {
                    self.cursor_origin = Some(position);
                    return;
                }
                match self.cursor_origin {
                    None => self.cursor_origin = Some(position),
                    Some(origin) => {
                        let threshold = self.move_threshold();
                        if moved_far((origin.x, origin.y), pos, threshold) {
                            info!(
                                detector = "window event",
                                dx = pos.0 - origin.x,
                                dy = pos.1 - origin.y,
                                threshold,
                                elapsed_s = self.started.elapsed().as_secs_f64(),
                                "mouse moved, exiting"
                            );
                            event_loop.exit();
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // A preview whose host window is gone may get no frames at all (no
        // area, nothing to render), so frames cannot be what checks for it:
        // look twice a second regardless.
        if let Mode::Preview(_) = self.mode {
            if self.preview_orphaned() {
                event_loop.exit();
                return;
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                Instant::now() + Duration::from_millis(500),
            ));
        }
    }

    fn exiting(&mut self, _el: &ActiveEventLoop) {
        // Stop the threads before the windows go away.
        info!("event loop ending; stopping the engine");
        self.engine = None;
        info!("engine stopped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_alone_do_not_count() {
        for key in [
            NamedKey::Alt,
            NamedKey::AltGraph,
            NamedKey::Control,
            NamedKey::Shift,
            NamedKey::Super,
            NamedKey::Meta,
            NamedKey::Fn,
        ] {
            assert!(is_modifier(&Key::Named(key)), "{key:?}");
        }
        for key in [
            NamedKey::Escape,
            NamedKey::Space,
            NamedKey::Enter,
            NamedKey::CapsLock,
            NamedKey::ArrowLeft,
        ] {
            assert!(!is_modifier(&Key::Named(key)), "{key:?}");
        }
        assert!(!is_modifier(&Key::Character("a".into())));
    }

    #[test]
    fn movement_threshold_is_a_radius() {
        assert!(!moved_far((0.0, 0.0), (20.0, 20.0), 30.0));
        assert!(moved_far((0.0, 0.0), (25.0, 25.0), 30.0));
        assert!(!moved_far((5.0, 5.0), (5.0, 5.0), 0.5));
    }
}
