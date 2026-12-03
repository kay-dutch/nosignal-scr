# NoSignal: development notes

For people building NoSignal, changing it, or curious how it works. Using
it needs none of this: see the [README](../README.md).

## The simulation

It does not apply a "CRT filter" to a picture. It simulates the television:
stations broadcast a composite NTSC signal, reception adds snow, ghosting and
drift, and the set locks its oscillators onto the sync pulses, decodes the
colour subcarrier and paints the phosphor with bloom, overscan and the
compression at the right edge where the sweep runs out. Push it hard and it
fails like a real set: it rolls, tears, loses colour and warms up from a thin
bright line.

This is a derivative work inspired by analogtv, originally created by
Trevor Blackwell for xscreensaver.

## What it shows, in detail

The set switches on the way a CRT does: a short bright line snapping open to
a white screen, a bounce, and the picture showing through as the tube warms
up.

Every picture is a channel on the dial, in a random order each start, with a
channel of nothing but static first and SMPTE colour bars (this machine's name
and a clock) somewhere in between. Pictures from the same series never follow
one another. It goes round the dial, 20 seconds per channel on the first pass,
one second longer each time it wraps, up to ten minutes per channel
(`--dwell`, `--dwell-step`, `--dwell-max`); the static channel is always a
short three seconds. Each time a channel is tuned it
gets a reception effect: clean, snowy, weak, ghosted, an echo (a drifting
double of the picture), or scrambled. Some channels come with a news
overlay: a LIVE badge, a station logo with the time, and a ticker strip of
headlines along the bottom, drawn into the signal with a real typeface. The
Use Linux posters always carry it, black-and-white test cards never do
(any picture with no colour to speak of counts), and the other cards get it
a quarter of the time. The logo carries the channel's place on the dial:
N51 NEWS on the first picture after the static, N52 on the next, and so on
(`--news PERCENT` sets how often for the other cards, `--news-logo` changes
the logo, with `{channel}` for the number,
`--news-file FILE` replaces the headlines with your own, one per line). Retuning works the way a tired tuner
does: the picture loses vertical hold and rolls, the noise burst hits, and the
new channel rolls in and locks.

With more than one monitor, every monitor is its own set. They switch on one
after another and channel changes ripple across the screens. `--independent`
lets each set go round the dial on its own instead.

## Settings and options

`nosignal --configure` opens a small settings window (the Windows screensaver
control panel's Settings button opens the same one; on macOS the Options
button in System Settings opens a native sheet with the same choices). The
choices are saved to `settings.toml` in the platform's config folder
(`~/Library/Application Support/NoSignal` on macOS, `%APPDATA%\NoSignal` on
Windows) and every later run uses them:

- Channel order: shuffle once per launch, reshuffle every full cycle (the
  default), or completely random.
- Monitors 1 to 4, left to right: untick one to keep using it. The app
  puts no window there, so on Windows the desktop stays visible and the
  mouse works on it without ending the saver. In the macOS screen saver the
  system covers every screen, so an unticked one stays black. One always
  stays on: the dialogs will not untick the last one, a settings file with
  every monitor off is read as monitor 1 on, and when none of the monitors
  actually connected is ticked (monitor 1 off on a single screen, say) the
  first one runs anyway.
- Walk: whether a change travels left to right (the default), right to
  left, or a random direction each time; and the delay between monitors
  (0.5 s by default, 1 or 3 s).
- Effects: a fresh roll every tune, stuck to each channel, or the same on all
  monitors at once (the default).

On macOS the screen saver keeps its own copy of `settings.toml` in its
sandbox container
(`~/Library/Containers/com.apple.ScreenSaver.Engine.legacyScreenSaver/Data/Library/Application Support/NoSignal`),
which the Options sheet edits; `--configure` edits the app's copy.

The same options exist as flags (`--shuffle`, `--walk`, `--effects`,
`--monitors on,off,on,on`, `--ripple SECS`) for one run, or for good with
`--save`, which writes them and exits.

It ends on any key, click, wheel, touch or mouse movement, with three
exceptions. The first second after its windows appear does not count. A
modifier key pressed on its own (Alt, AltGr, Ctrl, Shift, Windows,
Command, Fn) does not count either: keyboard utilities that hook one can
report it as pressed with nobody at the keyboard. And the mouse has to
travel about 30 points, so a nudged desk or a resting finger on a touchpad
does not end it.

Something wrong? Every run logs what it saw and which input ended it, to
standard error and to `nosignal.log` beside the settings file
(`NOSIGNAL_LOG=debug` for more). The macOS screen saver runs sandboxed and
writes
`~/Library/Containers/com.apple.ScreenSaver.Engine.legacyScreenSaver/Data/Library/Logs/NoSignal/saver.log`.

## Build

Needs a recent stable Rust toolchain (edition 2024; 1.88 or newer).

```sh
cargo build --release
./target/release/nosignal --window          # one window
./target/release/nosignal --test 3          # three windows, one per simulated monitor
./target/release/nosignal --saver           # full screen on every monitor, exits on input
./target/release/nosignal --dump out.png    # render to a file, no window needed
./target/release/nosignal --help            # all the knobs
```

Status and errors go to stderr as structured log lines; `NOSIGNAL_LOG=debug`
(or any `tracing` filter such as `nosignal_core=trace`) raises the level.

In a window: Space or the arrow keys change channel, `s` saves a snapshot of
every window to `nosignal-<n>.png`, Esc quits. `--snapshot-after SECS` saves
them unattended, which is how the multi-monitor choreography gets checked on
a one-monitor machine.

`scripts/make-demo.sh demo.mp4 300` records a real run (switch-on, static,
the dial with its transitions) as a Full HD 30 fps MP4 on macOS, with the
hostname replaced by NOSIGNAL. Under the hood `--record` streams raw frames
and `scripts/bgra2mp4.swift` encodes them with AVFoundation; `--ident TEXT`
sets what the colour bars call this machine.

`--dump` renders without a display and prints the dial; add `--retune-at
SECS` to capture the retune transition, `--channel N` to pick where to start
`--effect NAME` to force a reception effect and `--with-news` to force the
ticker on. An example renders a single
picture or colour bars at a chosen moment of the warm-up:

```sh
cargo run --release -p nosignal-core --example render -- out.png assets/testcards/ptv-01.png 960 720 30 0.5
```

### macOS screen saver

```sh
scripts/build-mac-saver.sh install
```

builds `dist/NoSignal.saver` and copies it to `~/Library/Screen Savers`. Then
pick NoSignal in System Settings > Screen Saver. The bundle is ad-hoc signed,
which is fine for your own Macs; distributing it needs a Developer ID and
notarization. `scripts/build-mac-saver.sh universal` builds for Apple Silicon
and Intel together.

To try the bundle without installing it, `scripts/saver-host.swift` loads it
into a window and saves what it drew:

```sh
swiftc -O scripts/saver-host.swift -o /tmp/saver-host
/tmp/saver-host dist/NoSignal.saver /tmp/saver.png 8
```

### Windows screensaver

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-windows-scr.ps1 -Install
```

builds `dist\NoSignal.scr` (a `.scr` is an `.exe` by another name) and installs
it. It understands the usual `/s`, `/p hwnd` and `/c` arguments. Options for
the installed saver go in the registry at `HKCU\Software\NoSignal\Args`, or you
can run `NoSignal.scr --saver ...` from a shortcut.

### Releases

GitHub Actions runs only for releases, to spare the Actions budget: bump
`version` in `Cargo.toml` (the workspace package), refresh `Cargo.lock`
(`cargo update -w`, or the `--locked` builds fail), commit, then

```sh
git tag v0.1.0 && git push origin v0.1.0
```

The `release` workflow checks the tag matches `Cargo.toml`, runs fmt,
clippy and the tests on Windows and macOS, builds the Windows installer
(`NoSignal-Setup-x.y.z.exe`, Inno Setup, per user, no administrator
rights; `installer/nosignal.iss`), a zip with the bare `NoSignal.scr`, and
a zip with the universal `NoSignal.saver`, writes `SHA256SUMS.txt` and
publishes the GitHub release. "Run workflow" by hand builds the same files
for a look without publishing.

## Pictures

The built-in pictures are whatever PNG and JPEG files are in
`assets/testcards` when you build: test cards (УЭИТ, PTV, EBU colour bars and others)
and a few billboards. Drop files in or out of that folder and rebuild to
change the set. A dark band along one edge is kept (the black bar that ends
a row of colour bars is part of the picture); only matched letterbox bars,
or a thin sliver from a sloppy crop, are trimmed. Pictures with a
broadcaster's clock burnt in get it repainted with the real date and time,
ticking every second: a picture named `tve-01`, the TVE card, does when
loaded with `--image-dir`. At run time your own pictures go in with
`--image-dir ~/Pictures/testcards`; PNG and JPEG are read, letterboxed onto the
4:3 raster, and black bars baked into the file are trimmed off. SVG is not
rendered; rasterize to PNG first (about 1024 pixels wide is plenty, the TV
only resolves about 600 samples across).

## How it is put together

```
crates/nosignal-core   the set (src/analogtv: signal -> sync -> YIQ -> phosphor),
                       stations, channel line-up, one set per monitor, threads
crates/nosignal        the app: windows, screensaver behaviour, Windows .scr
crates/nosignal-saver  macOS .saver bundle (ScreenSaverView in Rust via objc2)
```

The main thread only owns windows and copies finished frames to them. Each
monitor has a simulation thread running on a fixed timer at low priority, and
a director thread tells them when to retune. Rendering is plain CPU work into a
pixel buffer, so there is nothing here that depends on a GPU API staying
around.
