# Islet

A Dynamic Island-style notch for Windows 10 (19041+) and 11. At rest it is a small black
capsule flush with the top edge of the screen. It morphs open for live activities and
closes again when idle.

The constraint everything else follows from: **it runs 24/7, so it must cost almost nothing.**
Native Rust + Win32/WinRT through the `windows` crate. No Electron, WebView, .NET, XAML or Qt.
One `.exe`, no runtime to install.

## Build

Requirements: Rust (stable, MSVC toolchain) and the Visual Studio Build Tools (C++ workload).

```powershell
cargo build --release          # target\release\islet.exe
cargo test                     # state machine, config parser, springs, shape rules
cargo clippy
```

> On machines with little free commit memory, the `windows` crate can make rustc run out
> of memory. `cargo build -j 1` fixes it. Dependency debug info is already disabled in
> `Cargo.toml` for the same reason.

Run it: `target\release\islet.exe`. A second launch with a flag controls the running copy:
`--toggle`, `--expand`, `--collapse`, `--quit`.

## Using it

| Action | Result |
|---|---|
| Hover the notch (~120 ms) | Opens. Closes 2.5 s after the pointer leaves. |
| Click | Pins it open. Click again, click elsewhere, or press the hotkey to close. |
| `Win+Alt+N` | Toggles pinned open. |
| Right-click notch or tray icon | Menu: Pause island, Quit. |
| Left-click tray icon | Toggles open (or resumes when paused). |

Settings live in `%APPDATA%\Islet\config.toml` and reload live. See `config.example.toml`.

## Measured resource use

Measured with `perf/measure.ps1` on the release build: Windows 11 26200, Intel Graphics +
RTX 5050 laptop, 1920×1200 at 125% scale, 60 Hz. "Private WS" is the private working set
(Task Manager's Memory column). CPU is % of one core over the sampling window.

### Phase 1: shell

| State | Private WS | Private bytes | CPU | Budget |
|---|---|---|---|---|
| Idle (collapsed), after 30 s | **4.8 MB** | 9.1 MB | **0.000%** | < 15 MB, 0% |
| Expanded (pinned) | **5.7 MB** | 10.7 MB | **0.000%** | < 30 MB |
| Morphing open/closed continuously | 5.6 MB | 9.8 MB | **0.70%** | < 3% |

Release exe: **438 KB** (budget 6 MB). Startup to visible notch: ~75–220 ms (budget 300 ms).
12 threads at idle, almost all owned by Windows components (DirectComposition, WARP, COM).

### Phase 2: music player (measured with a browser media session playing)

| State | Private WS | CPU | Budget |
|---|---|---|---|
| Collapsed capsule (art + dancing bars) | **8.2 MB** | **0.000%** | < 15 MB |
| Player open, live meter bars | **11.9 MB** | 0.73% | < 30 MB |
| Morphing open/closed continuously | 12.8 MB | 2.25% (before the redraw-on-open fix) | < 3% |

Release exe: 531 KB.

## How it stays cheap

- **Idle is blocked in `MsgWaitForMultipleObjectsEx`.** No timers fire at rest. The frame
  timer (a high-resolution waitable timer) runs only while a morph is in flight and is
  cancelled the frame it settles. The clock timer exists only while the notch is open.
- **The morph doesn't rasterize.** The notch is a DirectComposition visual tree. The body is
  two clipped black fills plus two antialiased corner discs and two concave "ear" pieces, all
  pixel-snapped and overlapping by 1 px so there are no seams. A frame sets a few composition
  properties and commits; DWM draws on the GPU. Corner discs are cached per radius (a few KB
  each), so after the first morph no frame draws anything. View content sits on layers that
  are drawn once and faded by changing layer opacity.
- **Software rasterizer for the few pixels we draw.** Creating a hardware D3D11 device loads
  the GPU vendor's user-mode driver. On the test machine that is Intel's driver and shader
  compiler: **28.7 MB** private working set and 26 threads at idle. WARP (Windows' built-in
  D3D11 software rasterizer) gets **4.8 MB** for the same result, because we only rasterize a
  few small surfaces when content changes. Composition is still GPU-accelerated by DWM. Set
  `ISLET_DEVICE=hardware` to compare.
- **Fonts read in place.** DM Sans and DM Mono are embedded in the exe and registered through
  DirectWrite's in-memory loader with an owner object, so DirectWrite reads them straight
  from the exe image instead of copying them to the heap.
- **Release profile:** `opt-level = "z"`, fat LTO, one codegen unit, `panic = "abort"`, stripped.

### Deviation from the original spec

The spec asks for the notch to be drawn as a single Direct2D path every frame. That was the
first implementation. Re-filling the path each frame cost **10.4% of a core** while animating
on WARP, against a 3% budget. The composition-piece approach above looks identical, uses
Direct2D only for the ears, corners and content, and costs **0.7%**. Shape rules (ear radius,
bottom radius as a function of height) live in `src/render/shape.rs` either way.

## Music player

- Source: Windows media sessions (SMTC): Spotify, browsers, Apple Music, VLC, anything that
  shows up in Windows' own media flyout. Fully event-driven: a worker thread sleeps on a
  channel and wakes only when a session raises an event or you press a control.
- Collapsed: album art on the left of the capsule, three bars on the right while playing.
  The bars are looped by a DWM keyframe animation, so they cost no CPU in Islet.
- Open: art, title (scrolls when too long, with soft edges; the scroll is also a DWM
  animation), artist, live level bars from the output meter (30 Hz, only while open and
  playing), seek bar with elapsed/total time (click or drag to seek), previous / play-pause /
  next, and an output switcher.
- Scroll the wheel over the open player to change system volume.
- Several apps playing: a `1/2` chip on the left cycles between them.
- Apps that don't report a timeline get no seek row, rather than a fake one.
- **Favorite button:** the spec asks for one only when the source exposes a rating/like
  capability. Windows' media session API exposes no rating capability for any app, so the slot
  stays empty.
- **Output switching** uses `IPolicyConfig`, the undocumented COM interface Windows' own
  sound settings use. It has been stable since Windows 7 and is the only way an app can change
  the default output device.

## Tray (tempstore)

A short-lived holding area. Drag anything onto the notch, leave it, drag it out later.

- **Drop:** files and folders, virtual files (browser downloads, archive entries, mail
  attachments), images and text. As soon as a drag reaches the notch it opens into a
  "Drop to hold" target.
- **Storage:** files and folders are held by reference. If they move or get deleted, the chip
  shows "Missing" and can't be dragged out. Virtual files are written to
  `%LOCALAPPDATA%\Islet\tray\` and deleted when the item goes. Text and images stay in memory
  (32 MB total; the oldest are evicted, and the footer says when something is refused).
- **Expiry:** 5 minutes by default (`[tray] ttl_minutes`, 1-30, or 0 to keep until cleared).
  Each chip has a thin countdown ring that turns orange in its last quarter. Pin an item to
  keep it. A single one-shot timer handles expiry, and only while items exist.
- **Using items:** drag chips out to Explorer, browsers, chat apps or editors (copy by default;
  hold Shift to move). Ctrl-click or Shift-click selects several to drag together. Click a text
  or image chip to copy it back to the clipboard; double-click opens; right-click offers Open,
  Reveal in Explorer, Copy, Copy path, Pin and Remove.
- **Hold clipboard** grabs whatever is on the clipboard (files, image or text).
- Nothing is kept across restarts. The tray folder is wiped on start and exit.
- When music is also active, a tab header (Music / Tray) appears at the top of the open notch.

Command-line controls for the running copy also include `--tray` (open on the tray) and
`--hold-clipboard`.

## Quick Share (receive)

Android and Samsung phones can send files, links and text to this PC from their share sheet.

- **How it appears:** while Islet runs, this PC is advertised on the local network as a
  Quick Share target ("Everyone" visibility), under the Windows computer name.
- **Every transfer asks first.** An Accept / Decline pill shows the sender, what they want to
  send and a four-digit code that must match the one on the phone. Nothing is written to disk
  before you accept. `[share] auto_accept = true` skips the prompt; leave it off on networks
  you don't control.
- **Where files go:** your Downloads folder (`[share] save_dir` to change), named safely
  (path tricks and reserved Windows names are stripped, clashes become `name (1).ext`) and
  marked as downloaded from the Internet. A cancelled or failed transfer deletes its partial file.
- **Progress** shows on the pill with a Cancel button; text and links get Copy (and Open for
  web links) buttons.
- **Speed:** a direct TCP connection over the shared Wi-Fi/Ethernet, AES-256-CBC through
  Windows CNG. Loopback measures about 200 MB/s including the simulated sender's own
  encryption, so the network is the limit.
- **Limits:** phone and PC must be on the same network, and the network must pass multicast
  (guest and some campus Wi-Fi block it). Receive only, Android only: AirDrop needs Apple's
  AWDL radio mode, which Windows Wi-Fi drivers don't expose. Sending, Bluetooth/Wi-Fi Direct
  links without a shared network, and "Contacts only" mode are not implemented.
- Windows Firewall asks once to allow Islet on private/public networks; the feature needs it.
- Off switch: `[features] share = false`.

## Activities and alerts

The notch is a small activity manager. Priority, high to low: critical (low battery, camera
or microphone in use) → transient (plugged in, unplugged, fully charged) → progress → music →
tray → idle.

- **Alert pills** take over the resting notch, highest priority first, then the lower one
  resumes. Transient pills dismiss themselves after a few seconds; critical ones (low
  battery) stay until acted on or no longer true.
- **Split capsule:** with two activities at once, the capsule shows the primary's glyph on
  the left and the secondary's badge on the right (for example album art + tray count).
- **Battery:** event-driven through `RegisterPowerSettingNotification`. Pills for plugging in
  (with charge rate when reported), unplugging (with time left), and full charge; a red
  low-battery alert at 20% and 10% (`[battery]` in config) with a Battery saver action.
  While low and on battery, the capsule keeps a red battery glyph. Silent on desktops.
- **Privacy dots:** an orange dot while an app uses the microphone, a green one for the
  camera, read from the same `CapabilityAccessManager\ConsentStore` registry data as Windows'
  own indicator and watched with `RegNotifyChangeKeyValue`. A pill names the app when use
  starts, and an "In use" tab lists every app using either device.
- **Fullscreen:** the island hides while a fullscreen game, video or presentation covers its
  monitor (`ABN_FULLSCREENAPP` plus a foreground-change hook; no polling) and comes back
  after. `[behavior] hide_in_fullscreen` turns it off.
- After sleep, media sessions, battery state and privacy state are re-read.

## Window behaviour

- Borderless, topmost, `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`: never takes focus, never shows
  in Alt-Tab or the taskbar.
- Per-Monitor DPI Aware v2 (embedded manifest). Re-positions on `WM_DISPLAYCHANGE`,
  `WM_DPICHANGED`, `WM_SETTINGCHANGE` and Explorer restarts (`TaskbarCreated`, which also
  re-adds the tray icon).
- **Click-through:** `HTTRANSPARENT` only passes clicks to windows of the same thread, so it
  can't make clicks reach other apps. Instead the window region tracks the notch outline
  (plus the invisible hover zone at rest), so every pixel outside it belongs to the windows
  underneath.
- While open, a low-level mouse hook watches for clicks outside the notch to close it. The
  hook is removed as soon as the notch closes.
- Respects Windows' "Animation effects" setting (and a `reduce_motion` override): sizes snap
  instead of morphing.

## Feature status

| Phase | Feature | Status |
|---|---|---|
| 1 | Window, notch shape, DPI, positioning, hover/click/pin morph, click-through, tray, hotkey, config hot-reload, perf script | Done |
| 2 | Music player (SMTC, art, seek, controls, audio bars, output switcher) | Done |
| 3 | Tempstore (drop, TTL, drag-out, text, clipboard capture) | Done (auto-capture of every copy arrives with clipboard history in phase 5) |
| 4 | Activity manager, battery/power, privacy dots, game-mode hide | Done |
| 5 | Notifications (sparse MSIX), quick actions, clipboard history, per-app rules | Planned |
| 6 | Bluetooth, network, performance alerts, timer, focus profiles, app widgets | Planned |
| 7 | Live widgets (Claude Code usage, Admin API, custom JSON, experimental claude.ai) | Planned |

## Privacy

No telemetry. Islet makes no outbound requests of its own; the only ones will be those made
by live widgets you explicitly add (Phase 7). The exception is Quick Share (see above), which
listens on the local network for transfers you then approve, and can be turned off with
`[features] share = false`.

## Licenses

DM Sans and DM Mono are licensed under the SIL Open Font License 1.1
(`assets/fonts/OFL-*.txt`).
