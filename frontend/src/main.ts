import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import { ImageOverlay } from "./image_overlay";

(async () => {
  let fontSize = 15;
  let cellPxH = 0;

  try {
    const cfg = await fetch("/config").then(r => r.json());
    if (cfg.cellPxW > 0) {
      fontSize = Math.max(8, Math.min(32, Math.round(cfg.cellPxW / 0.601)));
    }
    if (cfg.cellPxH > 0) cellPxH = cfg.cellPxH;
  } catch (_) {}

  const term = new Terminal({
    cursorBlink: true,
    fontSize,
    theme: {
      background: "#1a1a1a",
      foreground: "#d4d4d4",
    },
    scrollback: 10000,
    allowProposedApi: true,
  });

  const fitAddon = new FitAddon();
  term.loadAddon(fitAddon);

  const termEl = document.getElementById("terminal")!;
  const canvas = document.getElementById("image-canvas") as HTMLCanvasElement;

  term.open(termEl);
  fitAddon.fit();

  // After the terminal is rendered, read the actual char height and set lineHeight
  // so that xterm.js cell height matches Ghostty's cell height exactly.
  if (cellPxH > 0) {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const charH = (term as any)._core?._charSizeService?.height;
    if (charH > 0) {
      const lineHeight = Math.max(1, Math.round((cellPxH / charH) * 100) / 100);
      term.options.lineHeight = lineHeight;
      fitAddon.fit();
    }
  }

  const overlay = new ImageOverlay(canvas, term);

  const wsUrl = `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws?cols=${term.cols}&rows=${term.rows}`;
  const ws = new WebSocket(wsUrl);
  ws.binaryType = "arraybuffer";

  ws.onclose = () => term.write("\r\n[disconnected]\r\n");

  ws.onmessage = (ev: MessageEvent<ArrayBuffer>) => {
    const data = new Uint8Array(ev.data);
    if (data.length === 0) return;
    const tag = data[0];

    if (tag === 0x01) {
      term.write(data.subarray(1));
    } else if (tag === 0x02) {
      // ImageFrame: [4B id][1B format][4B pixel_w][4B pixel_h][4B cell_cols][4B cell_rows][pixels]
      if (data.length < 22) return;
      const view = new DataView(ev.data);
      const id        = view.getUint32(1, false);
      const format    = view.getUint8(5);
      const pixelW    = view.getUint32(6, false);
      const pixelH    = view.getUint32(10, false);
      const cellCols  = view.getUint32(14, false);
      const cellRows  = view.getUint32(18, false);
      const pixels    = data.subarray(22);
      overlay.renderImage(id, pixels, pixelW, pixelH, cellCols, cellRows, format);
    } else if (tag === 0x03) {
      if (data.length < 5) return;
      overlay.deleteImage(new DataView(ev.data).getUint32(1, false));
    }
  };

  term.onData((data: string) => {
    if (ws.readyState !== WebSocket.OPEN) return;
    const encoded = new TextEncoder().encode(data);
    const msg = new Uint8Array(1 + encoded.length);
    msg[0] = 0x01;
    msg.set(encoded, 1);
    ws.send(msg);
  });

  term.onResize(({ cols, rows }: { cols: number; rows: number }) => {
    overlay.syncSize();
    if (ws.readyState !== WebSocket.OPEN) return;
    const msg = new Uint8Array(5);
    const view = new DataView(msg.buffer);
    view.setUint8(0, 0x02);
    view.setUint16(1, cols, false);
    view.setUint16(3, rows, false);
    ws.send(msg);
  });

  term.onScroll((ydisp: number) => overlay.onScroll(ydisp));

  window.addEventListener("resize", () => {
    fitAddon.fit();
    overlay.syncSize();
  });
})();
