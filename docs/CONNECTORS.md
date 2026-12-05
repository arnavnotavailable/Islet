# Islet Custom Canvas & Connectors

Any app, background script, or language (Python, PowerShell, Node.js, Rust, Go, C#, C++, etc.) can render live custom UI, colors, gradients, SVG paths, animations, and interactive buttons inside Islet — **with zero new dependencies or plugins required**.

---

## How It Works

Islet exposes a duplex local Windows Named Pipe:

```text
\\.\pipe\islet-v1
```

Clients connect to the pipe and send **newline-delimited JSON (NDJSON)** messages (one JSON object per line, `\n`-terminated). Islet streams interactive button click events and ping replies back as NDJSON lines over the same connection.

You also have two no-code ways to customize Islet:
1. **Default Custom View (`%APPDATA%\Islet\connectors\default.json`)** — Drop a scene JSON file there to replace Islet's built-in **Custom** tab with your own animated layout on startup.
2. **One-shot CLI (`islet.exe --send`)** — Push inline JSON or a file directly from any shell or shortcut:
   ```powershell
   islet.exe --send @examples\connectors\default.json
   ```

---

## Message Types

Every message is a single-line JSON object with a `"type"` field.

### 1. `"scene"` — Draw & Animate in the Open Notch

Creates or updates a page inside Islet's **Custom** tab (if multiple apps send scenes with distinct `"id"` values, a `1/N` switcher pill appears automatically in the top-right corner).

```json
{
  "type": "scene",
  "id": "build-monitor",
  "title": "CI",
  "width": 520,
  "height": 172,
  "open": "custom",
  "ephemeral": false,
  "background": {
    "type": "linear",
    "x1": 0, "y1": 0, "x2": 520, "y2": 172,
    "stops": [
      { "offset": 0.0, "color": "#141826" },
      { "offset": 1.0, "color": "#090B10" }
    ]
  },
  "border": "#FFFFFF18",
  "border_width": 1.0,
  "nodes": [ ... ]
}
```

| Field | Type | Default | Description |
|---|---|---|---|
| `id` | string | `"default"` | Unique scene identifier (re-sending with the same `id` updates in place). |
| `title` | string | `"Custom"` | Short label for the scene. |
| `width` | number | `420` | Notch width in logical px (clamped `170..=580`). Controls Islet's actual notch width! |
| `height` | number | `172` | Notch height in logical px (clamped `48..=200`). Controls Islet's actual notch height! |
| `background` | color or gradient | `null` | Optional fill drawn inside the notch's rounded bottom shape. |
| `border` | color | `null` | Optional hairline/stroke around the notch outline. |
| `border_width` | number | `1.0` | Border stroke width (`0.5..=4.0`). |
| `open` | string / bool | `null` | `"custom"` (expand & switch to Custom), `"expand"`, `"pin"`, `"collapse"`, or `"toggle"`. |
| `ephemeral` | bool | `false` | If `true`, removes this scene automatically when the client disconnects. |
| `nodes` | array | `[]` | Up to 256 Direct2D drawing primitives rendered in order (painter's algorithm). |

---

### 2. `"capsule"` — Customize the Resting Capsule

Shows custom text, icons, or ring gauges on the resting notch (and works smoothly alongside music playback):

```json
{
  "type": "capsule",
  "id": "pomodoro",
  "priority": "normal",
  "left": { "icon": "moon", "color": "#7DD3FC", "text": "FOCUS" },
  "right": { "ring": 0.72, "color": "#5DBB63", "show_pct": true },
  "badge": { "icon": "moon", "color": "#7DD3FC", "text": "24:59" }
}
```

Clear it with `{"type":"capsule","id":"pomodoro","clear":true}`.

- **`width` (optional):** Omit `"width"` to let Islet auto-size cleanly (`<= 260` px). When specified, `"width"` sets the **total** resting capsule width (`170..=280` px when alone) and is automatically clamped (`<= 260` px) when sharing the capsule with music or another activity.
- **`priority` (optional):** `"normal"` (default) shares the resting capsule with music (`album art + bars` on the left, compact `badge` on the right); `"high"` takes the primary left slot while music compacts to dancing bars on the right (the full player remains available in the expanded notch).
- **`badge` (optional):** Compact slot shown on the right in split-capsule mode (falls back to `right`, then `left`). Long text is auto-ellipsized so the resting capsule never over-expands.

**Slot formats:**
- `{"text": "24°C", "color": "#F3EEE6"}` (or a plain string `"24°C"`)
- `{"ring": 0.75, "color": "ok", "show_pct": true}`
- `{"icon": "wifi", "color": "accent", "text": "42ms"}` (`text` optional)

**Supported icon names:**
`play`, `pause`, `prev`, `next`, `headphones`, `note`, `back`, `pin`, `close`, `inbox`, `clipboard`, `text`, `camera`, `mic`, `moon`, `speaker`, `mute`, `sun`, `wifi`, `bluetooth`, `contrast`, `snip`, `lock`, `gear`, `search`, `glass`.

---

### 3. `"alert"` — Pop an Alert Pill

Temporarily shows a high-visibility alert pill on the resting notch:

```json
{
  "type": "alert",
  "id": "deploy",
  "title": "Deploy finished",
  "detail": "production · 14s",
  "value": "OK",
  "color": "ok",
  "icon": "pin",
  "dismiss_ms": 4000,
  "slim": false,
  "priority": "transient"
}
```

- `priority`: `"critical"` | `"progress"` | `"transient"` (default `"transient"`).
- `dismiss_ms`: `500..=60000` (default `3500`), or `null` to stay until `{"type":"alert","id":"deploy","clear":true}`.

---

### 4. `"control"` / `"remove"` / `"ping"`

```json
{"type":"control","action":"custom"}
{"type":"remove","id":"build-monitor"}
{"type":"ping"}
```

`ping` replies with `{"type":"pong","version":1,"pipe":"\\\\.\\pipe\\islet-v1"}`.

---

## Colors & Fills

**Colors** accept:
- Hex: `#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA` (e.g., `#38BDF8`, `#FF0080CC`)
- Named theme tokens: `accent`, `text`, `text2`, `surface`, `ok`, `alert`, `body`, `white`, `black`, `clear`, `hairline`

**Fills** accept either a color string or a linear gradient object (up to 16 stops):
```json
{
  "type": "linear",
  "x1": 0, "y1": 0, "x2": 240, "y2": 0,
  "stops": [
    { "offset": 0.0, "color": "#6366F1" },
    { "offset": 1.0, "color": "#06B6D4" }
  ]
}
```

---

## Drawing Primitives (`nodes`)

All coordinates are in logical pixels inside the `(width × height)` notch canvas (`(0, 0)` is top-left).

| `"type"` | Key Properties |
|---|---|
| `"rect"` / `"round_rect"` | `x`, `y`, `w`, `h`, `radius`, `fill`, `stroke`, `stroke_width`, `opacity` |
| `"circle"` | `cx`, `cy`, `r`, `fill`, `stroke`, `stroke_width`, `opacity` |
| `"ellipse"` | `cx`, `cy`, `rx`, `ry`, `fill`, `stroke`, `stroke_width`, `opacity` |
| `"line"` | `x1`, `y1`, `x2`, `y2`, `stroke`, `stroke_width`, `opacity` |
| `"arc"` / `"ring"` | `cx`, `cy`, `r`, `start_deg`, `sweep_deg` (or `value` `0..1`), `stroke`, `track`, `stroke_width`, `opacity` |
| `"path"` | `d` (SVG path string: `M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `Q/q`, `Z/z`), `fill`, `stroke`, `stroke_width`, `opacity` |
| `"text"` | `x`, `y`, `w`, `text`, `style` (`title`, `body`, `caption`, `mono`, `monolarge`, `monomid`, `heading`, `label`, `detail`), `align` (`left`, `center`, `right`), `color`, `trim`, `opacity` |
| `"progress"` | `x`, `y`, `w`, `h`, `value` (`0..1`), `fill`, `track`, `radius`, `opacity` |
| `"button"` | `id`, `x`, `y`, `w`, `h`, `label`, `fill`, `hover_fill`, `text_color`, `radius`, `stroke`, `opacity` |

### Button Click Callbacks

Clicking any `"button"` sends an NDJSON event back to the owning pipe client:

```json
{"type":"action","id":"build-monitor","action":"retry-btn"}
```

---

## Declarative Animations (`animate`)

Attach `"animate"` (a single object or an array of up to 16 objects) to any node. Islet interpolates it natively on its 60+ Hz composition frame loop — **zero IPC spam required** — and automatically stops ticking when `"once"` animations settle.

```json
{
  "type": "round_rect",
  "x": 24, "y": 100, "w": 80, "h": 14, "radius": 7,
  "fill": "#38BDF8",
  "animate": [
    {
      "prop": "w",
      "from": 80,
      "to": 360,
      "duration_ms": 1400,
      "easing": "spring",
      "loop": "pingpong"
    },
    {
      "prop": "fill",
      "from": "#38BDF8",
      "to": "#A855F7",
      "duration_ms": 1400,
      "easing": "ease_in_out",
      "loop": "pingpong"
    }
  ]
}
```

- **`prop`:** any numeric geometry/style field (`x`, `y`, `w`, `h`, `cx`, `cy`, `r`, `rx`, `ry`, `x1`, `y1`, `x2`, `y2`, `radius`, `start_deg`, `sweep_deg`, `value`, `stroke_width`, `opacity`) or color field (`fill`, `stroke`, `color`).
- **`easing`:** `"linear"`, `"ease_in"`, `"ease_out"` (default), `"ease_in_out"`, `"spring"`.
- **`loop`:** `false` (run once), `true` / `"loop"` (restart seamlessly), `"pingpong"` (bounce back and forth).
- **`delay_ms`:** optional start delay (`0..=60000`).

---

## Examples

Runnable examples live in [`examples/connectors/`](../examples/connectors/):
- [`default.json`](../examples/connectors/default.json) — drop-in animated custom scene for `%APPDATA%\Islet\connectors\default.json` or `islet.exe --send`
- [`pulse_demo.py`](../examples/connectors/pulse_demo.py) — Python connector with animated bars, dynamic width/colors, capsule ring, and interactive button handler
- [`status.ps1`](../examples/connectors/status.ps1) — PowerShell one-shot script
- [`demo.mjs`](../examples/connectors/demo.mjs) — Node.js connector with button callback handling
