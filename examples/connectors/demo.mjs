// Node.js Islet connector demo (zero npm dependencies).
// Run: node examples/connectors/demo.mjs

import fs from "node:fs";
import readline from "node:readline";

const PIPE = "\\\\.\\pipe\\islet-v1";
const fd = fs.openSync(PIPE, "r+");
const stream = fs.createReadStream(null, { fd, autoClose: false });
const out = fs.createWriteStream(null, { fd, autoClose: false });

const send = (obj) => out.write(JSON.stringify(obj) + "\n");

send({
  type: "scene",
  id: "node-demo",
  title: "Node",
  width: 480,
  height: 164,
  open: "custom",
  ephemeral: true,
  background: {
    type: "linear",
    x1: 0, y1: 0, x2: 480, y2: 164,
    stops: [
      { offset: 0, color: "#0F1C18" },
      { offset: 1, color: "#090D0C" },
    ],
  },
  border: "#5DBB6344",
  nodes: [
    { type: "text", x: 24, y: 20, w: 430, text: "Node.js Connector", style: "title", color: "#ECFDF5" },
    { type: "text", x: 24, y: 44, w: 430, text: "Streaming NDJSON over \\\\.\\pipe\\islet-v1", style: "caption", color: "#6EE7B7" },
    {
      type: "ring",
      cx: 416, cy: 52, r: 22, value: 0.8, stroke: "#5DBB63", stroke_width: 4,
      animate: { prop: "value", from: 0.1, to: 0.9, duration_ms: 1800, easing: "ease_in_out", loop: "pingpong" },
    },
    {
      type: "button",
      id: "ping-alert",
      x: 24, y: 98, w: 160, h: 32, radius: 16,
      label: "Pop Alert Pill",
      fill: "#14532D", hover_fill: "#166534", stroke: "#5DBB6366",
    },
  ],
});

const rl = readline.createInterface({ input: stream });
rl.on("line", (line) => {
  const ev = JSON.parse(line);
  console.log("<-", ev);
  if (ev.type === "action" && ev.action === "ping-alert") {
    send({
      type: "alert",
      id: "node-alert",
      title: "Node.js Event",
      detail: "Button clicked in Custom Canvas",
      color: "#5DBB63",
      dismiss_ms: 3000,
    });
  }
});
