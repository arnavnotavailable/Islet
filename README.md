<div align="center">

# Islet

**A Dynamic Island-style notch for Windows 10 & 11 — written in pure Rust + Win32/WinRT.**

[![CI](https://github.com/arnavnotavailable/Islet/actions/workflows/ci.yml/badge.svg)](https://github.com/arnavnotavailable/Islet/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/arnavnotavailable/Islet)](https://github.com/arnavnotavailable/Islet/releases/latest)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4)
![Language](https://img.shields.io/badge/rust-stable%20MSVC-orange)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
![Memory](https://img.shields.io/badge/idle%20RAM-~5%20MB-brightgreen)
![CPU](https://img.shields.io/badge/idle%20CPU-0%25-brightgreen)

[Screenshots](#screenshots) · [Features](#features) · [Quick Start](#quick-start) · [Controls](#controls--gestures) · [Configuration](#configuration) · [Performance](#performance--architecture) · [Roadmap](#feature-status--roadmap) · [Privacy](#privacy--security)

<br />

<img src="docs/screenshots/resting.png" alt="Islet resting capsule" width="680" />

<img src="docs/screenshots/expanded.png" alt="Islet expanded music player" width="680" />

</div>

---

Islet sits flush against the top edge of your screen as a minimal black (or frosted glass) capsule. Hover, click, drag a file onto it, start playing music, or receive a phone share and it smoothly morphs open into a live activity hub — then collapses back down to virtually zero overhead.

**The constraint everything else follows from:** *it runs 24/7, so it must cost almost nothing.*
Native Rust + Win32/WinRT through the `windows` crate. No Electron, WebView, .NET, XAML, or Qt. One standalone `.exe` (~864 KB) with no runtime to install.

---

## Screenshots

| Quick Controls (Pitch Black) | Quick Controls (Frosted Glass) |
| :---: | :---: |
| ![Quick Controls](docs/screenshots/controls.png) | ![Frosted Glass Mode](docs/screenshots/glass.png) |

| Drop Tray (Tempstore) | Claude Code Usage |
| :---: | :---: |
| ![Drop Tray](docs/screenshots/tray.png) | ![Claude Code Usage](docs/screenshots/claude.png) |

---

## Features

### Music Player (SMTC)
- Works with any app registered with Windows media sessions (**Spotify, Chrome/Edge, Apple Music, VLC**, etc.) — completely event-driven.
- **Resting capsule:** Album art on the left and DWM keyframe-animated waveform bars on the right (zero CPU in Islet).
- **Expanded player:** Album art that travels smoothly from capsule to card, scrolling track title with soft edge fades, artist name, live 30 Hz audio output meter bars, interactive seek bar, previous / play-pause / next controls, and a `1/2` session switcher when multiple apps play at once.
- **Volume & output switcher:** Scroll the mouse wheel over the open player to adjust system volume, or switch the default audio output device directly via `IPolicyConfig`.

### Quick Controls
- **Sliders:** System volume (with quick mute) and display brightness.
- **8 instant actions:** Toggle **Wi-Fi**, **Bluetooth**, **Windows Dark/Light mode**, and **Frosted Glass**, launch **Snipping Tool**, **Lock**, **Sleep**, or open **Config/Settings**.

### Drop Tray (Tempstore)
- Drag **files, folders, virtual files** (browser downloads, archive entries, email attachments), **images, or text** directly onto the notch — hovering with a drag immediately opens a *"Drop to hold"* target.
- **Smart storage:** Files/folders are held by reference; virtual files stage in `%LOCALAPPDATA%\Islet\tray\` and are cleaned up on exit; text and images stay in memory (32 MB cap with oldest eviction).
- **Expiry & actions:** Configurable 5-minute TTL (`[tray] ttl_minutes`, 1–30 or `0` to keep until cleared) with per-chip countdown rings, pinning, multi-select (`Ctrl`/`Shift`), drag-out (copy or `Shift`-move), click-to-copy, and `--hold-clipboard`.

### Quick Share Receiver (Android & Samsung)
- Receive files, links, and text directly from Android and Samsung phones' native share sheet over local Wi-Fi/Ethernet.
- **Discoverable via mDNS:** Advertises your PC on the local network as a Quick Share target (`_FC9F5ED42C8A._tcp`) under your Windows computer name.
- **Explicit approval first:** Pops an **Accept / Decline** pill showing the sender, payload summary, and a **4-digit verification code** matching the phone. Nothing touches disk until you accept (`[share] auto_accept = true` is available for trusted private networks).
- **Fast & hardened:** Encrypted direct TCP transfer (AES-256-CBC via Windows CNG; ~200 MB/s loopback), safe filename sanitization, Mark-of-the-Web tagging, automatic cleanup on cancel/error, and one-click Copy / Open for received text and URLs.
- *Limits:* Receive-only and Android-only (Apple AirDrop requires AWDL, which Windows Wi-Fi drivers do not expose); phone and PC must share a multicast-enabled network. Can be disabled with `[features] share = false`.

### Claude Code Usage Widget
- **Local-first by default (zero network):** Incrementally watches Claude Code's JSONL session logs under `%USERPROFILE%\.claude\projects` using `FindFirstChangeNotificationW`.
- **5-hour session & 7-day weekly gauges:** Ring cards displaying token usage, percentage (when limits are configured or live-fetched), and countdown to reset.
- **Pin to capsule:** Pin the live session gauge right into the resting notch, or turn on experimental `[claude] live_limits = true` to sync real plan utilization from `api.anthropic.com/api/oauth/usage` using Claude Code's local OAuth token.

### Custom Canvas & Connectors (Any Language)
- **Bring your own language:** Any external app or script (Python, PowerShell, Node.js, Rust, Go, C#, etc.) can connect to `\\.\pipe\islet-v1` using newline-delimited JSON (NDJSON) — no plugins or extra runtimes needed.
- **Draw & animate anything:** Render rectangles, circles, ellipses, lines, arcs/rings, SVG paths, progress bars, gradients, text, and clickable buttons (with button click events streamed back to your app).
- **Control notch dimensions & rest states:** Dynamically resize the notch (`170–580 × 48–200` logical px), animate properties natively with `spring` / `ease_out` / `pingpong` loops, customize the resting capsule, or pop alert pills.
- **Zero-code default custom tab:** Ships with a built-in animated **Custom** view that can be replaced by dropping `%APPDATA%\Islet\connectors\default.json`, or pushed on demand via `islet.exe --send`. See [`docs/CONNECTORS.md`](docs/CONNECTORS.md) and [`examples/connectors/`](examples/connectors/).

### System Alerts, Privacy Dots & Display Intelligence
- **Priority activity manager:** Critical alerts (`low battery`, `camera`/`mic` in use) → transient alerts (`plugged in`, `unplugged`, `fully charged`) → active progress (`Quick Share`) → `music` → `tray` → `idle`. Concurrent activities display as a **split capsule** (e.g., album art + tray count).
- **Battery alerts:** Event-driven `RegisterPowerSettingNotification` pills with charge rate or remaining time, plus red low-battery warnings at 20% and 10% with a one-click Battery Saver action (silent on desktops).
- **System change pills:** Volume / mute and brightness level bars, Caps Lock on/off, the default sound output changing (headphones connected), and losing or regaining internet access. All event-driven (Core Audio callbacks, `GUID_VIDEO_CURRENT_MONITOR_BRIGHTNESS`, keyboard raw input that only looks at the Caps Lock key, `NotifyNetworkConnectivityHintChange`); each is switchable under `[alerts]`.
- **Privacy indicators:** Watches Windows' `CapabilityAccessManager\ConsentStore` registry keys (`RegNotifyChangeKeyValue`) to show a **green dot for camera** and **orange dot for microphone**, a notification pill naming the app, and an **In use** tab.
- **Fullscreen hide & auto-hide:** Automatically hides when a fullscreen game, video, or presentation covers its monitor (`ABN_FULLSCREENAPP` + WinEvent hook), and supports `[behavior] auto_hide = true` to tuck the resting pill out of sight until your cursor touches the top center edge.
- **Album-colour tint:** `[appearance] album_tint = true` fades the black notch toward a dark shade of the album art's colour while music plays (off by default; black again when paused, in glass mode, or for grey covers). Only a few tiny body surfaces are repainted, once per cover.
- **Googly eyes:** `[appearance] googly_eyes = true` puts a small pair of eyes on a free side of the resting capsule; they follow the pointer and blink when you click (off by default). A low-level mouse hook runs only while they are on screen, posts at most one update per frame, and a redraw happens only when the pupils actually move.
- **Frosted Glass & Reduced Motion:** Toggle `[appearance] glass = true` for a blurred acrylic-style notch backdrop, and respect Windows' *"Animation effects"* setting (or override with `reduce_motion`).

---

## Quick Start

### Download (Prebuilt Binary)
Grab the latest `islet.exe` (or the `.zip` bundle with `config.example.toml`) from [**GitHub Releases**](https://github.com/arnavnotavailable/Islet/releases/latest) — single standalone executable, no installer or runtime required. You can verify the download against the attached `SHA256SUMS.txt`.

### Prerequisites
- **OS:** Windows 10 (build 19041+) or Windows 11
- **Toolchain:** Rust (stable, MSVC toolchain)
- **Build Tools:** Visual Studio Build Tools with the **Desktop development with C++** workload

### Build from Source

```powershell
git clone https://github.com/arnavnotavailable/Islet.git
cd Islet

cargo build --release          # builds target\release\islet.exe
cargo test                     # unit + end-to-end Quick Share & state machine tests
cargo clippy --all-targets     # lint check
```

> **Low-memory tip:** The `windows` crate is large. If `rustc` runs out of commit memory during linking/compilation, run `cargo build -j 1`. Dependency debug info is already disabled in `Cargo.toml`.

Launch `target\release\islet.exe`. Running it again with a flag controls the active instance over a single-instance mutex:

| Command | Action |
|---|---|
| `islet.exe --toggle` | Toggle pinned open / collapsed (default if no flag is passed) |
| `islet.exe --expand` | Open the notch |
| `islet.exe --collapse` | Close the notch |
| `islet.exe --tray` | Open directly to the Drop Tray view |
| `islet.exe --controls` | Open directly to Quick Controls |
| `islet.exe --claude` | Open directly to the Claude Code usage view |
| `islet.exe --custom` | Open directly to the Custom Canvas view |
| `islet.exe --send <json\|file>` | Push a JSON scene/capsule/alert payload to `\\.\pipe\islet-v1` |
| `islet.exe --hold-clipboard` | Capture current clipboard contents into the Drop Tray |
| `islet.exe --quit` | Exit the running instance |

---

## Controls & Gestures

| Action | Result |
|---|---|
| **Hover** the notch (~120 ms) | Opens smoothly; closes 500 ms after the pointer leaves |
| **Click** the resting notch | Pins it open; click elsewhere, click again, or press the hotkey to close |
| **`Win+Alt+N`** | Global hotkey to toggle pinned open |
| **Scroll / `Left`/`Right` arrows / Right-click** | Cycle between open views (Now, Music, Tray, Controls, Claude, In use) |
| **Left-click tray icon** | Toggles the notch open (or resumes if paused) |
| **Right-click notch or tray icon** | Context menu: Pause island, Open config, Autostart, Quit |

---

## Configuration

Settings live in `%APPDATA%\Islet\config.toml` and **reload live** as soon as you save — no restart required. Copy [`config.example.toml`](config.example.toml) to get started; any omitted or invalid value falls back to defaults.

| Section | Key Options |
|---|---|
| `[display]` | `monitor` (`"primary"` or 1-based index), `top_taskbar` (`"overlay"` or `"below"`) |
| `[notch]` | `idle_width`, `idle_height`, `hover_zone_width`, `hover_zone_height` |
| `[behavior]` | `expand_trigger` (`"hover"`/`"click"`), `hover_delay_ms`, `collapse_delay_ms`, `hotkey`, `hide_in_fullscreen`, `auto_hide`, `reduce_motion` |
| `[appearance]` | `glass` (`false` = pitch black, `true` = frosted blur behind the exact notch shape), `album_tint` (default `false`), `googly_eyes` (default `false`) |
| `[startup]` | `autostart` (`true`/`false` — manages `HKCU\...\Run\Islet`) |
| `[features]` | Toggle `media`, `tray`, `battery`, `privacy`, `claude`, `share`, `connectors` individually |
| `[claude]` | `session_limit_tokens`, `weekly_limit_tokens`, `live_limits` (off by default), `pin` |
| `[alerts]` | `volume`, `brightness`, `caps_lock`, `output_device`, `network` (all `true` by default) |
| `[battery]` | `low_percent` (default `20`), `critical_percent` (default `10`) |
| `[share]` | `auto_accept` (default `false`), `save_dir` (defaults to Downloads) |
| `[tray]` | `ttl_minutes` (`1–30`, or `0` to keep until cleared) |

---

## Performance & Architecture

Measured with [`perf/measure.ps1`](perf/measure.ps1) on the release build (Windows 11 26200, Intel Graphics + RTX 5050 laptop, 1920×1200 at 125% scale, 60 Hz):

### Phase 1: Core Shell

| State | Private WS | Private Bytes | CPU (1 core) | Budget |
|---|---|---|---|---|
| Idle (collapsed), after 30 s | **4.8 MB** | 9.1 MB | **0.000%** | < 15 MB, 0% |
| Expanded (pinned) | **5.7 MB** | 10.7 MB | **0.000%** | < 30 MB |
| Morphing open/closed continuously | 5.6 MB | 9.8 MB | **0.70%** | < 3% |

Startup to visible notch: **~75–220 ms** (budget 300 ms). Release binary: **~864 KB** with all current features (Quick Share, Claude usage, Tray, Media, Controls).

### Phase 2: Music Player (Active Browser Media Session)

| State | Private WS | CPU (1 core) | Budget |
|---|---|---|---|
| Collapsed capsule (album art + dancing bars) | **8.2 MB** | **0.000%** | < 15 MB |
| Player open (live 30 Hz meter bars) | **11.9 MB** | 0.73% | < 30 MB |
| Morphing open/closed continuously | 12.8 MB | 2.25% *(pre-optimization)* | < 3% |

### How It Stays Cheap

- **Zero-polling event loop (`MsgWaitForMultipleObjectsEx`):** No timers fire at rest. The high-resolution waitable frame timer runs only while a spring morph is in flight and is cancelled the frame it settles; the clock timer exists only while expanded.
- **DirectComposition visual tree instead of per-frame rasterization:** Re-filling a single Direct2D notch path every frame on WARP cost **10.4%** of a core. Instead, the body is composed from pixel-snapped black fills, cached corner discs, and concave ear pieces whose composition properties are updated per frame while DWM composites on the GPU — dropping morph CPU cost to **0.7%**.
- **WARP software rasterizer for tiny content surfaces:** Initializing a hardware D3D11 device loads the GPU vendor's user-mode driver (~28.7 MB private WS and 26 idle threads on Intel). Windows' built-in WARP rasterizer keeps idle memory at **4.8 MB** while DWM still handles GPU composition. Compare anytime with `ISLET_DEVICE=hardware`.
- **In-place embedded fonts:** `DM Sans` and `DM Mono` are embedded in the binary and served straight from the exe image via DirectWrite's in-memory font loader without heap copies.
- **True click-through region tracking:** The window region tracks the exact notch outline (plus the hover strip at rest), so pixels outside the notch belong natively to the windows underneath. A low-level mouse hook for outside-click dismissal is installed *only* while the notch is open.
- **Stripped release profile:** `opt-level = "z"`, fat LTO, single codegen unit, `panic = "abort"`, `strip = true`, and `/OPT:REF,ICF`.

---

## Feature Status & Roadmap

| Area | Status | Notes |
|---|---|---|
| Core shell, DirectComposition morph, DPI, hotkey, tray icon | **Done** | Frosted Glass & Auto-hide included |
| Music player (SMTC, art, seek, meter bars, output switcher) | **Done** | Multi-session switching supported |
| Drop tray / Tempstore (files, virtual files, images, text, clipboard) | **Done** | Auto-capture arrives with clipboard history |
| Quick Controls (volume, brightness, radios, dark mode, snip, lock, sleep) | **Done** | Accessible via Controls tab or `--controls` |
| Activity manager, battery pills, camera/mic privacy dots, fullscreen hide | **Done** | Event-driven Win32/registry notifications |
| Quick Share receiver (Android & Samsung over local network + mDNS + CNG) | **Done** | Receive-only; explicit verification pill |
| Claude Code usage widget (local JSONL logs + opt-in live limits) | **Done** | Pin session gauge to resting capsule |
| Custom Canvas & Connectors (Named Pipe NDJSON + Direct2D animations) | **Done** | Works from any language; see [`docs/CONNECTORS.md`](docs/CONNECTORS.md) |
| Windows Notifications (sparse MSIX) & quick actions | **Planned** | — |
| Clipboard history & per-app rules | **Planned** | — |
| Bluetooth / network / performance alerts, timers & focus profiles | **Planned** | — |

---

## Privacy & Security

- **Zero telemetry:** Islet collects no analytics and makes no background phone-home requests.
- **Local-first Claude usage:** Reads only local JSONL logs in `%USERPROFILE%\.claude\projects` by default. Outbound requests to `api.anthropic.com/api/oauth/usage` happen *only* if you explicitly enable `[claude] live_limits = true`.
- **Local-network Quick Share:** Listens only on your local network for incoming transfers, requires interactive confirmation with a matching 4-digit code before writing anything to disk, sanitizes filenames against traversal/reserved names, marks files with Zone.Identifier (Mark-of-the-Web), and can be turned off completely with `[features] share = false`.

---

## Contributing & Licenses

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a Pull Request.

- **Code:** Licensed under the [MIT License](LICENSE).
- **Fonts:** DM Sans and DM Mono are licensed under the SIL Open Font License 1.1 ([OFL-DMSans.txt](assets/fonts/OFL-DMSans.txt), [OFL-DMMono.txt](assets/fonts/OFL-DMMono.txt)).
