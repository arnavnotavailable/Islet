<div align="center">

# Islet

**A Dynamic Island-style notch hub for Windows 10 & 11 — rebuilt from scratch in pure Rust + Win32 / WinRT / Direct3D 11 / DirectComposition.**

[![CI](https://github.com/arnavnotavailable/Islet/actions/workflows/ci.yml/badge.svg)](https://github.com/arnavnotavailable/Islet/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/arnavnotavailable/Islet?include_prereleases)](https://github.com/arnavnotavailable/Islet/releases)
![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D4)
![Language](https://img.shields.io/badge/rust-stable%20MSVC-orange)
[![License: MIT](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
![Binary](https://img.shields.io/badge/binary-~1.04%20MB-brightgreen)
![CPU](https://img.shields.io/badge/idle%20CPU-0%25-brightgreen)

[Screenshots](#screenshots) · [What's New in v2](#whats-new-in-v200-gamma) · [Features](#features) · [Quick Start](#quick-start) · [Controls](#controls--gestures) · [Configuration](#configuration) · [Architecture](#architecture--performance) · [Privacy](#privacy--security)

<br />

<img src="docs/screenshots/resting.png" alt="Islet v2 resting split capsule showing album art, track title, pinned AI usage ring, and live equalizer bars" width="760" />

<img src="docs/screenshots/music.png" alt="Islet v2 Bulk Mode expanded Music Player with side-by-side synced lyrics" width="760" />

</div>

---

Islet sits flush against the top edge of your screen as a curved obsidian (or frosted glass) notch. Hover, click, drag files onto it, play music, or receive a Windows notification or Quick Share transfer and it morphs smoothly open with fluid springs and optical blur transitions — then settles back down to zero idle polling.

**Zero heavy runtimes:** Pure Rust + Win32 / WinRT / Direct3D 11 / Direct2D / DirectComposition via the `windows` crate. No Electron, WebView2, Tauri, .NET, XAML, or Qt. One standalone `~1.04 MB` `.exe` with embedded `DM Sans` and `DM Mono` fonts.

---

## Screenshots

| Quick Controls | Calendar & Agenda |
| :---: | :---: |
| ![Quick Controls](docs/screenshots/controls.png) | ![Calendar & Agenda](docs/screenshots/calendar.png) |

| AI Usage Hub (Antigravity · Claude · Codex) | Drop Tray (Drag-Out & Click-to-Copy) |
| :---: | :---: |
| ![AI Usage Hub](docs/screenshots/ai.png) | ![Drop Tray](docs/screenshots/tray.png) |

| In-Notch Settings | Compact Mode (`480 × 256`) |
| :---: | :---: |
| ![In-Notch Settings](docs/screenshots/settings.png) | ![Compact Mode](docs/screenshots/compact.png) |

| Live Windows Notifications (with App Icons) | Quick Share Receiver (Android & Samsung) |
| :---: | :---: |
| ![Windows Notification Pill](docs/screenshots/notification.png) | ![Quick Share Pill](docs/screenshots/share.png) |

---

## What's New in v2.0.0-gamma

Islet v2 is a clean-slate rewrite of both the rendering engine and every view:

- **Hardware Direct3D 11 + DirectComposition engine (with WARP fallback):** Smooth VSync/VRR motion, 3rd-order ease-in fluid springs, constant-luminance optical morph blurs (`IDCompositionGaussianBlurEffect`), and continuous matched-geometry travelling album art and track titles.
- **Bulk Mode & Compact Mode:** Toggle live between **Bulk Mode** (`680 × 292`, MacBook-style two-column hub with side-by-side player + synced lyrics) and **Compact Mode** (`480 × 256`).
- **3-Mode Accent System:** Switch in Settings between **Liquid** (seamless flowing gold), **Gold** (static chrome yellow), and **Off** (monochrome white/grey), alongside **Smoked Glass** (`HostBackdropBrush` clipped to the exact concave-eared notch silhouette) and **Album Tint**.
- **Live Synced Lyrics:** Automatic line-by-line synced lyrics via LRCLIB with local disk caching, word-progress highlight, and click-to-seek.
- **Monthly Calendar & Agenda:** Interactive monthly grid with local events and `.ics` feed subscriptions, resting countdown badges, and one-click **Join** for Meet/Zoom/Teams links.
- **Unified AI Usage Hub:** Track remaining session & weekly capacity for **Antigravity**, **Claude**, **Codex**, and connected quota providers with an overview tab and one-click resting capsule pinning.
- **Live Windows Notifications (Unpackaged):** Mirrors Windows 10/11 toast notifications straight into the notch via Windows UI Automation — complete with the **real source app icon**, **Open** window focus, and native corner popup suppression (no MSIX required; optional sparse MSIX script included in [`scripts/`](scripts/)).
- **Native File Drag-Out in Drop Tray:** Drop files, folders, virtual files, screenshots, or text onto the notch, then grab any item (or **Drag all**) straight out into File Explorer, Desktop, browsers, or chat apps as real files (Copy by default, `Shift`-drag to Move, or click to copy real files for `Ctrl+V`).
- **Idle Time & Auto-Idle:** Toggle **Idle time** in Settings to show the live local clock in the idle notch instead of googly eyes; after 6 seconds with all media paused/stopped, the resting capsule smoothly morphs back to Idle.

---

## Features

### Music Player & Live Lyrics
- Event-driven Windows SMTC support (**Spotify, Chrome/Edge, Apple Music, VLC**, etc.) with multi-session switching.
- **Travelling hero transitions:** Album cover art and track title glide smoothly between the resting capsule and expanded player with mid-flight kinetic blur and track-change spin.
- **Live audio visualizer & output switcher:** 30 Hz Core Audio peak meter bars that settle smoothly on pause/track change, interactive seek bar, and built-in default audio output switching (`IPolicyConfig`).
- **Synced lyrics:** Shown side-by-side in Bulk Mode (or toggleable in Compact Mode); click any lyric line to seek directly to it.

### Calendar
- Interactive monthly calendar grid with event indicator dots, day selection, and local quick-add.
- Supports local `.ics` files and remote `https://` calendar subscription feeds configured under `[calendar] feeds`.
- Displays upcoming meeting countdown badges on the resting capsule and one-click **Join** buttons for meeting links.

### AI Usage Hub
- Dedicated tabs for **Antigravity**, **Claude**, **Codex**, and **All** (overview), displaying **% left** rings, reset countdowns, and token usage stats.
- Reads local session transcripts on disk by default (zero network unless `[ai] claude_oauth = true` is explicitly enabled), plus accepts live quota feeds from external connectors.
- Pin any provider (or `Auto`) to the resting capsule — coexists cleanly alongside playing music.

### Drop Tray (Tempstore)
- Drag **files, folders, virtual files** (browser downloads, archive entries, email attachments), **images, or text** directly onto the notch.
- **Drag out as actual files:** Press and drag any row (or the **Drag all** pocket) onto Desktop, File Explorer, Discord, Slack, or browsers using native Windows OLE Shell drag-and-drop (`CF_HDROP` + `Preferred DropEffect = COPY`; hold `Shift` to Move).
- **Click-to-copy:** Clicking an item copies actual files/images/text to the Windows clipboard for instant `Ctrl+V`.
- Configurable TTL (`[tray] ttl_minutes`), per-item pinning, progress bars, 32 MB in-memory cap for text/images, and automatic cleanup of staged files on exit.

### Quick Controls & In-Notch Settings
- **Quick Controls:** Drag-smooth **Volume** and **Brightness** sliders (with self-echo suppression so adjusting sliders never triggers redundant meter pills), 6 instant toggles (**Wi-Fi, Bluetooth, Dark Mode, Smoked Glass, Bulk Mode, Googly Eyes**), and **Snip / Lock / Sleep** actions.
- **In-Notch Settings:** Clicking the gear icon offers **Islet Settings** or **Windows Settings**. Configure **Style** (`Accent`, `Idle time`, `Smoked glass`, `Album tint`, `Googly eyes`, `Bulk mode`), **Hooks** (`Volume`, `Brightness`, `Keyboard light`, `Lock keys`, `Notifications`, `Hide Windows popups`), **Feel** (`Hover to open`, `Auto-hide`, `Hide in fullscreen`, `Reduce motion`, `Launch on login`), and **Links** (`Lyrics`, `Calendar sync`, `Notifs status`, `Open config`) live with zero restarts.

### Live Notifications, System Hooks & Privacy Indicators
- **Windows Notifications:** Captures incoming Windows toasts unpackaged via UI Automation, resolves the real app icon from `shell:AppsFolder` / running executables, hides the native corner banner while keeping Notification Center history, and focuses the app on **Open**.
- **System change pills:** Compact emblem pills for Volume/Mute, Brightness, Caps Lock / Num Lock / Win Lock, audio output changes, network Online/Offline, and Battery alerts — plus optional suppression of Windows' native volume/brightness flyouts (`hide_system_osd`).
- **Privacy dots:** Watches Windows' `CapabilityAccessManager\ConsentStore` registry keys to display live green (camera) and amber (microphone) dots and an **In use** app list.

### Quick Share Receiver (Android & Samsung)
- Advertises your PC over local mDNS (`_FC9F5ED42C8A._tcp`) so Android and Samsung phones can send files, text, and links natively over LAN.
- Pops an interactive pill with a **4-digit verification PIN** and **Accept / Decline** buttons before writing anything to disk (encrypted AES-256-CBC via Windows CNG, filename sanitization, and Mark-of-the-Web tagging).

### Connectors v2 & Custom Pipe (`\\.\pipe\islet-v1`)
- External apps and scripts in any language can connect over Named Pipe `\\.\pipe\islet-v1` (NDJSON) to display structured widgets, resting capsule badges/rings, custom scenes, notifications, or AI quota feeds — inheriting Islet's theme, Glass, and Bulk Mode, with clean `collapse_and_focus` handoff on button clicks.
- See [`docs/CONNECTORS.md`](docs/CONNECTORS.md) and [`examples/connectors/`](examples/connectors/).

---

## Quick Start

### Download (Prebuilt Binary)
Grab `islet.exe` (or the `.zip` bundle with `config.example.toml`) from [**GitHub Releases**](https://github.com/arnavnotavailable/Islet/releases) — single standalone executable, no installer or runtime needed. Verify downloads against the attached `SHA256SUMS.txt`.

### Build from Source

**Prerequisites:** Windows 10 (19041+) or Windows 11, stable Rust MSVC toolchain, and Visual Studio Build Tools (*Desktop development with C++*).

```powershell
git clone https://github.com/arnavnotavailable/Islet.git
cd Islet

cargo build --release          # builds target\release\islet.exe
cargo test                     # unit + integration tests (112 tests)
cargo clippy --all-targets     # lint check
```

> **Low-memory tip:** The `windows` crate is large. If `rustc` runs low on commit memory during compilation, run `cargo build -j 1`.

### CLI Commands

Running `islet.exe` with a flag forwards the command to the active instance over its single-instance mutex:

| Command | Action |
|---|---|
| `islet.exe --toggle` | Toggle pinned open / collapsed |
| `islet.exe --expand` | Open the notch |
| `islet.exe --collapse` | Close the notch |
| `islet.exe --bulk` | Toggle Bulk Mode (`680 × 292` ↔ `480 × 256`) |
| `islet.exe --tray` | Open directly to Drop Tray |
| `islet.exe --controls` | Open directly to Quick Controls |
| `islet.exe --ai` | Open directly to AI Usage Hub |
| `islet.exe --calendar` | Open directly to Calendar |
| `islet.exe --custom` | Open directly to connected app view |
| `islet.exe --hold-clipboard` | Capture current clipboard contents into Drop Tray |
| `islet.exe --snapshot <dir>` | Render offscreen PNG snapshots of every view & pill |
| `islet.exe --quit` | Exit the running instance |

---

## Controls & Gestures

| Action | Result |
|---|---|
| **Hover** the notch | Expands smoothly; collapses gently after the pointer leaves |
| **Click** the resting notch | Opens the notch (or blinks googly eyes when idle) |
| **`Win+Alt+N`** | Global hotkey to toggle pinned open |
| **Right-click / Scroll / `Left` & `Right` arrows** | Cycle between main pages (`Music`, `Calendar`, `AI`, `Tray`, `Controls`) — `Shift + Right-click` goes backward |
| **Drag a Drop Tray item (or `Drag all`)** | Native Windows file drag-out (Copy by default, `Shift` to Move) |
| **Left-click tray icon** | Toggle notch open / closed |
| **Right-click tray icon** | Context menu: Settings, Bulk Mode, Smoked Glass, Auto-hide, Hide in fullscreen, Pause, Quit |

---

## Configuration

Settings are stored in `%APPDATA%\Islet\config.toml` and **reload automatically on save** (and every toggle in In-Notch Settings writes back cleanly without erasing your comments). See [`config.example.toml`](config.example.toml) for all options:

| Section | Key Options |
|---|---|
| `[general]` | `monitor` (`"primary"` or 1-based index), `top_taskbar` (`"below"` / `"overlay"`), `autostart`, `hotkey` |
| `[render]` | `backend` (`"auto"` hardware D3D11 + WARP fallback, `"hardware"`, or `"warp"`) |
| `[layout]` | `bulk_mode` (`false` = `480 × 256`, `true` = `680 × 292`) |
| `[style]` | `accent` (`"liquid"` / `"gold"` / `"off"`), `glass`, `album_tint`, `googly_eyes`, `idle_clock` |
| `[hooks]` | `volume`, `brightness`, `keyboard_light`, `lock_keys`, `notifications`, `hide_system_osd` |
| `[feel]` | `hover_expands`, `hover_delay_ms`, `collapse_delay_ms`, `auto_hide`, `hide_fullscreen`, `reduce_motion` |
| `[tray]` | `ttl_minutes` (default `60`, or `0` to keep until cleared) |
| `[lyrics]` | `enabled` (`true` / `false`) |
| `[calendar]` | `feeds` (array of local `.ics` paths or `https://` URLs) |
| `[ai]` | `pin` (`"auto"` / `"antigravity"` / `"claude"` / `"codex"` / `"none"`), `claude_oauth` (`false` by default) |
| `[privacy]` | `dots` (`true` / `false`) |
| `[battery]` | `alerts`, `low_pct`, `critical_pct` |
| `[share]` | `enabled`, `auto_accept`, `folder` (defaults to `Downloads`) |

---

## Architecture & Performance

- **Pure native stack:** `windows` crate (`0.62`) + Win32 + WinRT + Direct3D 11 + Direct2D + DirectComposition. Single stripped release binary (`~1.04 MB`, `opt-level = "z"`, fat LTO, single codegen unit, `/OPT:REF,ICF`).
- **Zero-polling event loop (`MsgWaitForMultipleObjectsEx`):** The high-resolution waitable frame timer runs *only* while springs, morph blurs, liquid shimmer, or live audio bars are active, and cancels the instant motion settles. The idle clock arms a single timer to the exact next minute boundary.
- **Hardware D3D11 + automatic WARP fallback:** Uses GPU-accelerated DirectComposition (`IDCompositionGaussianBlurEffect` attached only during transitions and detached at `0 px`, hardware D2D surfaces, and single-silhouette `HostBackdropBrush` geometric clips for Smoked Glass), with automatic or configurable WARP software fallback (`[render] backend = "warp"`).
- **True OS click-through:** `SetWindowRgn` tracks the notch silhouette once on transition boundaries (never per-frame during springs), leaving pixels outside the notch completely transparent to mouse input.
- **In-place embedded fonts:** `DM Sans` and `DM Mono` are served directly from the executable image via DirectWrite's in-memory font loader.

---

## Privacy & Security

- **Zero telemetry:** No analytics, crash reporters, or background phone-home requests.
- **Local-first AI usage:** Reads only local transcripts/logs on disk by default. External OAuth usage queries run only if you explicitly enable `[ai] claude_oauth = true`.
- **Network calls are strictly opt-in / feature-scoped:** Synced lyrics (`lrclib.net`, toggleable in Settings), `.ics` calendar feeds you configure, and local-network Quick Share (requiring explicit 4-digit PIN confirmation, filename sanitization, and `Zone.Identifier` Mark-of-the-Web tagging).

---

## Contributing & Licenses

Contributions are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md) before opening a Pull Request.

- **Code:** Licensed under the [MIT License](LICENSE).
- **Fonts:** DM Sans and DM Mono are licensed under the SIL Open Font License 1.1 ([OFL-DMSans.txt](assets/fonts/OFL-DMSans.txt), [OFL-DMMono.txt](assets/fonts/OFL-DMMono.txt)).
