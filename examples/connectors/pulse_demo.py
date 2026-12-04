"""Interactive Islet connector demo in Python (stdlib only).

Demonstrates:
- Animated shapes, gradient bars, and custom notch width
- Updating the resting capsule with a ring gauge
- Handling button clicks streamed back from Islet over \\\\.\\pipe\\islet-v1
"""

import json
import threading
import time

PIPE = r"\\.\pipe\islet-v1"

wide_mode = False


def build_scene(wide: bool) -> dict:
    w = 540 if wide else 420
    return {
        "type": "scene",
        "id": "py-demo",
        "title": "PyDemo",
        "width": w,
        "height": 172,
        "open": "custom",
        "ephemeral": True,
        "background": {
            "type": "linear",
            "x1": 0,
            "y1": 0,
            "x2": w,
            "y2": 172,
            "stops": [
                {"offset": 0.0, "color": "#111827"},
                {"offset": 1.0, "color": "#090D16"},
            ],
        },
        "border": "#38BDF840",
        "nodes": [
            {
                "type": "text",
                "x": 24,
                "y": 20,
                "w": w - 48,
                "text": f"Python Connector ({w}px wide)",
                "style": "title",
                "color": "#F8FAFC",
            },
            {
                "type": "text",
                "x": 24,
                "y": 44,
                "w": w - 48,
                "text": "Live Direct2D animations + bidirectional button events",
                "style": "caption",
                "color": "#94A3B8",
            },
            {
                "type": "round_rect",
                "x": 24,
                "y": 76,
                "w": 80,
                "h": 14,
                "radius": 7,
                "fill": "#38BDF8",
                "animate": [
                    {
                        "prop": "w",
                        "from": 80,
                        "to": w - 48,
                        "duration_ms": 1400,
                        "easing": "spring",
                        "loop": "pingpong",
                    },
                    {
                        "prop": "fill",
                        "from": "#38BDF8",
                        "to": "#A855F7",
                        "duration_ms": 1400,
                        "easing": "ease_in_out",
                        "loop": "pingpong",
                    },
                ],
            },
            {
                "type": "button",
                "id": "toggle-width",
                "x": 24,
                "y": 112,
                "w": 165,
                "h": 32,
                "radius": 16,
                "label": "Switch Width",
                "fill": "#1E293B",
                "hover_fill": "#38BDF844",
                "stroke": "#38BDF866",
            },
            {
                "type": "button",
                "id": "notify",
                "x": 200,
                "y": 112,
                "w": 140,
                "h": 32,
                "radius": 16,
                "label": "Send Alert",
                "fill": "#1E293B",
                "hover_fill": "#5DBB6344",
                "stroke": "#5DBB6366",
            },
        ],
    }


def main() -> None:
    global wide_mode
    with open(PIPE, "r+b", buffering=0) as pipe:
        def send(obj: dict) -> None:
            pipe.write((json.dumps(obj) + "\n").encode("utf-8"))

        send({"type": "ping"})
        send(build_scene(wide_mode))
        send({
            "type": "capsule",
            "id": "py-demo",
            "left": {"icon": "glass", "color": "#38BDF8", "text": "PY"},
            "right": {"ring": 0.65, "color": "#A855F7", "show_pct": True},
        })

        def reader() -> None:
            global wide_mode
            while True:
                line = pipe.readline()
                if not line:
                    break
                ev = json.loads(line.decode("utf-8"))
                print("<-", ev)
                if ev.get("type") == "action":
                    if ev.get("action") == "toggle-width":
                        wide_mode = not wide_mode
                        send(build_scene(wide_mode))
                    elif ev.get("action") == "notify":
                        send({
                            "type": "alert",
                            "id": "py-alert",
                            "title": "Hello from Python!",
                            "detail": "Triggered by button click",
                            "value": "OK",
                            "color": "ok",
                            "dismiss_ms": 3000,
                        })

        t = threading.Thread(target=reader, daemon=True)
        t.start()
        print("Connected to Islet. Click buttons in the Custom tab. Ctrl+C to exit.")
        try:
            while t.is_alive():
                time.sleep(0.5)
        except KeyboardInterrupt:
            send({"type": "capsule", "id": "py-demo", "clear": True})
            send({"type": "remove", "id": "py-demo"})


if __name__ == "__main__":
    main()
