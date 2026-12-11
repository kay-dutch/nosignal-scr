//! Threads: one simulation thread per monitor, a director that tells them
//! when to change channel, and a presenter (the caller) that owns the
//! windows.
//!
//! ```text
//!   director ──Command──▶ worker 0 ──Frame──▶ presenter (main thread)
//!            ──Command──▶ worker 1 ──Frame──▶      │
//!            ◀── Step(±1) ─────────────────────────┘
//! ```
//!
//! Each worker runs on a fixed timer, renders into a buffer it got back from
//! the presenter (so no frame is rendered while the presenter is behind),
//! and notifies the presenter through the `on_frame` callback.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::lineup::{Effect, Lineup, StationRef};
use crate::priority::lower_thread_priority;
use crate::set::{Set, SetConfig};
use crate::settings::{EffectsMode, Shuffle, Walk};
use crate::stations::Stations;

/// Something a worker should do.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Command {
    /// The window is now this many device pixels.
    Resize {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// Tune to this channel, with the retune transition, optionally with
    /// an effect chosen by the director.
    Tune {
        /// The channel on the dial.
        channel: usize,
        /// An effect to use instead of rolling one.
        effect: Option<Effect>,
    },
    /// Use this dial from now on (a reshuffle).
    Lineup(Arc<Lineup>),
    /// Move this many channels along the dial.
    Step(i64),
    /// (Re)start the switch-on at this instant.
    PowerOn(Instant),
    /// Stop the worker thread.
    Quit,
}

/// A rendered frame, handed from a worker to the presenter.  Give the
/// buffer back with [`Engine::recycle`] once it has been drawn.
#[derive(Debug)]
pub struct Frame {
    /// `width * height` pixels of `0x00RRGGBB`.
    pub buf: Vec<u32>,
    /// Frame width in pixels.
    pub width: u32,
    /// Frame height in pixels.
    pub height: u32,
    /// The channel the set was on when this frame was rendered.
    pub channel: usize,
}

/// How the monitors behave as a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Choreography {
    /// All sets show the same channel; changes ripple from monitor 0 across
    /// the others, and they warm up one after another.
    #[default]
    Synchronized,
    /// Every set flips channels on its own schedule.
    Independent,
}

/// Settings for the engine and every set it drives.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Frames per second each set renders.
    pub fps: f64,
    /// How the monitors behave as a group.
    pub choreography: Choreography,
    /// Delay between one monitor retuning and the next, when synchronized.
    pub ripple: Duration,
    /// Which way a change travels across the monitors.
    pub walk: Walk,
    /// How effects are assigned.
    pub effects: EffectsMode,
    /// When the dial is reshuffled.
    pub shuffle: Shuffle,
    /// Which monitors run; empty means all of them.
    pub enabled: Vec<bool>,
    /// Per-set options.
    pub set: SetConfig,
    /// Random seed; each monitor derives its own from it.
    pub seed: u64,
    /// Threads for the simulation's internal parallelism; `None` picks a
    /// modest default that leaves cores free.
    pub threads: Option<usize>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            fps: 30.0,
            choreography: Choreography::Synchronized,
            ripple: Duration::from_millis(250),
            walk: Walk::default(),
            effects: EffectsMode::default(),
            shuffle: Shuffle::default(),
            enabled: Vec::new(),
            set: SetConfig::default(),
            seed: 0,
            threads: None,
        }
    }
}

enum DirectorMessage {
    Step(i64),
    Quit,
}

struct Worker {
    cmd: Sender<Command>,
    /// Behind a mutex only so that `Engine` is `Sync` and can be shared
    /// between screens from a static; the presenter is the sole reader.
    frames: Mutex<Receiver<Frame>>,
    recycle: Sender<Vec<u32>>,
    handle: Option<JoinHandle<()>>,
}

/// The running simulation for all monitors.
pub struct Engine {
    workers: Vec<Worker>,
    director: Sender<DirectorMessage>,
    director_handle: Option<JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("monitors", &self.workers.len())
            .finish()
    }
}

impl Engine {
    /// Start one worker per monitor plus the director.  `on_frame(i)` is
    /// called from worker `i`'s thread whenever a frame is ready; it should
    /// just wake the presenter.
    pub fn start(
        cfg: &EngineConfig,
        stations: Arc<Stations>,
        lineup: Arc<Lineup>,
        n_monitors: usize,
        on_frame: impl Fn(usize) + Send + Sync + 'static,
    ) -> Self {
        configure_rayon(cfg.threads);
        let on_frame = Arc::new(on_frame);
        let shutdown = Arc::new(AtomicBool::new(false));
        let period = Duration::from_secs_f64(1.0 / cfg.fps.max(1.0));

        let mut workers = Vec::with_capacity(n_monitors.max(1));
        let mut cmd_senders = Vec::new();
        for i in 0..n_monitors.max(1) {
            let (command_tx, command_rx) = mpsc::channel();
            let (frame_tx, frame_rx) = mpsc::channel();
            let (recycle_tx, recycle_rx) = mpsc::channel();
            let set = Set::new(
                Arc::clone(&stations),
                Arc::clone(&lineup),
                &cfg.set,
                cfg.seed.wrapping_add(i as u64 * 0x9E37_79B9_7F4A_7C15),
            );
            let on_frame = Arc::clone(&on_frame);
            let handle = std::thread::Builder::new()
                .name(format!("nosignal-set-{i}"))
                .spawn(move || {
                    worker_loop(i, set, period, command_rx, frame_tx, recycle_rx, &*on_frame)
                })
                .expect("spawn worker thread");
            cmd_senders.push(command_tx.clone());
            workers.push(Worker {
                cmd: command_tx,
                frames: Mutex::new(frame_rx),
                recycle: recycle_tx,
                handle: Some(handle),
            });
        }

        let (director_tx, director_rx) = mpsc::channel();
        let schedule = Schedule::new(
            ScheduleConfig::from_engine(cfg),
            lineup,
            n_monitors.max(1),
            Instant::now(),
            fastrand::Rng::with_seed(cfg.seed ^ 0xD1EC),
        );
        let shutdown_flag = Arc::clone(&shutdown);
        let director_handle = std::thread::Builder::new()
            .name("nosignal-director".into())
            .spawn(move || director_loop(schedule, cmd_senders, director_rx, shutdown_flag))
            .expect("spawn director thread");

        Self {
            workers,
            director: director_tx,
            director_handle: Some(director_handle),
            shutdown,
        }
    }

    /// How many monitors (workers) are running.
    pub fn monitors(&self) -> usize {
        self.workers.len()
    }

    /// Send a command to one monitor's worker.
    pub fn send(&self, monitor: usize, cmd: Command) {
        if let Some(w) = self.workers.get(monitor) {
            let _ = w.cmd.send(cmd);
        }
    }

    /// Ask the director to flip every monitor forward or back.
    pub fn step(&self, delta: i64) {
        let _ = self.director.send(DirectorMessage::Step(delta));
    }

    /// The newest frame waiting for a monitor, if any.  Older queued frames
    /// are recycled.
    pub fn take_frame(&self, monitor: usize) -> Option<Frame> {
        let w = self.workers.get(monitor)?;
        let frames = w.frames.lock().ok()?;
        let mut latest = None;
        while let Ok(f) = frames.try_recv() {
            if let Some(old) = latest.replace(f) {
                let _ = w.recycle.send(old.buf);
            }
        }
        latest
    }

    /// Return a frame's buffer to its worker.
    pub fn recycle(&self, monitor: usize, buf: Vec<u32>) {
        if let Some(w) = self.workers.get(monitor) {
            let _ = w.recycle.send(buf);
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let _ = self.director.send(DirectorMessage::Quit);
        for w in &self.workers {
            let _ = w.cmd.send(Command::Quit);
        }
        if let Some(h) = self.director_handle.take() {
            let _ = h.join();
        }
        for w in &mut self.workers {
            if let Some(h) = w.handle.take() {
                let _ = h.join();
            }
        }
    }
}

fn configure_rayon(threads: Option<usize>) {
    let n = threads.unwrap_or_else(|| {
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        (cores / 2).clamp(1, 8)
    });
    // Fails harmlessly if the global pool already exists.
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .thread_name(|i| format!("nosignal-sim-{i}"))
        .start_handler(|_| lower_thread_priority())
        .build_global();
}

fn worker_loop(
    index: usize,
    mut set: Set,
    period: Duration,
    command_rx: Receiver<Command>,
    frame_tx: Sender<Frame>,
    recycle_rx: Receiver<Vec<u32>>,
    on_frame: &(dyn Fn(usize) + Send + Sync),
) {
    lower_thread_priority();
    // Two buffers in flight: one being drawn by the presenter, one being
    // rendered here.
    let mut pool: Vec<Vec<u32>> = vec![Vec::new(), Vec::new()];
    let mut next = Instant::now();
    loop {
        // Handle commands until the next tick.
        loop {
            let now = Instant::now();
            let wait = next.saturating_duration_since(now);
            match command_rx.recv_timeout(wait) {
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(cmd) => apply(&mut set, cmd),
                Err(RecvTimeoutError::Timeout) => break,
            }
        }
        let now = Instant::now();
        next += period;
        if next < now {
            // We fell behind (sleep, heavy load): resynchronise the timer.
            next = now + period;
        }

        while let Ok(b) = recycle_rx.try_recv() {
            pool.push(b);
        }
        let (w, h) = set.size();
        if w == 0 || h == 0 {
            continue;
        }
        // No free buffer: the presenter has not drawn the last frames yet,
        // so skip this tick rather than pile up work.
        let Some(mut buf) = pool.pop() else { continue };
        buf.resize(w * h, 0);
        set.render(now, &mut buf);
        let frame = Frame {
            buf,
            width: w as u32,
            height: h as u32,
            channel: set.channel(),
        };
        if frame_tx.send(frame).is_err() {
            return;
        }
        on_frame(index);
    }
}

fn apply(set: &mut Set, cmd: Command) {
    match cmd {
        Command::Resize { width, height } => set.resize(width as usize, height as usize),
        Command::Tune { channel, effect } => set.set_channel(channel, effect),
        Command::Lineup(lineup) => set.set_lineup(lineup),
        Command::Step(d) => set.step_channel(d),
        Command::PowerOn(at) => set.power_on(at),
        Command::Quit => {}
    }
}

/// The part of [`EngineConfig`] the schedule needs.
#[derive(Debug, Clone)]
pub struct ScheduleConfig {
    /// How the monitors behave as a group.
    pub choreography: Choreography,
    /// Delay between one monitor retuning and the next, when synchronized.
    pub ripple: Duration,
    /// Which way a change travels across the monitors.
    pub walk: Walk,
    /// How effects are assigned.
    pub effects: EffectsMode,
    /// When the dial is reshuffled.
    pub shuffle: Shuffle,
    /// Which monitors run; empty means all of them.
    pub enabled: Vec<bool>,
}

impl ScheduleConfig {
    /// Pick the scheduling fields out of an engine config.
    pub fn from_engine(cfg: &EngineConfig) -> Self {
        Self {
            choreography: cfg.choreography,
            ripple: cfg.ripple,
            walk: cfg.walk,
            effects: cfg.effects,
            shuffle: cfg.shuffle,
            enabled: cfg.enabled.clone(),
        }
    }
}

/// Decides when each monitor changes channel, to what, and with which
/// effect.  Pure: it produces commands with a monitor index and the caller
/// delivers them, so the director thread and the headless recorder share it.
#[derive(Debug)]
pub struct Schedule {
    cfg: ScheduleConfig,
    /// The dial each monitor is on (one shared `Arc` when synchronized).
    lineups: Vec<Arc<Lineup>>,
    channel: Vec<usize>,
    /// Passes over the dial per monitor; each pass lengthens the dwell.
    cycle: Vec<u32>,
    /// Changes so far per monitor (a "pass" in random mode).
    changes: Vec<u32>,
    change_at: Vec<Instant>,
    /// Commands waiting for their ripple delay.
    pending: Vec<(Instant, usize, Command)>,
    rng: fastrand::Rng,
}

/// Let the set switch on before the first flip.
const SWITCH_ON: Duration = Duration::from_millis(2500);
/// Never let a wait exceed this, so shutdown is prompt.
const MAX_WAIT: Duration = Duration::from_millis(500);

impl Schedule {
    /// A schedule for `monitors` monitors starting at `start`.  The
    /// commands that switch the sets on are queued immediately; collect
    /// them with [`Schedule::tick`].
    pub fn new(
        mut cfg: ScheduleConfig,
        lineup: Arc<Lineup>,
        monitors: usize,
        start: Instant,
        mut rng: fastrand::Rng,
    ) -> Self {
        let n = monitors.max(1);
        // Only the monitors driven here count: with every one of them
        // switched off nothing would show anywhere, so the first runs.
        cfg.enabled = crate::settings::active_monitors(&cfg.enabled, n);
        let mut pending = Vec::new();
        let mut ripple_delay = 0usize;
        for i in 0..n {
            if !cfg.enabled.get(i).copied().unwrap_or(true) {
                continue;
            }
            let delay = match cfg.choreography {
                Choreography::Synchronized => cfg.ripple.saturating_mul(3 * ripple_delay as u32),
                Choreography::Independent => Duration::from_millis(rng.u64(0..2500)),
            };
            ripple_delay += 1;
            pending.push((start, i, Command::PowerOn(start + delay)));
        }
        let first_dwell = lineup.dwell_for(0, 0);
        let first_change = start + (first_dwell + Duration::from_millis(800)).max(SWITCH_ON);
        let mut lineups = vec![Arc::clone(&lineup); n];
        let mut change_at = vec![first_change; n];
        if cfg.choreography == Choreography::Independent {
            // Every monitor on its own: a dial of its own (the same
            // channels in another order; static stays first) and a first
            // change of its own, so they do not move in step.
            for i in 0..n {
                change_at[i] += Duration::from_millis(rng.u64(0..3000));
                if i > 0 {
                    let l = Arc::new(lineup.reshuffled(&mut rng));
                    pending.push((start, i, Command::Lineup(Arc::clone(&l))));
                    lineups[i] = l;
                }
            }
        }
        Self {
            lineups,
            channel: vec![0; n],
            cycle: vec![0; n],
            changes: vec![0; n],
            change_at,
            pending,
            cfg,
            rng,
        }
    }

    fn enabled(&self, i: usize) -> bool {
        self.cfg.enabled.get(i).copied().unwrap_or(true)
    }

    /// The enabled monitors in the order a change travels across them.
    fn walk_order(&mut self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.channel.len())
            .filter(|&i| self.enabled(i))
            .collect();
        let right_to_left = match self.cfg.walk {
            // Independent monitors do not walk; should a change still reach
            // them all at once (a manual flip), go left to right.
            Walk::LeftToRight | Walk::Independent => false,
            Walk::RightToLeft => true,
            Walk::Random => self.rng.bool(),
        };
        if right_to_left {
            order.reverse();
        }
        order
    }

    /// When the next automatic change or rippled command is due.
    pub fn next_due(&self) -> Instant {
        let changes = self
            .change_at
            .iter()
            .enumerate()
            .filter(|&(i, _)| self.enabled(i))
            .map(|(_, &t)| t);
        let pending = self.pending.iter().map(|&(at, ..)| at);
        changes
            .chain(pending)
            .min()
            .unwrap_or_else(|| Instant::now() + MAX_WAIT)
    }

    /// How long the caller may sleep before calling [`Schedule::tick`].
    pub fn wait(&self, now: Instant) -> Duration {
        self.next_due().saturating_duration_since(now).min(MAX_WAIT)
    }

    /// Advance to `now`: release due rippled commands and make the
    /// automatic changes that are due.  Returns `(monitor, command)` pairs
    /// in delivery order.
    pub fn tick(&mut self, now: Instant) -> Vec<(usize, Command)> {
        match self.cfg.choreography {
            Choreography::Synchronized => {
                if self
                    .enabled_monitors()
                    .into_iter()
                    .any(|i| now >= self.change_at[i])
                {
                    let current = self.channel_of_first_enabled();
                    let c = self.next_channel(0, current);
                    self.change_all(c, now);
                }
            }
            Choreography::Independent => {
                for i in self.enabled_monitors() {
                    if now >= self.change_at[i] {
                        let c = self.next_channel(i, self.channel[i]);
                        self.change_one(i, c, now, None);
                    }
                }
            }
        }
        self.release(now)
    }

    /// A manual flip of every monitor by `delta`, rippled when synchronized.
    pub fn step(&mut self, delta: i64, now: Instant) -> Vec<(usize, Command)> {
        match self.cfg.choreography {
            Choreography::Synchronized => {
                let n = self.channels() as i64;
                let c = (self.channel_of_first_enabled() as i64 + delta).rem_euclid(n) as usize;
                self.change_all(c, now);
            }
            Choreography::Independent => {
                for i in self.enabled_monitors() {
                    let n = self.lineups[i].len().max(1) as i64;
                    let c = (self.channel[i] as i64 + delta).rem_euclid(n) as usize;
                    self.change_one(i, c, now, None);
                }
            }
        }
        self.release(now)
    }

    /// The channel after `current` on monitor `i`: the next on the dial, or
    /// a random one when the dial is "completely random".  Monitors on their
    /// own pick random channels that no other monitor shows at the time
    /// (the owner's wish, 2026-12-11: screens never match).
    fn next_channel(&mut self, i: usize, current: usize) -> usize {
        if self.cfg.shuffle == Shuffle::Random && self.cfg.choreography == Choreography::Independent
        {
            let busy: Vec<StationRef> = self
                .enabled_monitors()
                .into_iter()
                .filter(|&j| j != i)
                .filter_map(|j| {
                    self.lineups[j]
                        .channels
                        .get(self.channel[j])
                        .map(|c| c.station)
                })
                .collect();
            self.lineups[i].random_next_avoiding(current, &busy, &mut self.rng)
        } else if self.cfg.shuffle == Shuffle::Random {
            self.lineups[i].random_next(current, &mut self.rng)
        } else {
            (current + 1) % self.lineups[i].len().max(1)
        }
    }

    fn enabled_monitors(&self) -> Vec<usize> {
        (0..self.channel.len())
            .filter(|&i| self.enabled(i))
            .collect()
    }

    fn channels(&self) -> usize {
        self.lineups.first().map_or(1, |l| l.len().max(1))
    }

    fn channel_of_first_enabled(&self) -> usize {
        self.enabled_monitors()
            .first()
            .map_or(0, |&i| self.channel[i])
    }

    /// Every enabled monitor to channel `c`, rippled in walk order; one
    /// effect for all when effects are "single"; a reshuffle on wrap when
    /// the dial reshuffles every cycle.
    fn change_all(&mut self, c: usize, now: Instant) {
        let effect = match self.cfg.effects {
            EffectsMode::Single => Some(Effect::roll(&mut self.rng)),
            _ => None,
        };
        let wrapped = c == 0;
        let new_lineup = if wrapped && self.cfg.shuffle == Shuffle::Cycle {
            Some(Arc::new(self.lineups[0].reshuffled(&mut self.rng)))
        } else {
            None
        };
        for (k, i) in self.walk_order().into_iter().enumerate() {
            let at = now + self.cfg.ripple.saturating_mul(k as u32);
            if let Some(l) = &new_lineup {
                self.lineups[i] = Arc::clone(l);
                self.pending.push((at, i, Command::Lineup(Arc::clone(l))));
            }
            self.change_one(i, c, at, effect);
        }
    }

    fn change_one(&mut self, i: usize, c: usize, at: Instant, effect: Option<Effect>) {
        self.changes[i] += 1;
        let wrapped = match self.cfg.shuffle {
            // A random dial has no wrap; count a pass every dial's worth.
            Shuffle::Random => self.changes[i].is_multiple_of(self.lineups[i].len().max(1) as u32),
            _ => c == 0 && self.channel[i] != 0,
        };
        if wrapped {
            self.cycle[i] += 1;
            if self.cfg.choreography == Choreography::Independent
                && self.cfg.shuffle == Shuffle::Cycle
            {
                let l = Arc::new(self.lineups[i].reshuffled(&mut self.rng));
                self.lineups[i] = Arc::clone(&l);
                self.pending.push((at, i, Command::Lineup(l)));
            }
        }
        self.channel[i] = c;
        self.change_at[i] = at + self.lineups[i].dwell_for(c, self.cycle[i]);
        self.pending
            .push((at, i, Command::Tune { channel: c, effect }));
    }

    /// Hand out the pending commands that are due, in order.
    fn release(&mut self, now: Instant) -> Vec<(usize, Command)> {
        let mut due = Vec::new();
        self.pending.retain(|(at, i, cmd)| {
            if *at <= now {
                due.push((*i, cmd.clone()));
                false
            } else {
                true
            }
        });
        due
    }
}

/// The director thread: runs a [`Schedule`] and delivers its commands.
fn director_loop(
    mut schedule: Schedule,
    workers: Vec<Sender<Command>>,
    rx: Receiver<DirectorMessage>,
    shutdown: Arc<AtomicBool>,
) {
    lower_thread_priority();
    let deliver = |commands: Vec<(usize, Command)>| {
        for (i, cmd) in commands {
            if let Some(w) = workers.get(i) {
                let _ = w.send(cmd);
            }
        }
    };
    while !shutdown.load(Ordering::Relaxed) {
        let now = Instant::now();
        deliver(schedule.tick(now));
        match rx.recv_timeout(schedule.wait(now)) {
            Ok(DirectorMessage::Quit) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(DirectorMessage::Step(delta)) => deliver(schedule.step(delta, Instant::now())),
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analogtv::Fit;
    use crate::lineup::{ColorBars, Dwell};
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn engine_is_shareable_between_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Engine>();
    }

    #[test]
    fn workers_produce_frames_and_recycle_buffers() {
        let mut rng = fastrand::Rng::with_seed(3);
        let stations = Stations::builtin(Fit::Letterbox, &mut rng).shared();
        let lineup = Arc::new(Lineup::generate(
            &stations,
            ColorBars::Normal,
            Dwell::default(),
            &mut rng,
        ));
        let cfg = EngineConfig {
            fps: 60.0,
            threads: Some(2),
            ..EngineConfig::default()
        };
        let count = Arc::new(AtomicUsize::new(0));
        let c2 = Arc::clone(&count);
        let engine = Engine::start(&cfg, stations, lineup, 2, move |_| {
            c2.fetch_add(1, Ordering::Relaxed);
        });
        for m in 0..2 {
            engine.send(
                m,
                Command::Resize {
                    width: 320,
                    height: 240,
                },
            );
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut got = [0usize; 2];
        while Instant::now() < deadline && got.iter().any(|&g| g < 3) {
            for (m, g) in got.iter_mut().enumerate() {
                if let Some(f) = engine.take_frame(m) {
                    assert_eq!((f.width, f.height), (320, 240));
                    assert_eq!(f.buf.len(), 320 * 240);
                    *g += 1;
                    engine.recycle(m, f.buf);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(got.iter().all(|&g| g >= 3), "{got:?}");
        assert!(count.load(Ordering::Relaxed) >= 6);
        engine.step(1);
        drop(engine);
    }

    fn lineup_of(n: usize) -> Arc<Lineup> {
        use crate::analogtv::Input;
        use crate::stations::Station;
        let stations = Stations {
            list: (0..n)
                .map(|i| Station {
                    name: format!("picture {i}"),
                    input: Input::new(),
                    scrambled: Input::new(),
                    raster: Vec::new(),
                    clock: None,
                    monochrome: false,
                })
                .collect(),
        };
        let mut rng = fastrand::Rng::with_seed(1);
        Arc::new(Lineup::generate(
            &stations,
            ColorBars::None,
            Dwell::default(),
            &mut rng,
        ))
    }

    fn schedule(cfg: ScheduleConfig, monitors: usize) -> (Schedule, Instant) {
        let start = Instant::now();
        let s = Schedule::new(
            cfg,
            lineup_of(5),
            monitors,
            start,
            fastrand::Rng::with_seed(3),
        );
        (s, start)
    }

    fn tunes(cmds: &[(usize, Command)]) -> Vec<(usize, usize, Option<Effect>)> {
        cmds.iter()
            .filter_map(|(i, c)| match c {
                Command::Tune { channel, effect } => Some((*i, *channel, *effect)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn schedule_switches_on_and_ripples_in_walk_order() {
        let cfg = ScheduleConfig {
            choreography: Choreography::Synchronized,
            ripple: Duration::from_millis(100),
            walk: Walk::RightToLeft,
            effects: EffectsMode::Random,
            shuffle: Shuffle::Launch,
            enabled: vec![true, false, true],
        };
        let (mut s, start) = schedule(cfg, 3);
        let first = s.tick(start);
        let powered: Vec<usize> = first
            .iter()
            .filter(|(_, c)| matches!(c, Command::PowerOn(_)))
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(powered, vec![0, 2], "disabled monitor 1 never switches on");
        // Force a change: step at t0 + 10 s.
        let t = start + Duration::from_secs(10);
        let now_cmds = s.step(1, t);
        assert_eq!(tunes(&now_cmds), vec![(2, 1, None)], "rightmost first");
        let later = s.tick(t + Duration::from_millis(100));
        assert_eq!(
            tunes(&later),
            vec![(0, 1, None)],
            "then the leftmost, one ripple later"
        );
    }

    #[test]
    fn every_screen_on_its_own_picks_its_own_random_channels() {
        // "Every screen on its own" with "Completely random": each monitor
        // gets a dial of its own, changes channel at its own times, and
        // never shows what another monitor shows.
        let mut config = crate::Config::default();
        config.apply_settings(&crate::Settings {
            walk: Walk::Independent,
            shuffle: Shuffle::Random,
            ..crate::Settings::default()
        });
        assert_eq!(config.engine.choreography, Choreography::Independent);
        let (mut s, start) = schedule(ScheduleConfig::from_engine(&config.engine), 3);
        let mut first = s.tick(start);
        let own_dials: Vec<usize> = first
            .iter()
            .filter(|(_, c)| matches!(c, Command::Lineup(_)))
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(
            own_dials,
            vec![1, 2],
            "monitors 2 and 3 get dials of their own"
        );
        let mut seen: Vec<Vec<usize>> = vec![Vec::new(); 3];
        let mut together = 0;
        let mut t = start;
        while t < start + Duration::from_secs(600) {
            let tuned = tunes(&first);
            if tuned.len() == 3 {
                together += 1;
            }
            for (i, channel, _) in tuned {
                seen[i].push(channel);
            }
            // No two screens on the same station, once they have left the
            // snow they all warm up on.
            for a in 0..3 {
                for b in a + 1..3 {
                    if s.changes[a] == 0 && s.changes[b] == 0 {
                        continue;
                    }
                    let station = |m: usize| s.lineups[m].channels[s.channel[m]].station;
                    assert_ne!(
                        station(a),
                        station(b),
                        "monitors {a} and {b} match at {:?}",
                        t - start
                    );
                }
            }
            t += Duration::from_millis(100);
            first = s.tick(t);
        }
        assert!(
            seen.iter().all(|v| v.len() >= 10),
            "every monitor keeps changing: {seen:?}"
        );
        assert!(
            seen[0] != seen[1] && seen[1] != seen[2] && seen[0] != seen[2],
            "each monitor follows its own random channels: {seen:?}"
        );
        assert_eq!(
            together, 0,
            "the monitors never all change at the same moment"
        );
    }

    #[test]
    fn only_unconnected_monitors_on_still_runs_the_first() {
        // One screen, and the switches tick only monitors 2 to 4.
        let cfg = ScheduleConfig {
            choreography: Choreography::Synchronized,
            ripple: Duration::ZERO,
            walk: Walk::LeftToRight,
            effects: EffectsMode::Random,
            shuffle: Shuffle::Launch,
            enabled: vec![false, true, true, true],
        };
        let (mut s, start) = schedule(cfg, 1);
        let powered: Vec<usize> = s
            .tick(start)
            .iter()
            .filter(|(_, c)| matches!(c, Command::PowerOn(_)))
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(powered, vec![0]);
    }

    #[test]
    fn all_monitors_off_still_runs_the_first() {
        let cfg = ScheduleConfig {
            choreography: Choreography::Synchronized,
            ripple: Duration::ZERO,
            walk: Walk::LeftToRight,
            effects: EffectsMode::Random,
            shuffle: Shuffle::Launch,
            enabled: vec![false, false],
        };
        let (mut s, start) = schedule(cfg, 2);
        let powered: Vec<usize> = s
            .tick(start)
            .iter()
            .filter(|(_, c)| matches!(c, Command::PowerOn(_)))
            .map(|(i, _)| *i)
            .collect();
        assert_eq!(powered, vec![0]);
    }

    #[test]
    fn single_effect_is_shared_and_cycle_reshuffles() {
        let cfg = ScheduleConfig {
            choreography: Choreography::Synchronized,
            ripple: Duration::ZERO,
            walk: Walk::LeftToRight,
            effects: EffectsMode::Single,
            shuffle: Shuffle::Cycle,
            enabled: Vec::new(),
        };
        let (mut s, start) = schedule(cfg, 2);
        s.tick(start);
        let t = start + Duration::from_secs(10);
        let cmds = s.step(1, t);
        let tuned = tunes(&cmds);
        assert_eq!(tuned.len(), 2);
        assert!(
            tuned[0].2.is_some() && tuned[0].2 == tuned[1].2,
            "{tuned:?}"
        );
        // Step back to channel 0 (a wrap): both monitors get a new dial first.
        let cmds = s.step(-1, t + Duration::from_secs(1));
        let kinds: Vec<&str> = cmds
            .iter()
            .map(|(_, c)| match c {
                Command::Lineup(_) => "lineup",
                Command::Tune { .. } => "tune",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, vec!["lineup", "tune", "lineup", "tune"]);
    }
}
