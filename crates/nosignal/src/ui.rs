//! The settings dialog: a small window the app draws itself, with the same
//! text renderer as the news ticker, so it looks the same everywhere and
//! needs no toolkit.

use std::num::NonZeroU32;
use std::sync::Arc;

use anyhow::{Context, Result};
use nosignal_core::overlay::{self, Canvas, Face, Typesetter};
use nosignal_core::{EffectsMode, Settings, Shuffle, Walk, settings::MAX_MONITORS};
use tracing::{error, info};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, KeyEvent, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{CursorIcon, Window, WindowId};

use crate::present;

/// Dialog size in logical pixels.
const WIDTH: f32 = 540.0;
const HEIGHT: f32 = 676.0;

const BACKGROUND: [u8; 3] = [24, 24, 30];
const PANEL: [u8; 3] = [36, 36, 46];
const TEXT: [u8; 3] = [232, 232, 236];
const DIM: [u8; 3] = [150, 150, 165];
const ACCENT: [u8; 3] = [255, 120, 70];
const BUTTON: [u8; 3] = [60, 60, 78];
const LINK: [u8; 3] = [120, 170, 255];
const ERROR: [u8; 3] = [255, 96, 96];

/// Where the support link goes.
pub const PATREON_URL: &str = "https://patreon.com/k_dutch";

/// What clicking a widget changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Shuffle(Shuffle),
    Walk(Walk),
    Effects(EffectsMode),
    Monitor(usize),
    /// Transition delay in tenths of a second (so it can be `Eq`).
    RippleTenths(u32),
    Save,
    Cancel,
    /// Open the Patreon page in the browser.
    Support,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Radio,
    Check,
    Button,
    Link,
}

/// A clickable thing, in logical pixels.
#[derive(Debug, Clone)]
struct Widget {
    kind: Kind,
    action: Action,
    label: String,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Widget {
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
}

/// Lay the dialog out.
fn layout() -> Vec<Widget> {
    let mut v = Vec::new();
    let row = 26.0;
    let mut y = 70.0;
    fn radio(v: &mut Vec<Widget>, y: &mut f32, action: Action, label: &str) {
        v.push(Widget {
            kind: Kind::Radio,
            action,
            label: label.into(),
            x: 36.0,
            y: *y,
            w: WIDTH - 72.0,
            h: 26.0,
        });
        *y += 26.0;
    }
    radio(
        &mut v,
        &mut y,
        Action::Shuffle(Shuffle::Launch),
        "Shuffle the channels once per launch",
    );
    radio(
        &mut v,
        &mut y,
        Action::Shuffle(Shuffle::Cycle),
        "Reshuffle every full cycle of the dial",
    );
    radio(
        &mut v,
        &mut y,
        Action::Shuffle(Shuffle::Random),
        "Completely random",
    );
    y += 40.0;
    for i in 0..MAX_MONITORS {
        v.push(Widget {
            kind: Kind::Check,
            action: Action::Monitor(i),
            label: format!("Monitor {}", i + 1),
            x: 36.0 + i as f32 * 118.0,
            y,
            w: 112.0,
            h: row,
        });
    }
    y += row + 40.0;
    radio(
        &mut v,
        &mut y,
        Action::Walk(Walk::LeftToRight),
        "Left to right",
    );
    radio(
        &mut v,
        &mut y,
        Action::Walk(Walk::RightToLeft),
        "Right to left",
    );
    radio(
        &mut v,
        &mut y,
        Action::Walk(Walk::Random),
        "Random direction each time",
    );
    radio(
        &mut v,
        &mut y,
        Action::Walk(Walk::Independent),
        "Every screen on its own",
    );
    y += 40.0;
    radio(&mut v, &mut y, Action::RippleTenths(5), "Half a second");
    radio(&mut v, &mut y, Action::RippleTenths(10), "One second");
    radio(&mut v, &mut y, Action::RippleTenths(30), "Three seconds");
    y += 40.0;
    radio(
        &mut v,
        &mut y,
        Action::Effects(EffectsMode::Random),
        "Random on every tune",
    );
    radio(
        &mut v,
        &mut y,
        Action::Effects(EffectsMode::Stick),
        "Stick to the channel",
    );
    radio(
        &mut v,
        &mut y,
        Action::Effects(EffectsMode::Single),
        "The same on all monitors",
    );
    v.push(Widget {
        kind: Kind::Button,
        action: Action::Save,
        label: "Save".into(),
        x: WIDTH - 236.0,
        y: HEIGHT - 56.0,
        w: 100.0,
        h: 34.0,
    });
    v.push(Widget {
        kind: Kind::Button,
        action: Action::Cancel,
        label: "Cancel".into(),
        x: WIDTH - 124.0,
        y: HEIGHT - 56.0,
        w: 100.0,
        h: 34.0,
    });
    v.push(Widget {
        kind: Kind::Link,
        action: Action::Support,
        label: "Support this project on Patreon".into(),
        x: 36.0,
        y: HEIGHT - 52.0,
        w: 230.0,
        h: 26.0,
    });
    v
}

/// Section headings, at the same logical positions as the layout.  `main`
/// is the main display's place among the monitors, left to right, when
/// known: Windows numbers displays from the main one, the saver from the
/// left, so the heading says which box that is.
fn headings(main: Option<usize>) -> Vec<(f32, String)> {
    let row = 26.0;
    let y0 = 70.0;
    let monitors = match main {
        Some(i) => format!("Monitors, left to right (main: {})", i + 1),
        None => "Monitors, left to right".to_string(),
    };
    vec![
        (y0 - 10.0, "Channel order".to_string()),
        (y0 + 3.0 * row + 30.0, monitors),
        (
            y0 + 4.0 * row + 70.0,
            "Walk channel changes across monitors".to_string(),
        ),
        (
            y0 + 8.0 * row + 110.0,
            "Transition delay between monitors".to_string(),
        ),
        (y0 + 11.0 * row + 150.0, "Reception effects".to_string()),
    ]
}

/// Whether `action`'s option is the one currently chosen.
fn selected(settings: &Settings, action: Action) -> bool {
    match action {
        Action::Shuffle(s) => settings.shuffle == s,
        Action::Walk(w) => settings.walk == w,
        Action::Effects(e) => settings.effects == e,
        Action::Monitor(i) => settings.monitor_enabled(i),
        Action::RippleTenths(t) => (settings.ripple * 10.0).round() as u32 == t,
        Action::Save | Action::Cancel | Action::Support => false,
    }
}

struct Dialog {
    settings: Settings,
    widgets: Vec<Widget>,
    typesetter: Typesetter,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    cursor: PhysicalPosition<f64>,
    rgb: Vec<u8>,
    outcome: Option<Outcome>,
    /// Why the last Save failed, shown above the buttons until it works.
    save_error: Option<String>,
    /// Monitors connected, and the main one's place among them, left to
    /// right as the saver counts them (known once the window exists).
    connected: usize,
    main_monitor: Option<usize>,
    opened: std::time::Instant,
    /// Development aids: close after, and save a PNG of the dialog after.
    exit_after: Option<std::time::Duration>,
    snapshot_after: Option<std::time::Duration>,
    snapshot_taken: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Saved,
    Cancelled,
}

impl Dialog {
    fn apply(&mut self, action: Action, event_loop: &ActiveEventLoop) {
        match action {
            Action::Shuffle(s) => self.settings.shuffle = s,
            Action::Walk(w) => self.settings.walk = w,
            Action::Effects(e) => self.settings.effects = e,
            // Any box can be ticked or unticked in any order: refusing to
            // untick the last ticked one silently stopped users from going
            // from "1 only" to "2 only" (they had to tick 2 first, and
            // nothing said so).  Save checks the result instead.
            Action::Monitor(i) => {
                if let Some(slot) = self.settings.monitors.get_mut(i) {
                    *slot = !*slot;
                }
                self.save_error = None;
            }
            Action::Save
                if !self
                    .settings
                    .monitors
                    .iter()
                    .take(self.connected.max(1))
                    .any(|&m| m) =>
            {
                info!(
                    connected = self.connected,
                    "no connected monitor ticked; not saving"
                );
                self.save_error = Some("tick at least one connected monitor".to_string());
            }
            Action::RippleTenths(t) => self.settings.ripple = t as f32 / 10.0,
            Action::Save => match self.settings.save() {
                Ok(()) => {
                    self.outcome = Some(Outcome::Saved);
                    event_loop.exit();
                }
                Err(e) => {
                    // Stay open: closing would look like success while
                    // nothing was written.
                    error!(error = %e, "could not save settings");
                    // The reason only: the path is shown right below.
                    let reason = std::error::Error::source(&e)
                        .map_or_else(|| e.to_string(), ToString::to_string);
                    self.save_error = Some(reason);
                }
            },
            Action::Cancel => {
                self.outcome = Some(Outcome::Cancelled);
                event_loop.exit();
            }
            Action::Support => {
                let opened = present::open_url(PATREON_URL);
                info!(url = PATREON_URL, opened, "support link");
            }
        }
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn scale(&self) -> f32 {
        self.window
            .as_ref()
            .map_or(1.0, |w| w.scale_factor() as f32)
    }

    fn paint(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let s = window.scale_factor() as f32;
        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        let (pw, ph) = (size.width as usize, size.height as usize);
        self.rgb.clear();
        self.rgb.resize(pw * ph * 3, 0);
        let mut rgb = std::mem::take(&mut self.rgb);
        {
            let mut canvas = Canvas::square(&mut rgb, pw, ph);
            overlay::fill_rect_on(&mut canvas, 0, pw, 0, ph, BACKGROUND, 1.0);
            let t = &mut self.typesetter;
            let px = |v: f32| v * s;
            t.draw_on(
                &mut canvas,
                Face::Condensed,
                px(26.0),
                "NOSIGNAL SETTINGS",
                px(36.0),
                px(44.0),
                TEXT,
                1.0,
                0.0..pw as f32,
            );
            let version = format!("V{}", env!("CARGO_PKG_VERSION"));
            let vw = t.width_for(1.0, Face::Condensed, px(16.0), &version);
            t.draw_on(
                &mut canvas,
                Face::Condensed,
                px(16.0),
                &version,
                px(WIDTH - 36.0) - vw,
                px(44.0),
                DIM,
                1.0,
                0.0..pw as f32,
            );
            for (y, text) in headings(self.main_monitor) {
                t.draw_on(
                    &mut canvas,
                    Face::Condensed,
                    px(15.0),
                    &text.to_ascii_uppercase(),
                    px(36.0),
                    px(y),
                    ACCENT,
                    1.0,
                    0.0..pw as f32,
                );
            }
            for wdg in &self.widgets {
                let on = selected(&self.settings, wdg.action);
                let (x, y) = (px(wdg.x), px(wdg.y));
                match wdg.kind {
                    Kind::Radio => {
                        let (cx, cy, r) = (x + px(9.0), y + px(wdg.h / 2.0), px(7.0));
                        overlay::ring_on(&mut canvas, cx, cy, r, r - px(1.5), DIM, 1.0);
                        if on {
                            overlay::fill_dot_on(&mut canvas, cx, cy, r - px(3.0), ACCENT);
                        }
                        t.draw_on(
                            &mut canvas,
                            Face::Condensed,
                            px(17.0),
                            &wdg.label.to_ascii_uppercase(),
                            x + px(28.0),
                            cy + px(6.0),
                            TEXT,
                            1.0,
                            0.0..pw as f32,
                        );
                    }
                    Kind::Check => {
                        let (bx, by, bs) = (x, y + px(wdg.h / 2.0 - 8.0), px(16.0));
                        overlay::fill_rect_on(
                            &mut canvas,
                            bx as usize,
                            (bx + bs) as usize,
                            by as usize,
                            (by + bs) as usize,
                            DIM,
                            1.0,
                        );
                        overlay::fill_rect_on(
                            &mut canvas,
                            (bx + px(1.5)) as usize,
                            (bx + bs - px(1.5)) as usize,
                            (by + px(1.5)) as usize,
                            (by + bs - px(1.5)) as usize,
                            PANEL,
                            1.0,
                        );
                        if on {
                            overlay::fill_rect_on(
                                &mut canvas,
                                (bx + px(4.0)) as usize,
                                (bx + bs - px(4.0)) as usize,
                                (by + px(4.0)) as usize,
                                (by + bs - px(4.0)) as usize,
                                ACCENT,
                                1.0,
                            );
                        }
                        t.draw_on(
                            &mut canvas,
                            Face::Condensed,
                            px(17.0),
                            &wdg.label.to_ascii_uppercase(),
                            x + px(26.0),
                            by + px(14.0),
                            TEXT,
                            1.0,
                            0.0..pw as f32,
                        );
                    }
                    Kind::Link => {
                        let label = wdg.label.to_ascii_uppercase();
                        let baseline = y + px(18.0);
                        t.draw_on(
                            &mut canvas,
                            Face::Condensed,
                            px(15.0),
                            &label,
                            x,
                            baseline,
                            LINK,
                            1.0,
                            0.0..pw as f32,
                        );
                        let lw = t.width_for(1.0, Face::Condensed, px(15.0), &label);
                        overlay::fill_rect_on(
                            &mut canvas,
                            x as usize,
                            (x + lw) as usize,
                            (baseline + px(2.0)) as usize,
                            (baseline + px(3.0)) as usize,
                            LINK,
                            0.8,
                        );
                    }
                    Kind::Button => {
                        let color = if wdg.action == Action::Save {
                            ACCENT
                        } else {
                            BUTTON
                        };
                        overlay::fill_rect_on(
                            &mut canvas,
                            x as usize,
                            px(wdg.x + wdg.w) as usize,
                            y as usize,
                            px(wdg.y + wdg.h) as usize,
                            color,
                            1.0,
                        );
                        let label = wdg.label.to_ascii_uppercase();
                        let lw = t.width_for(1.0, Face::Condensed, px(18.0), &label);
                        t.draw_on(
                            &mut canvas,
                            Face::Condensed,
                            px(18.0),
                            &label,
                            x + (px(wdg.w) - lw) / 2.0,
                            y + px(24.0),
                            TEXT,
                            1.0,
                            0.0..pw as f32,
                        );
                    }
                }
            }
            if let Some(err) = &self.save_error {
                t.draw_on(
                    &mut canvas,
                    Face::Condensed,
                    px(14.0),
                    &format!("COULD NOT SAVE: {}", err.to_ascii_uppercase()),
                    px(36.0),
                    px(HEIGHT - 70.0),
                    ERROR,
                    1.0,
                    0.0..px(WIDTH - 36.0),
                );
            }
            let path = Settings::path()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            t.draw_on(
                &mut canvas,
                Face::Condensed,
                px(11.0),
                &path,
                px(36.0),
                px(HEIGHT - 14.0),
                DIM,
                1.0,
                0.0..pw as f32,
            );
        }
        self.rgb = rgb;
        if let Some(after) = self.snapshot_after
            && !self.snapshot_taken
            && self.opened.elapsed() >= after
        {
            self.snapshot_taken = true;
            match image::save_buffer(
                "nosignal-settings.png",
                &self.rgb,
                pw as u32,
                ph as u32,
                image::ColorType::Rgb8,
            ) {
                Ok(()) => info!(path = "nosignal-settings.png", "saved dialog snapshot"),
                Err(e) => error!(error = %e, "could not save dialog snapshot"),
            }
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        for (dst, p) in buffer.iter_mut().zip(self.rgb.as_chunks::<3>().0) {
            *dst = (u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]);
        }
        window.pre_present_notify();
        let _ = buffer.present();
    }
}

impl ApplicationHandler for Dialog {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        // The monitors as the saver counts them: left to right.
        let mut monitors: Vec<_> = event_loop.available_monitors().collect();
        monitors.sort_by_key(|m| (m.position().x, m.position().y));
        if !monitors.is_empty() {
            self.connected = monitors.len();
            self.main_monitor = event_loop
                .primary_monitor()
                .and_then(|p| monitors.iter().position(|m| *m == p));
        }
        info!(connected = self.connected, main = ?self.main_monitor.map(|i| i + 1), "monitors");
        let attrs = Window::default_attributes()
            .with_title("NoSignal settings")
            .with_inner_size(LogicalSize::new(WIDTH, HEIGHT))
            .with_resizable(false);
        match event_loop.create_window(attrs) {
            Ok(window) => {
                let window = Arc::new(window);
                let context = softbuffer::Context::new(Arc::clone(&window));
                let surface =
                    context.and_then(|c| softbuffer::Surface::new(&c, Arc::clone(&window)));
                match surface {
                    Ok(surface) => {
                        window.focus_window();
                        self.surface = Some(surface);
                        self.window = Some(window);
                    }
                    Err(e) => {
                        error!(error = %e, "could not create the dialog surface");
                        event_loop.exit();
                    }
                }
            }
            Err(e) => {
                error!(error = %e, "could not create the dialog window");
                event_loop.exit();
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // Development aid: `NOSIGNAL_DIALOG_PRESS_SAVE=1` presses Save once,
        // half a second in, so the save paths can be checked without a click.
        if std::env::var_os("NOSIGNAL_DIALOG_PRESS_SAVE").is_some()
            && self.outcome.is_none()
            && self.save_error.is_none()
            && self.opened.elapsed() >= std::time::Duration::from_millis(500)
        {
            self.apply(Action::Save, event_loop);
        }
        if let Some(after) = self.exit_after
            && self.opened.elapsed() >= after
        {
            event_loop.exit();
        }
        if self.snapshot_after.is_some()
            && !self.snapshot_taken
            && let Some(w) = &self.window
        {
            w.request_redraw();
        }
        if self.exit_after.is_some() {
            event_loop.set_control_flow(ControlFlow::WaitUntil(
                std::time::Instant::now() + std::time::Duration::from_millis(100),
            ));
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => self.paint(),
            WindowEvent::CloseRequested => {
                self.outcome = Some(Outcome::Cancelled);
                event_loop.exit();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = position;
                let s = f64::from(self.scale());
                let (lx, ly) = ((position.x / s) as f32, (position.y / s) as f32);
                let over_link = self
                    .widgets
                    .iter()
                    .any(|w| w.kind == Kind::Link && w.contains(lx, ly));
                if let Some(w) = &self.window {
                    w.set_cursor(if over_link {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    });
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let s = f64::from(self.scale());
                let (lx, ly) = ((self.cursor.x / s) as f32, (self.cursor.y / s) as f32);
                let hit = self
                    .widgets
                    .iter()
                    .find(|w| w.contains(lx, ly))
                    .map(|w| w.action);
                if let Some(action) = hit {
                    self.apply(action, event_loop);
                }
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => match logical_key {
                Key::Named(NamedKey::Escape) => self.apply(Action::Cancel, event_loop),
                Key::Named(NamedKey::Enter) => self.apply(Action::Save, event_loop),
                _ => {}
            },
            _ => {}
        }
    }
}

/// Open the dialog with `settings`; returns the settings in effect after
/// it closes (saved, or the originals on cancel).
pub fn run(
    settings: Settings,
    exit_after: Option<std::time::Duration>,
    snapshot_after: Option<std::time::Duration>,
) -> Result<Settings> {
    let event_loop = EventLoop::new().context("creating the dialog event loop")?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let original = settings.clone();
    let mut dialog = Dialog {
        settings,
        widgets: layout(),
        typesetter: Typesetter::new(),
        window: None,
        surface: None,
        cursor: PhysicalPosition::new(0.0, 0.0),
        rgb: Vec::new(),
        outcome: None,
        save_error: None,
        connected: MAX_MONITORS,
        main_monitor: None,
        opened: std::time::Instant::now(),
        exit_after,
        snapshot_after,
        snapshot_taken: false,
    };
    event_loop
        .run_app(&mut dialog)
        .context("running the dialog")?;
    match dialog.outcome {
        Some(Outcome::Saved) => {
            info!("settings saved");
            Ok(dialog.settings)
        }
        _ => Ok(original),
    }
}
