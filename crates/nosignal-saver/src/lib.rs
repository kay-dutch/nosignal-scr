//! NoSignal as a macOS screen saver: a `ScreenSaverView` subclass that
//! legacyScreenSaver loads from `NoSignal.saver`.
//!
//! macOS creates one view per screen in the same process.  All views share
//! one [`Engine`], so the channel changes ripple across monitors just as in
//! the stand-alone app.  Frames are rendered on the engine's threads; the
//! view only copies the latest one onto the screen from the host's
//! animation timer.

#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use nosignal_core::settings::MAX_MONITORS;
use nosignal_core::{Command, Config, EffectsMode, Engine, Frame, Settings, Shuffle, Walk};
use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyObject;
use objc2::{
    AnyThread, ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    sel,
};
use objc2_app_kit::{
    NSBackingStoreType, NSBitmapImageRep, NSButton, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSDeviceRGBColorSpace, NSFont, NSPanel, NSPopUpButton, NSScreen,
    NSTextAlignment, NSTextField, NSView, NSWindow, NSWindowOcclusionState, NSWindowStyleMask,
    NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSDistributedNotificationCenter, NSNotification, NSNumber, NSObject,
    NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSTimeInterval, NSURL,
};
use objc2_screen_saver::ScreenSaverView;

/// One engine shared by every view in the process, so that multi-monitor
/// choreography works.  Each view takes the monitor index of the screen it
/// is on, counted left to right.
struct Shared {
    engine: Arc<Engine>,
    next_index: usize,
    monitors: usize,
    /// Views currently attached; when it drops to zero the next activation
    /// starts a fresh engine instead of joining a stale one.
    live: usize,
}

static SHARED: Mutex<Option<Shared>> = Mutex::new(None);

/// The screens left to right, as the settings count them.
fn screens_left_to_right(mtm: MainThreadMarker) -> Vec<Retained<NSScreen>> {
    let mut screens: Vec<Retained<NSScreen>> = NSScreen::screens(mtm).iter().collect();
    screens.sort_by(|a, b| {
        let (fa, fb) = (a.frame(), b.frame());
        fa.origin
            .x
            .partial_cmp(&fb.origin.x)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                fa.origin
                    .y
                    .partial_cmp(&fb.origin.y)
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    screens
}

/// Which monitor (left to right) a view's window is on.
fn monitor_index(view: &NSView, mtm: MainThreadMarker) -> usize {
    let Some(screen) = view.window().and_then(|w| w.screen()) else {
        return 0;
    };
    let origin = screen.frame().origin;
    screens_left_to_right(mtm)
        .iter()
        .position(|s| s.frame().origin == origin)
        .unwrap_or(0)
}

/// Join the shared engine, or start one sized for all screens.  A preview
/// view (the little picture in System Settings) gets an engine of its own.
fn attach(is_preview: bool, monitor: usize, mtm: MainThreadMarker) -> Option<(Arc<Engine>, usize)> {
    let mut config = Config::default();
    let settings = Settings::load();
    tracing::info!(
        shuffle = ?settings.shuffle,
        walk = ?settings.walk,
        effects = ?settings.effects,
        monitors = ?settings.monitors,
        ripple = settings.ripple,
        "settings"
    );
    config.apply_settings(&settings);
    if is_preview {
        // The preview is one little set, whatever the monitor switches say.
        config.engine.enabled.clear();
    }
    config.engine.seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| d.as_nanos() as u64);
    let start = |monitors: usize| -> Option<Arc<Engine>> {
        let (stations, lineup) = config.prepare().ok()?;
        // The host's animation timer polls for frames; nothing to wake.
        Some(Arc::new(Engine::start(
            &config.engine,
            stations,
            lineup,
            monitors,
            |_| {},
        )))
    };
    if is_preview {
        return start(1).map(|e| (e, 0));
    }
    let mut guard = SHARED.lock().ok()?;
    let screens = NSScreen::screens(mtm).len().max(1);
    let fresh = !matches!(&*guard, Some(s) if s.live > 0 && s.next_index < s.monitors);
    if fresh {
        let engine = start(screens)?;
        *guard = Some(Shared {
            engine,
            next_index: 0,
            monitors: screens,
            live: 0,
        });
    }
    let shared = guard.as_mut()?;
    shared.next_index += 1;
    shared.live += 1;
    Some((Arc::clone(&shared.engine), monitor.min(screens - 1)))
}

struct State {
    engine: Arc<Engine>,
    index: usize,
    last: Option<Frame>,
    /// RGBA copy of the last frame for `NSBitmapImageRep`.
    rgba: Vec<u8>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(f) = self.last.take() {
            self.engine.recycle(self.index, f.buf);
        }
        if let Ok(mut guard) = SHARED.lock()
            && let Some(shared) = guard.as_mut()
            && Arc::ptr_eq(&shared.engine, &self.engine)
        {
            shared.live = shared.live.saturating_sub(1);
        }
    }
}

struct Ivars {
    state: RefCell<Option<State>>,
    /// Whether this screen runs the saver (otherwise it stays black).
    enabled: std::cell::Cell<bool>,
    is_preview: std::cell::Cell<bool>,
    /// Which monitor (left to right) this view shows; known only once the
    /// view is in a window.
    monitor: std::cell::Cell<usize>,
    /// Whether `monitor` and `enabled` have been worked out for the window
    /// the view is in now.
    placed: std::cell::Cell<bool>,
    /// Calls seen, for the log: what the host really drives differs by
    /// macOS version and by where the view is shown.
    ticks: std::cell::Cell<u64>,
    draws: std::cell::Cell<u64>,
    /// Set by `stopAnimation`, cleared by `startAnimation`: a view the host
    /// stopped must not start itself again from `drawRect:`.
    host_stopped: std::cell::Cell<bool>,
    /// Whether the animation was started by `drawRect:` (for System
    /// Settings' preview) rather than by the host.
    self_started: std::cell::Cell<bool>,
    /// The settings file's modification time when the engine started, and
    /// when it was last looked at (see `restart_if_settings_changed`).
    settings_stamp: std::cell::Cell<Option<std::time::SystemTime>>,
    settings_checked: std::cell::Cell<Option<std::time::Instant>>,
}

define_class!(
    // SAFETY:
    // - ScreenSaverView's subclassing requirement is to override
    //   initWithFrame:isPreview:, which we do.
    // - NoSignalView does not implement Drop (its ivars do the cleanup).
    #[unsafe(super(ScreenSaverView, NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "NoSignalView"]
    #[ivars = Ivars]
    struct NoSignalView;

    unsafe impl NSObjectProtocol for NoSignalView {}

    impl NoSignalView {
        #[unsafe(method_id(initWithFrame:isPreview:))]
        fn init_with_frame_is_preview(this: Allocated<Self>, frame: NSRect, is_preview: bool) -> Option<Retained<Self>> {
            let this = this.set_ivars(Ivars {
                state: RefCell::new(None),
                enabled: std::cell::Cell::new(true),
                is_preview: std::cell::Cell::new(is_preview),
                monitor: std::cell::Cell::new(0),
                placed: std::cell::Cell::new(false),
                ticks: std::cell::Cell::new(0),
                draws: std::cell::Cell::new(0),
                host_stopped: std::cell::Cell::new(false),
                self_started: std::cell::Cell::new(false),
                settings_stamp: std::cell::Cell::new(None),
                settings_checked: std::cell::Cell::new(None),
            });
            // SAFETY: calling the superclass's designated initializer.
            let this: Option<Retained<Self>> = unsafe { msg_send![super(this), initWithFrame: frame, isPreview: is_preview] };
            this.inspect(|this| {
                watch_lifecycle(MainThreadMarker::from(&**this));
                tracing::info!(
                    is_preview,
                    width = frame.size.width,
                    height = frame.size.height,
                    "saver view created"
                );
                // A preview with an area starts its engine now.  A full-screen
                // view is not in a window yet, so it cannot tell which monitor
                // it is on, and waits for one; a view with no area is a
                // "ghost" that System Settings makes just to ask for the
                // Options sheet (and may never destroy), and starts nothing.
                this.ensure_engine();
                // SAFETY: plain setter on a fully initialised view.
                unsafe { this.setAnimationTimeInterval(1.0 / 30.0 as NSTimeInterval) };
                this.send_size();
            })
        }

        #[unsafe(method(hasConfigureSheet))]
        fn has_configure_sheet(&self) -> bool {
            true
        }

        #[unsafe(method_id(configureSheet))]
        fn configure_sheet(&self) -> Option<Retained<NSWindow>> {
            let mtm = MainThreadMarker::from(self);
            // A fresh sheet on every click: a window kept from an earlier
            // click can come back frozen once the host has wedged (see
            // liquid-glass-screensaver's notes).  One Options sheet at a
            // time: an earlier one still up here saves and closes first, and
            // any other NoSignal host is told to do the same with its own.
            let stale = SHEET.with(|cell| {
                cell.borrow().as_ref().is_some_and(|old| old.save_if_open("a newer sheet here"))
            });
            announce_options();
            let sheet = SettingsSheet::new(Settings::load(), mtm);
            let window = sheet.window();
            // The controller lives here, not in a view: System Settings may
            // release the view that asked while the sheet is up, and the
            // sheet's controls hold their target weakly.  The previous one
            // goes now that nothing is shown by it.
            let previous = SHEET.with(|cell| cell.borrow_mut().replace(sheet));
            drop(previous);
            SERVED_OPTIONS.store(true, std::sync::atomic::Ordering::Relaxed);
            tracing::info!(stale, window = window.windowNumber(), "settings sheet requested");
            SHEET.with(|cell| {
                if let Some(sheet) = cell.borrow().as_ref() {
                    sheet.check_shown_later();
                }
            });
            Some(window)
        }

        #[unsafe(method(isOpaque))]
        fn is_opaque(&self) -> bool {
            true
        }

        #[unsafe(method(startAnimation))]
        fn start_animation(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), startAnimation] };
            self.ivars().host_stopped.set(false);
            self.ivars().self_started.set(false);
            let level = self.window().map(|w| w.level());
            let visible = self.window().map(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible));
            let on_screen = self.window().map(|w| w.isVisible());
            tracing::info!(in_window = self.window().is_some(), ?level, ?visible, ?on_screen, "startAnimation");
            self.ensure_engine();
            self.send_size();
        }

        #[unsafe(method(stopAnimation))]
        fn stop_animation(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), stopAnimation] };
            // Let the engine go (its threads stop once no view holds it); a
            // later startAnimation starts or joins one again.  The host does
            // not always destroy views it stops, so they must not keep
            // running.
            let had = self.ivars().state.borrow_mut().take().is_some();
            self.ivars().placed.set(false);
            self.ivars().host_stopped.set(true);
            tracing::info!(had_engine = had, "stopAnimation");
        }

        #[unsafe(method(removeFromSuperview))]
        fn remove_from_superview(&self) {
            // The host sometimes removes a view without ever stopping it.
            let had = self.ivars().state.borrow_mut().take().is_some();
            self.ivars().placed.set(false);
            tracing::info!(had_engine = had, "removeFromSuperview");
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), removeFromSuperview] };
        }

        #[unsafe(method(viewDidMoveToWindow))]
        fn view_did_move_to_window(&self) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), viewDidMoveToWindow] };
            // A new window may be on another screen.
            self.ivars().placed.set(false);
            self.ensure_engine();
            self.send_size();
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: objc2_foundation::NSSize) {
            // SAFETY: calling the superclass implementation.
            let _: () = unsafe { msg_send![super(self), setFrameSize: size] };
            self.ensure_engine();
            self.send_size();
        }

        #[unsafe(method(animateOneFrame))]
        fn animate_one_frame(&self) {
            let ticks = self.ivars().ticks.get() + 1;
            self.ivars().ticks.set(ticks);
            if ticks == 1 || ticks.is_multiple_of(300) {
                let visible = self.window().map(|w| w.occlusionState().contains(NSWindowOcclusionState::Visible));
                tracing::info!(ticks, ?visible, self_started = self.ivars().self_started.get(), "animateOneFrame");
            }
            // An animation started for System Settings' preview ends with
            // System Settings (checked every two seconds).
            if self.ivars().self_started.get() && ticks.is_multiple_of(60) && !system_settings_running() {
                tracing::info!("System Settings closed: stopping the preview's animation");
                // SAFETY: plain call on a fully initialised view, on the main
                // thread; no borrow of the view's state is held here.
                unsafe { self.stopAnimation() };
                return;
            }
            self.restart_if_settings_changed();
            self.ensure_engine();
            if self.take_newest_frame() {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let bounds = self.bounds();
            // The System Settings preview is often served by a host that only
            // draws the view once and never starts it (always so in a fresh
            // host process, after the last one quit on willstop), which left
            // the preview frozen on its first frame.  A view on screen that
            // the host has not stopped starts its own animation; ghosts (no
            // area) and stopped views stay still.  Drivey found this first.
            // SAFETY: plain query on a fully initialised view.
            let animating = unsafe { self.isAnimating() };
            // Only while System Settings is open: WallpaperAgent also keeps
            // a host with a view it only draws, ready for the next run, and
            // starting that one burned a third of a core unseen (2026-12-04).
            if !animating
                && !self.ivars().host_stopped.get()
                && bounds.size.width >= 1.0
                && bounds.size.height >= 1.0
                && self.window().is_some_and(|w| w.isVisible())
                && system_settings_running()
            {
                tracing::info!("drawn but never started: starting the animation for System Settings");
                // SAFETY: plain call on a fully initialised view, on the main
                // thread; no borrow of the view's state is held here.
                unsafe { self.startAnimation() };
                self.ivars().self_started.set(true);
            }
            // The host may draw on its own schedule without ever calling
            // animateOneFrame (the System Settings preview often does), so
            // start the engine and pick up the newest frame here too.
            self.restart_if_settings_changed();
            self.ensure_engine();
            self.take_newest_frame();
            let draws = self.ivars().draws.get() + 1;
            self.ivars().draws.set(draws);
            let has_frame = self.ivars().state.borrow().as_ref().is_some_and(|s| s.last.is_some());
            if draws == 1 || (has_frame && self.ivars().ticks.get() == 0 && draws.is_multiple_of(300)) {
                tracing::info!(draws, ticks = self.ivars().ticks.get(), has_frame, "drawRect");
            }
            if !has_frame {
                NSColor::blackColor().setFill();
                objc2_app_kit::NSRectFill(bounds);
                return;
            }
            // Our pixels are 0x00RRGGBB; NSBitmapImageRep wants RGB(A) bytes.
            let mut guard = self.ivars().state.borrow_mut();
            let Some(state) = guard.as_mut() else { return };
            let Some(frame) = state.last.as_ref() else { return };
            let (w, h) = (frame.width as usize, frame.height as usize);
            let rgba = &mut state.rgba;
            rgba.resize(w * h * 4, 0xff);
            for (dst, px) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(&frame.buf) {
                dst[0] = (px >> 16) as u8;
                dst[1] = (px >> 8) as u8;
                dst[2] = *px as u8;
            }
            let mut planes: [*mut u8; 5] = [rgba.as_mut_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()];
            // SAFETY: the plane points at `w * h * 4` initialised bytes that
            // stay alive (borrowed from `state`) for the whole draw, and the
            // geometry arguments describe exactly that buffer.
            let rep = unsafe {
                NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                    NSBitmapImageRep::alloc(),
                    planes.as_mut_ptr(),
                    w as isize,
                    h as isize,
                    8,
                    4,
                    true,
                    false,
                    NSDeviceRGBColorSpace,
                    (w * 4) as isize,
                    32,
                )
            };
            if let Some(rep) = rep {
                rep.drawInRect(bounds);
            }
        }
    }
);

/// Where the support link goes.
const PATREON_URL: &str = "https://patreon.com/k_dutch";

thread_local! {
    /// The latest settings sheet's controller, kept until the next Options
    /// click replaces it.  Only the main thread touches it.
    static SHEET: RefCell<Option<Retained<SettingsSheet>>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; Lifecycle does not
    // implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NoSignalLifecycle"]
    struct Lifecycle;

    unsafe impl NSObjectProtocol for Lifecycle {}

    impl Lifecycle {
        #[unsafe(method(screenSaverWillStop:))]
        fn screen_saver_will_stop(&self, _note: &NSNotification) {
            leave_host("com.apple.screensaver.willstop");
        }

        #[unsafe(method(systemWillSleep:))]
        fn system_will_sleep(&self, _note: &NSNotification) {
            leave_host("will sleep");
        }

        #[unsafe(method(optionsOpened:))]
        fn options_opened(&self, note: &NSNotification) {
            // Another host's sheet: ours, if it is still up, saves and goes.
            let from = note.object().and_then(|o| o.downcast::<NSString>().ok());
            if from.is_some_and(|pid| pid.to_string() == std::process::id().to_string()) {
                return;
            }
            SHEET.with(|cell| {
                if let Some(sheet) = cell.borrow().as_ref() {
                    sheet.save_if_open("a sheet in another host");
                }
            });
        }
    }
);

thread_local! {
    /// The process's one lifecycle observer, registered by the first view.
    static LIFECYCLE: std::cell::OnceCell<Retained<Lifecycle>> = const { std::cell::OnceCell::new() };
}

/// Quit the host process when the screen saver stops or the Mac goes to
/// sleep.  legacyScreenSaver does not reliably tear a saver down after a
/// run: views it stops are often never destroyed, and the process lingers
/// wedged, so Preview works once and nothing more (Aerial's
/// ScreenSaverMinimal and liquid-glass-screensaver both document it; this
/// is liquid-glass's fix).  The host is disposable: macOS starts a fresh
/// one for the next run, preview or Options.
///
/// Except a host that has served the Options sheet: System Settings keeps
/// its connection to that one, and when it went away under it ("Legacy
/// screen saver did terminate", ViewBridge error 17) Options showed
/// nothing again until System Settings and legacyScreenSaver were
/// restarted.  Drivey found it on 2026-12-04; this is its fix.
fn leave_host(why: &str) {
    if SERVED_OPTIONS.load(std::sync::atomic::Ordering::Relaxed) {
        tracing::info!(why, "staying: this host serves the Options sheet");
        return;
    }
    // While System Settings is open it may be connected to any host: the
    // one drawing its preview too, and when that one quit (2026-12-04,
    // 11:15) the next Options went to a fresh host and never showed.  The
    // window level cannot tell the hosts apart (a full-screen run draws
    // into a remote window at level -2147483625), so go only when System
    // Settings is not running: the real saver, started by idle time.
    if system_settings_running() {
        tracing::info!(
            why,
            "staying: System Settings is open and may use this host"
        );
        return;
    }
    tracing::info!(why, "leaving the screen saver host process");
    std::process::exit(0);
}

/// Whether this process has handed System Settings an Options sheet.
static SERVED_OPTIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether System Settings (still `com.apple.systempreferences`) is running.
fn system_settings_running() -> bool {
    objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(
        &NSString::from_str("com.apple.systempreferences"),
    )
    .count()
        > 0
}

/// The distributed notification a new Options sheet sends, with this
/// process's id as its object (sandboxed hosts may send a string, nothing
/// more), so that other NoSignal hosts save and close theirs.
const OPTIONS_OPENED: &str = "com.kay-dutch.nosignal.options-opened";

/// Tell the other NoSignal hosts that this one now shows the Options sheet.
fn announce_options() {
    let pid = NSString::from_str(&std::process::id().to_string());
    // SAFETY: a notification name and a string object, as the distributed
    // centre requires; no user info.
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .postNotificationName_object_userInfo_deliverImmediately(
                &NSString::from_str(OPTIONS_OPENED),
                Some(&pid),
                None,
                true,
            );
    }
}

/// Register the process-wide observer for the saver stopping, for sleep and
/// for other hosts' Options sheets (once; on the main thread).
fn watch_lifecycle(mtm: MainThreadMarker) {
    LIFECYCLE.with(|cell| {
        cell.get_or_init(|| {
            let this = Lifecycle::alloc(mtm).set_ivars(());
            // SAFETY: NSObject's plain init.
            let this: Retained<Lifecycle> = unsafe { msg_send![super(this), init] };
            // SAFETY: the observer is kept alive in `LIFECYCLE` for the life
            // of the process, and the selectors are methods of its class
            // taking one NSNotification.
            unsafe {
                NSDistributedNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &this,
                    sel!(screenSaverWillStop:),
                    Some(&NSString::from_str("com.apple.screensaver.willstop")),
                    None,
                );
                NSWorkspace::sharedWorkspace()
                    .notificationCenter()
                    .addObserver_selector_name_object(
                        &this,
                        sel!(systemWillSleep:),
                        Some(objc2_app_kit::NSWorkspaceWillSleepNotification),
                        None,
                    );
                NSDistributedNotificationCenter::defaultCenter().addObserver_selector_name_object(
                    &this,
                    sel!(optionsOpened:),
                    Some(&NSString::from_str(OPTIONS_OPENED)),
                    None,
                );
            }
            tracing::info!("watching for the saver stopping and for sleep");
            this
        });
    });
}

/// The controls of the settings sheet.
struct SheetIvars {
    window: Retained<NSWindow>,
    shuffle: Retained<NSPopUpButton>,
    walk: Retained<NSPopUpButton>,
    ripple: Retained<NSPopUpButton>,
    effects: Retained<NSPopUpButton>,
    monitors: Vec<Retained<NSButton>>,
    /// The panel the controls moved to when System Settings did not show
    /// the sheet (see `SettingsSheet::check_shown`).
    panel: RefCell<Option<Retained<NSPanel>>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; SettingsSheet does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "NoSignalSettingsSheet"]
    #[ivars = SheetIvars]
    struct SettingsSheet;

    unsafe impl NSObjectProtocol for SettingsSheet {}

    impl SettingsSheet {
        #[unsafe(method(save:))]
        fn save(&self, _sender: Option<&AnyObject>) {
            self.write_settings();
            self.close();
        }

        #[unsafe(method(cancel:))]
        fn cancel(&self, _sender: Option<&AnyObject>) {
            self.close();
        }

        #[unsafe(method(support:))]
        fn support(&self, _sender: Option<&AnyObject>) {
            if let Some(url) = NSURL::URLWithString(&NSString::from_str(PATREON_URL)) {
                let opened = NSWorkspace::sharedWorkspace().openURL(&url);
                tracing::info!(url = PATREON_URL, opened, "support link");
            }
        }

        /// A timed look at whether System Settings shows the sheet; `stage`
        /// is the delay as text.
        #[unsafe(method(checkShown:))]
        fn check_shown_selector(&self, stage: &NSString) {
            self.check_shown(&stage.to_string());
        }

        /// While the controls are in the panel: close it once System
        /// Settings has gone.
        #[unsafe(method(watchPanel:))]
        fn watch_panel(&self, _sender: Option<&AnyObject>) {
            if self.ivars().panel.borrow().is_none() {
                return;
            }
            if system_settings_running() {
                self.perform_later(sel!(watchPanel:), None, 0.5);
            } else {
                tracing::info!("System Settings closed: closing the Options panel");
                self.close();
            }
        }
    }
);

impl SettingsSheet {
    /// Save what the sheet shows.
    fn write_settings(&self) {
        let iv = self.ivars();
        let index = |popup: &NSPopUpButton| popup.indexOfSelectedItem().max(0) as usize;
        let mut settings = Settings {
            shuffle: Shuffle::from_index(index(&iv.shuffle)),
            walk: Walk::from_index(index(&iv.walk)),
            effects: EffectsMode::from_index(index(&iv.effects)),
            monitors: std::array::from_fn(|i| {
                iv.monitors
                    .get(i)
                    .is_none_or(|b| b.state() == NSControlStateValueOn)
            }),
            ..Settings::default()
        };
        settings.set_ripple_index(index(&iv.ripple));
        let settings = settings.normalized();
        if let Err(e) = settings.save() {
            tracing::error!(error = %e, "could not save settings");
        }
    }

    /// If this sheet (or its panel) is still up, save what it shows and
    /// close it, giving way to `newer`; returns whether it was up.
    fn save_if_open(&self, newer: &str) -> bool {
        let window = self.window();
        let in_panel = self.ivars().panel.borrow().is_some();
        if !in_panel && window.sheetParent().is_none() && !window.isVisible() {
            return false;
        }
        tracing::info!(newer, "an Options sheet still up saves and closes");
        self.write_settings();
        self.close();
        true
    }

    /// Build the sheet showing `settings`.
    fn new(settings: Settings, mtm: MainThreadMarker) -> Retained<Self> {
        let (w, h) = (440.0, 366.0);
        // SAFETY: a plain titled panel; the style and backing values are
        // ordinary constants.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)),
                NSWindowStyleMask::Titled,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // A window made from Rust must not release itself on close: the
        // `Retained` here owns it, and a second release would free it under
        // the host.
        // SAFETY: turning the flag off is what makes holding the window in a
        // `Retained` sound; it is set before anything can close the window.
        unsafe { window.setReleasedWhenClosed(false) };
        let content = window.contentView().expect("a window has a content view");
        let label = |text: &str, x: f64, y: f64, width: f64| {
            let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
            l.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(width, 20.0)));
            content.addSubview(&l);
        };
        let popup = |x: f64, y: f64, width: f64, items: &[&str], selected: isize| {
            let p = NSPopUpButton::initWithFrame_pullsDown(
                NSPopUpButton::alloc(mtm),
                NSRect::new(NSPoint::new(x, y), NSSize::new(width, 26.0)),
                false,
            );
            for item in items {
                p.addItemWithTitle(&NSString::from_str(item));
            }
            p.selectItemAtIndex(selected);
            content.addSubview(&p);
            p
        };

        // The title: the program and its version.
        let title = NSTextField::labelWithString(
            &NSString::from_str(&format!("NoSignal v{}", env!("CARGO_PKG_VERSION"))),
            mtm,
        );
        title.setFont(Some(&NSFont::boldSystemFontOfSize(14.0)));
        title.setAlignment(NSTextAlignment::Center);
        title.setFrame(NSRect::new(
            NSPoint::new(20.0, h - 34.0),
            NSSize::new(w - 40.0, 22.0),
        ));
        content.addSubview(&title);

        let mut y = h - 76.0;
        label("Channel order", 20.0, y + 3.0, 160.0);
        let shuffle = popup(
            180.0,
            y,
            240.0,
            &[
                "Shuffle once per launch",
                "Reshuffle every full cycle",
                "Completely random",
            ],
            settings.shuffle.index() as isize,
        );
        y -= 40.0;
        label("Monitors, left to right", 20.0, y + 3.0, 180.0);
        let mut monitors = Vec::new();
        for i in 0..MAX_MONITORS {
            // SAFETY: no target or action; the state is read back on save.
            let b = unsafe {
                NSButton::checkboxWithTitle_target_action(
                    &NSString::from_str(&format!("{}", i + 1)),
                    None,
                    None,
                    mtm,
                )
            };
            b.setFrame(NSRect::new(
                NSPoint::new(180.0 + i as f64 * 60.0, y),
                NSSize::new(56.0, 26.0),
            ));
            b.setState(if settings.monitor_enabled(i) {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
            content.addSubview(&b);
            monitors.push(b);
        }
        y -= 40.0;
        label("Walk across monitors", 20.0, y + 3.0, 160.0);
        let walk = popup(
            180.0,
            y,
            240.0,
            &[
                "Left to right",
                "Right to left",
                "Random direction each time",
                "Every screen on its own",
            ],
            settings.walk.index() as isize,
        );
        y -= 40.0;
        label("Transition delay", 20.0, y + 3.0, 160.0);
        let ripple = popup(
            180.0,
            y,
            240.0,
            &["Half a second", "One second", "Three seconds"],
            settings.ripple_index() as isize,
        );
        y -= 40.0;
        label("Reception effects", 20.0, y + 3.0, 160.0);
        let effects = popup(
            180.0,
            y,
            240.0,
            &[
                "Random on every tune",
                "Stick to the channel",
                "The same on all monitors",
            ],
            settings.effects.index() as isize,
        );

        let this = Self::alloc(mtm).set_ivars(SheetIvars {
            window,
            shuffle,
            walk,
            ripple,
            effects,
            monitors,
            panel: RefCell::new(None),
        });
        // SAFETY: NSObject's plain init.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };

        let button = |title: &str, x: f64, action: objc2::runtime::Sel| {
            // SAFETY: the target is `this`, kept alive in `SHEET` until the
            // next Options click, after this sheet has ended.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &NSString::from_str(title),
                    Some(&this),
                    Some(action),
                    mtm,
                )
            };
            b.setFrame(NSRect::new(NSPoint::new(x, 16.0), NSSize::new(96.0, 32.0)));
            content.addSubview(&b);
            b
        };
        let cancel = button("Cancel", w - 220.0, sel!(cancel:));
        let save = button("Save", w - 116.0, sel!(save:));
        save.setKeyEquivalent(&NSString::from_str("\r"));
        cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));

        // A small link at the bottom left, beside the buttons.
        // SAFETY: the target is `this`, kept alive like the buttons above.
        let link = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Support this project on Patreon"),
                Some(&this),
                Some(sel!(support:)),
                mtm,
            )
        };
        link.setBordered(false);
        link.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        link.setContentTintColor(Some(&NSColor::linkColor()));
        link.setAlignment(NSTextAlignment::Left);
        link.setFrame(NSRect::new(
            NSPoint::new(16.0, 21.0),
            NSSize::new(200.0, 22.0),
        ));
        content.addSubview(&link);
        this
    }

    fn window(&self) -> Retained<NSWindow> {
        self.ivars().window.clone()
    }

    /// Call `selector` on this sheet after `delay` seconds, in every run
    /// loop mode (the host may be in a modal one).
    fn perform_later(&self, selector: objc2::runtime::Sel, arg: Option<&AnyObject>, delay: f64) {
        let modes = NSArray::from_retained_slice(&[NSString::from_str("kCFRunLoopCommonModes")]);
        // SAFETY: `performSelector:withObject:afterDelay:inModes:` retains
        // the receiver and the argument until it fires; `selector` is a
        // method of this class taking one object.
        unsafe {
            let _: () = msg_send![
                self,
                performSelector: selector,
                withObject: arg,
                afterDelay: delay,
                inModes: &*modes
            ];
        }
    }

    /// Look at the sheet 0.1, 0.6 and 1.5 s after handing it over.
    fn check_shown_later(&self) {
        for stage in ["0.1", "0.6", "1.5"] {
            let delay: f64 = stage.parse().expect("a number");
            let arg = NSString::from_str(stage);
            self.perform_later(sel!(checkShown:), Some(&arg), delay);
        }
    }

    /// Whether System Settings shows the sheet; at 0.6 s, if it plainly
    /// does not, move the controls to a panel of our own.
    ///
    /// After the screen saver list in System Settings is closed and opened
    /// again, macOS 26 and 27 call `configureSheet` and begin the sheet in
    /// this process, but the sheet never reaches System Settings: ViewBridge
    /// holds it until the window it is attached to is joined to a view over
    /// there, which no longer happens.  The pending sheet also keeps the
    /// Options button dead until System Settings restarts.  Ending it frees
    /// the button; the panel keeps the settings reachable (ascii-reef 1.0.6
    /// and ReMystery do the same).  Shown means any of: the sheet's own
    /// window is on screen (a plain host, like the test harness); System
    /// Settings has an on-screen window of the sheet's size (how macOS 27
    /// shows it: 440x366 there, between 0.1 and 0.6 s after the click); the
    /// sheet reports itself visible (true by 0.6 s when shown, false while
    /// it hangs, 2026-12-04).
    fn check_shown(&self, stage: &str) {
        if self.ivars().panel.borrow().is_some() {
            return;
        }
        let window = self.window();
        let Some(parent) = window.sheetParent() else {
            tracing::info!(
                stage,
                visible = window.isVisible(),
                "sheet check: not attached (ended or never begun)"
            );
            return;
        };
        let size = window.frame().size;
        let windows = on_screen_windows();
        let me = std::process::id() as i64;
        let ours = windows
            .iter()
            .any(|w| w.number == window.windowNumber() as i64);
        let similar: Vec<String> = windows
            .iter()
            .filter(|w| {
                w.pid != me
                    && (w.width - size.width).abs() <= 40.0
                    && (w.height - size.height).abs() <= 60.0
            })
            .map(|w| {
                format!(
                    "{}[{}] {}x{} layer {}",
                    w.owner, w.pid, w.width, w.height, w.layer
                )
            })
            .collect();
        let occluded_visible = window
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible);
        tracing::info!(
            stage,
            ours_on_screen = ours,
            ?similar,
            visible = window.isVisible(),
            occluded_visible,
            parent = parent.windowNumber(),
            parent_on_screen = windows
                .iter()
                .any(|w| w.number == parent.windowNumber() as i64),
            "sheet check"
        );
        let forced = std::env::var_os("NOSIGNAL_SHEET_FORCE_PANEL").is_some();
        let shown = ours || !similar.is_empty() || occluded_visible;
        if stage == "0.6" && (forced || !shown) {
            self.move_to_panel(&parent, &windows);
        }
    }

    /// End the pending sheet and show its controls in a floating panel over
    /// System Settings.
    fn move_to_panel(&self, parent: &NSWindow, windows: &[WindowInfo]) {
        let mtm = MainThreadMarker::from(self);
        let window = self.window();
        parent.endSheet(&window);
        window.orderOut(None);
        let Some(content) = window.contentView() else {
            return;
        };
        window.setContentView(None);
        let size = content.frame().size;
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(NSPoint::new(0.0, 0.0), size),
            NSWindowStyleMask::Titled | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: as for the sheet: the `Retained` owns the panel.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setTitle(&NSString::from_str("NoSignal Options"));
        panel.setContentView(Some(&content));
        panel.setFloatingPanel(true);
        panel.setHidesOnDeactivate(false);
        // NSModalPanelWindowLevel: above System Settings' own windows.
        panel.setLevel(8);
        match system_settings_frame(windows, mtm) {
            Some(frame) => {
                let origin = NSPoint::new(
                    frame.origin.x + (frame.size.width - size.width) / 2.0,
                    frame.origin.y + (frame.size.height - size.height) / 2.0,
                );
                panel.setFrameOrigin(origin);
            }
            None => panel.center(),
        }
        panel.orderFrontRegardless();
        panel.makeKeyWindow();
        tracing::info!(
            panel = panel.windowNumber(),
            "System Settings did not show the sheet: ended it and opened the Options panel"
        );
        self.ivars().panel.replace(Some(panel));
        self.perform_later(sel!(watchPanel:), None, 0.5);
    }

    /// End the sheet the way the host began it, so its completion handler
    /// runs and System Settings can show the sheet again later.
    fn close(&self) {
        if let Some(panel) = self.ivars().panel.take() {
            panel.orderOut(None);
            tracing::info!("Options panel closed");
            return;
        }
        let window = self.ivars().window.clone();
        let parent = window.sheetParent();
        match &parent {
            Some(parent) => parent.endSheet(&window),
            None => window.orderOut(None),
        }
        tracing::info!(had_parent = parent.is_some(), "settings sheet closed");
    }
}

/// When the settings file was last written (`None` if there is none).
fn settings_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(Settings::path()?).ok()?.modified().ok()
}

/// One on-screen window, as the window server describes it.
#[derive(Debug)]
struct WindowInfo {
    number: i64,
    pid: i64,
    layer: i64,
    owner: String,
    /// Top-left origin, global coordinates of the window server.
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// Returns a CFArray of CFDictionary, owned by the caller.
    fn CGWindowListCopyWindowInfo(
        option: u32,
        relative_to: u32,
    ) -> *mut NSArray<NSDictionary<NSString, AnyObject>>;
}

/// The windows on screen now (window bounds and owners need no permission;
/// titles would, and are not asked for).
fn on_screen_windows() -> Vec<WindowInfo> {
    const ON_SCREEN_ONLY: u32 = 1;
    const EXCLUDE_DESKTOP: u32 = 16;
    // SAFETY: a "Copy" function: the array is ours to release, which
    // `Retained::from_raw` takes over; CFArray and NSArray are toll-free
    // bridged, as are the dictionaries, strings and numbers inside.
    let Some(list) = (unsafe {
        Retained::from_raw(CGWindowListCopyWindowInfo(
            ON_SCREEN_ONLY | EXCLUDE_DESKTOP,
            0,
        ))
    }) else {
        return Vec::new();
    };
    let number = |d: &NSDictionary<NSString, AnyObject>, key: &str| -> f64 {
        d.objectForKey(&NSString::from_str(key))
            .and_then(|o| o.downcast::<NSNumber>().ok())
            .map_or(0.0, |n| n.doubleValue())
    };
    list.iter()
        .map(|d| {
            let bounds = d
                .objectForKey(&NSString::from_str("kCGWindowBounds"))
                .and_then(|o| o.downcast::<NSDictionary>().ok());
            // SAFETY: the bounds dictionary maps the strings X, Y, Width and
            // Height to numbers.
            let bounds: Option<Retained<NSDictionary<NSString, AnyObject>>> =
                bounds.map(|b| unsafe { Retained::cast_unchecked(b) });
            let edge = |key: &str| bounds.as_ref().map_or(0.0, |b| number(b, key));
            WindowInfo {
                number: number(&d, "kCGWindowNumber") as i64,
                pid: number(&d, "kCGWindowOwnerPID") as i64,
                layer: number(&d, "kCGWindowLayer") as i64,
                owner: d
                    .objectForKey(&NSString::from_str("kCGWindowOwnerName"))
                    .and_then(|o| o.downcast::<NSString>().ok())
                    .map_or_else(String::new, |s| s.to_string()),
                x: edge("X"),
                y: edge("Y"),
                width: edge("Width"),
                height: edge("Height"),
            }
        })
        .collect()
}

/// System Settings' main window, in AppKit screen coordinates.
fn system_settings_frame(windows: &[WindowInfo], mtm: MainThreadMarker) -> Option<NSRect> {
    let pids: Vec<i64> =
        objc2_app_kit::NSRunningApplication::runningApplicationsWithBundleIdentifier(
            &NSString::from_str("com.apple.systempreferences"),
        )
        .iter()
        .map(|app| {
            // SAFETY: `processIdentifier` takes nothing and returns a pid_t.
            let pid: i32 = unsafe { msg_send![&*app, processIdentifier] };
            i64::from(pid)
        })
        .collect();
    let main = windows
        .iter()
        .filter(|w| w.layer == 0 && pids.contains(&w.pid))
        .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))?;
    // The window server counts down from the top of the first screen.
    let top = NSScreen::screens(mtm).iter().next()?.frame().size.height;
    Some(NSRect::new(
        NSPoint::new(main.x, top - main.y - main.height),
        NSSize::new(main.width, main.height),
    ))
}

/// `define_class!` creates the Objective-C class lazily, on first use from
/// Rust.  legacyScreenSaver looks the principal class up by name as soon as
/// the bundle loads, so register it from a static initializer.
unsafe extern "C" fn register_class() {
    init_logging();
    let _ = NoSignalView::class();
}

unsafe extern "C" {
    /// `src/oslog.c`: one line to the unified log, as public text.
    fn nosignal_os_log(message: *const std::ffi::c_char);
}

/// Log lines go to the unified log (Console.app, or `log show --predicate
/// 'subsystem == "com.kay-dutch.nosignal"'`) and to
/// `~/Library/Logs/NoSignal/saver.log`.  The screen-saver host discards
/// standard error and runs sandboxed, so the file lands in its container,
/// `~/Library/Containers/com.apple.ScreenSaver.Engine.legacyScreenSaver/Data/Library/Logs/NoSignal/`,
/// which macOS lets only the host read; the unified log is the one anyone
/// can read.
#[derive(Clone)]
struct Tee {
    file: Option<Arc<std::sync::Mutex<std::fs::File>>>,
}

impl Tee {
    fn open() -> Self {
        let file = std::env::var_os("HOME").and_then(|home| {
            let dir = std::path::Path::new(&home).join("Library/Logs/NoSignal");
            std::fs::create_dir_all(&dir).ok()?;
            let path = dir.join("saver.log");
            // Keep the log small: start over once it passes a megabyte.
            let too_big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20);
            std::fs::OpenOptions::new()
                .create(true)
                .append(!too_big)
                .truncate(too_big)
                .write(true)
                .open(path)
                .ok()
        });
        Self {
            file: file.map(|f| Arc::new(std::sync::Mutex::new(f))),
        }
    }
}

impl std::io::Write for Tee {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let line = String::from_utf8_lossy(buf);
        let line = line.trim_end();
        if !line.is_empty()
            && let Ok(c) = std::ffi::CString::new(line)
        {
            // SAFETY: a valid NUL-terminated string for the duration of the
            // call; the shim copies it into the log.
            unsafe { nosignal_os_log(c.as_ptr()) };
        }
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

/// Install the logger (see [`Tee`]).
fn init_logging() {
    let _ = tracing_subscriber::fmt()
        .with_writer(Tee::open())
        .with_target(false)
        .with_ansi(false)
        .without_time()
        .compact()
        .try_init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        "NoSignal.saver loaded"
    );
}

#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static REGISTER_CLASS: unsafe extern "C" fn() = register_class;

impl NoSignalView {
    /// Swap in the newest rendered frame, if one is waiting; returns
    /// whether there was one.
    fn take_newest_frame(&self) -> bool {
        let mut guard = self.ivars().state.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return false;
        };
        let Some(frame) = state.engine.take_frame(state.index) else {
            return false;
        };
        if state.last.is_none() {
            tracing::info!(
                width = frame.width,
                height = frame.height,
                "first frame for this view"
            );
        }
        if let Some(old) = state.last.replace(frame) {
            state.engine.recycle(state.index, old.buf);
        }
        true
    }

    /// Start again with the new settings once the settings file changes.
    ///
    /// Options is served by another process, so a running view (the
    /// little preview in System Settings above all) kept showing the old
    /// settings until the next run.  Each view looks at the file's
    /// modification time once a second; that also catches hand edits.
    fn restart_if_settings_changed(&self) {
        let iv = self.ivars();
        if iv.state.borrow().is_none() {
            return;
        }
        let now = std::time::Instant::now();
        if iv
            .settings_checked
            .get()
            .is_some_and(|t| now.duration_since(t) < std::time::Duration::from_secs(1))
        {
            return;
        }
        iv.settings_checked.set(Some(now));
        let stamp = settings_stamp();
        if stamp == iv.settings_stamp.get() {
            return;
        }
        tracing::info!("the settings changed: starting again with the new ones");
        iv.state.borrow_mut().take();
        // The monitor switches may have changed too.
        iv.placed.set(false);
        self.ensure_engine();
        self.send_size();
    }

    /// Start (or join) the engine once this view runs the saver and has an
    /// area to show it in.
    fn ensure_engine(&self) {
        let iv = self.ivars();
        let size = self.bounds().size;
        let preview = iv.is_preview.get();
        if iv.state.borrow().is_some() || size.width < 1.0 || size.height < 1.0 {
            return;
        }
        let mtm = MainThreadMarker::from(self);
        if !iv.placed.get() {
            // The full-screen views learn their monitor from their window;
            // before they are in one there is nothing to decide.
            if !preview && self.window().is_none() {
                return;
            }
            let monitor = if preview { 0 } else { monitor_index(self, mtm) };
            let screens = screens_left_to_right(mtm).len();
            let enabled = preview
                || Settings::load()
                    .monitors_for(screens.max(monitor + 1))
                    .get(monitor)
                    .copied()
                    .unwrap_or(true);
            iv.monitor.set(monitor);
            iv.enabled.set(enabled);
            iv.placed.set(true);
            tracing::info!(
                monitor = monitor + 1,
                screens,
                enabled,
                preview,
                "saver view placed"
            );
        }
        if !iv.enabled.get() {
            return;
        }
        iv.settings_stamp.set(settings_stamp());
        if let Some((engine, index)) = attach(preview, iv.monitor.get(), mtm) {
            tracing::info!(monitor = iv.monitor.get() + 1, index, "engine attached");
            *iv.state.borrow_mut() = Some(State {
                engine,
                index,
                last: None,
                rgba: Vec::new(),
            });
        }
    }

    /// Tell the engine how many device pixels this view covers.
    fn send_size(&self) {
        if !self.ivars().enabled.get() {
            return;
        }
        let guard = self.ivars().state.borrow();
        let Some(state) = guard.as_ref() else { return };
        let size = self.convertSizeToBacking(self.bounds().size);
        let (w, h) = (
            size.width.round().max(1.0) as u32,
            size.height.round().max(1.0) as u32,
        );
        state.engine.send(
            state.index,
            Command::Resize {
                width: w,
                height: h,
            },
        );
    }
}
