import type { Terminal } from "@xterm/xterm";

interface PlacedImage {
  bitmap: ImageBitmap;
  termRow: number;  // viewport-relative row when image was placed (for scroll math)
  x: number;       // canvas x in CSS pixels
  drawW: number;
  drawH: number;
}

export class ImageOverlay {
  private canvas: HTMLCanvasElement;
  private ctx: CanvasRenderingContext2D;
  private term: Terminal;
  // One image ID can be placed at multiple positions (e.g. two cards side by side).
  private placed = new Map<number, PlacedImage[]>();
  private scrollOffset = 0;

  constructor(canvas: HTMLCanvasElement, term: Terminal) {
    this.canvas = canvas;
    this.ctx = canvas.getContext("2d")!;
    this.term = term;
    this.syncSize();
  }

  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  private xtermCellDims(): { w: number; h: number } | null {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const core = (this.term as any)._core;
    const cell = core?._renderService?.dimensions?.css?.cell;
    if (cell?.width > 0 && cell?.height > 0) return { w: cell.width, h: cell.height };
    // fallback: char size service
    const cs = core?._charSizeService;
    if (cs?.width > 0 && cs?.height > 0) {
      const lh = this.term.options.lineHeight ?? 1;
      return { w: cs.width, h: cs.height * (lh as number) };
    }
    return null;
  }

  private get cellW(): number {
    return this.xtermCellDims()?.w ?? this.canvas.parentElement!.clientWidth / this.term.cols;
  }

  private get cellH(): number {
    return this.xtermCellDims()?.h ?? this.canvas.parentElement!.clientHeight / this.term.rows;
  }

  syncSize() {
    const dims = this.xtermCellDims();
    const w = dims ? dims.w * this.term.cols : this.canvas.parentElement!.clientWidth;
    const h = dims ? dims.h * this.term.rows : this.canvas.parentElement!.clientHeight;
    this.canvas.width = w;
    this.canvas.height = h;
    this.canvas.style.width = w + "px";
    this.canvas.style.height = h + "px";
    this.redraw();
  }

  onScroll(offset: number) {
    this.scrollOffset = offset;
    this.redraw();
  }

  async renderImage(
    id: number,
    pixels: Uint8Array,
    _pixelW: number,
    _pixelH: number,
    cellCols: number,
    _cellRows: number,
    format: number
  ) {
    // Position: cursor location at the moment this message is processed.
    // The cursor move sequence (\x1b[row;colH) was already applied by xterm.js
    // when it processed the preceding TermData message.
    const cursorCol = this.term.buffer.active.cursorX;
    const cursorRow = this.term.buffer.active.cursorY; // viewport-relative

    let bitmap: ImageBitmap;
    if (format === 100) {
      // PNG — let the browser decode it natively
      const blob = new Blob([pixels], { type: "image/png" });
      try {
        bitmap = await createImageBitmap(blob);
      } catch (e) {
        console.error("[ghosttyd] createImageBitmap failed", e);
        return;
      }
    } else {
      // Raw RGB or RGBA
      const w = _pixelW;
      const h = _pixelH;
      if (w === 0 || h === 0) return;
      let rgba: Uint8ClampedArray;
      if (format === 32) {
        rgba = new Uint8ClampedArray(pixels.buffer, pixels.byteOffset, pixels.byteLength);
      } else {
        rgba = new Uint8ClampedArray(w * h * 4);
        for (let i = 0, j = 0; i < w * h * 3; i += 3, j += 4) {
          rgba[j] = pixels[i]; rgba[j + 1] = pixels[i + 1];
          rgba[j + 2] = pixels[i + 2]; rgba[j + 3] = 255;
        }
      }
      bitmap = await createImageBitmap(new ImageData(rgba, w, h));
    }

    // Scale image to fit the declared terminal column width
    const cw = this.cellW;
    const ch = this.cellH;
    const drawW = cellCols > 0 ? cellCols * cw : bitmap.width;
    const drawH = cellCols > 0 ? bitmap.height * (drawW / bitmap.width) : bitmap.height;

    const x = cursorCol * cw;

    const placements = this.placed.get(id) ?? [];
    placements.push({ bitmap, termRow: cursorRow, x, drawW, drawH });
    this.placed.set(id, placements);
    this.redraw();
  }

  deleteImage(id: number) {
    const imgs = this.placed.get(id);
    if (imgs) {
      imgs.forEach(img => img.bitmap.close());
      this.placed.delete(id);
    }
    this.redraw();
  }

  private redraw() {
    const ch = this.cellH;
    this.ctx.clearRect(0, 0, this.canvas.width, this.canvas.height);
    for (const [, imgs] of this.placed) {
      for (const img of imgs) {
        const y = (img.termRow - this.scrollOffset) * ch;
        if (y + img.drawH < 0 || y > this.canvas.height) continue;
        this.ctx.drawImage(img.bitmap, img.x, y, img.drawW, img.drawH);
      }
    }
  }
}
