<h1 align="center">
  <img src="docs/banner.png" alt="NoSignal: an old analog TV, warming up on your screen, as a screen saver for macOS and Windows" width="820">
</h1>

**An old, broken television brought back to life as a screensaver. A realistic analog NTSC/CRT simulation for macOS and Windows, written in Rust.**

[![Licence][badge-licence]](./LICENSE)
[![Rust][badge-rust]](https://www.rust-lang.org/)
[![Release][badge-release]](../../releases)
[![Build][badge-ci]](../../actions/workflows/release.yml)
[![Platforms][badge-platforms]](../../releases)
[![Patreon](docs/patreon.svg)](https://patreon.com/k_dutch)

Your screen becomes an old TV set: it warms up, tunes through test cards
and posters, catches a bit of snow and ghosting, and rolls when it changes
channel. It is not a filter over pictures: the whole set is simulated, from
the broadcast signal to the glowing screen.

<img src="docs/test-card.jpg" alt="The PTV test card on an old set: a circle of colour bars, grey steps and fine lines over a grid, softened by the tube" width="820">

<sub>The PTV test card, as the old set shows it.</sub>

---
<img src="docs/three-screens.jpg" alt="Three screens during a channel change walking left to right: the left one already shows the PTV test card, the middle one is rolling, the right one still shows the Soviet card" width="820">

<sub>Multi-monitor animations: A channel change walking left to right.</sub>

---

## Install

**[⬇ Download the latest release](../../releases)**

**Windows:** run `NoSignal-Setup-x.x.x.exe`. It installs for you alone,
needs no administrator rights, and offers to make NoSignal your screen
saver. Windows will say *"unknown publisher"*: click **More info → Run
anyway** (small free tools without a paid signing certificate all get that
warning). No installer wanted? The zip holds `NoSignal.scr`: right-click it
and choose **Install**.

**macOS:** unzip `NoSignal.saver-x.x.x.zip` and double-click
`NoSignal.saver`; System Settings offers to install it. If macOS refuses it
as from an unidentified developer, run this once in Terminal and try again:

```
xattr -dr com.apple.quarantine ~/Downloads/NoSignal.saver
```

Then pick NoSignal under **System Settings → Wallpaper → Screen Saver**.

## What you'll see

- **Switching on:** a thin bright line opens into the picture, the way an
  old tube warms up.
- **Channels:** a moment of static, then test cards and posters in a new
  order every time; they stay a little longer every time round the dial.
- **Changing channel:** the picture loses hold, rolls, and the next
  channel rolls in.
- **Reception:** sometimes clear, sometimes snowy, faint, ghosted or
  scrambled.
- **News:** some channels carry a LIVE badge, a station logo with the time
  and a ticker of headlines.
- **Several monitors:** each screen is its own set, and channel changes
  walk across them one after another.



## Settings

Open them with **Options** on the Mac (System Settings → Wallpaper →
Screen Saver) or **Settings** in the Windows screen saver panel:

- **Channel order:** shuffled once, reshuffled each time round the dial
  (the default), or completely random.
- **Monitors:** untick a screen to keep using it while the saver runs
  (on Windows; on a Mac it stays black). One always stays on.
- **Walk across monitors:** left to right (the default), right to left, or
  random, with half a second, one second or three seconds between screens;
  or **every screen on its own**, each with its own channels and timing.
  Pick it with **Completely random** and every screen tunes to random
  channels of its own, never the one another screen is showing.
- **Reception effects:** a fresh one on every channel, one per channel, or
  the same on every screen at once (the default).

**Options that just work on macOS.** NoSignal automatically handles a macOS quirk that can prevent screen saver settings from opening, ensuring you can always access and change your options without restarting System Settings.

## Questions

**Will it slow my computer down?** No. It runs at low priority, so
anything you are doing comes first.

**It quits as soon as it starts.** Any key, click or mouse movement ends
it, like every screen saver. It ignores the first second, small bumps of
the mouse, and keys like Shift or Ctrl pressed on their own, because some
keyboard tools press those by themselves.

**Something went wrong. What should I send?** The log file:
`nosignal.log` in `%APPDATA%\NoSignal` on Windows; on the Mac, the output of

```
/usr/bin/log show --last 1h --predicate 'subsystem == "com.kay-dutch.nosignal"'
```

**Can I build it myself or change it?** Yes: see
[docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Credits

The television simulation grew out of analogtv by Trevor Blackwell, from
xscreensaver. The captions use the Bebas Neue typeface (SIL Open Font
License). NoSignal is MIT-licensed: see [LICENSE](LICENSE), and
[NOTICE](NOTICE) for the parts that come from others.

If the old set keeps you company, [support the project on Patreon](https://patreon.com/k_dutch).

[badge-licence]: https://img.shields.io/github/license/kay-dutch/nosignal-scr?style=for-the-badge&color=green&cacheSeconds=3600
[badge-rust]: https://img.shields.io/badge/Rust-%23000000.svg?style=for-the-badge&logo=rust&logoColor=white
[badge-release]: https://img.shields.io/github/v/release/kay-dutch/nosignal-scr?style=for-the-badge&color=green&label=release
[badge-ci]: https://img.shields.io/github/actions/workflow/status/kay-dutch/nosignal-scr/release.yml?style=for-the-badge&label=build
[badge-platforms]: https://img.shields.io/badge/macOS%20%7C%20Windows-screen%20saver-FF7846?style=for-the-badge
