export const INK = "#14181C";
export const YELLOW = "#F9C80E";
export const YELLOW_DEEP = "#DDAE00";
export const SHORT = "#1D50BE";
export const CLOSING = "#D3261B";
export const FONT = '"Archivo Variable", system-ui, sans-serif';

/** Sizes a canvas for the screen's pixel density and returns its context in CSS pixels. */
export function fit(canvas: HTMLCanvasElement): { g: CanvasRenderingContext2D; w: number; h: number; dpr: number } {
  const dpr = Math.min(window.devicePixelRatio || 1, 3);
  const w = canvas.clientWidth;
  const h = canvas.clientHeight;
  canvas.width = Math.round(w * dpr);
  canvas.height = Math.round(h * dpr);
  const g = canvas.getContext("2d")!;
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { g, w, h, dpr };
}

/** The black-and-white target stuck on crash-test dummies. Marks the price, and marks you. */
export function target(g: CanvasRenderingContext2D, x: number, y: number, r: number) {
  g.beginPath();
  g.arc(x, y, r + 1.5, 0, Math.PI * 2);
  g.fillStyle = INK;
  g.fill();
  g.beginPath();
  g.arc(x, y, r, 0, Math.PI * 2);
  g.fillStyle = "#fff";
  g.fill();
  g.fillStyle = INK;
  for (const a of [0, Math.PI]) {
    g.beginPath();
    g.moveTo(x, y);
    g.arc(x, y, r, a, a + Math.PI / 2);
    g.fill();
  }
}

/** Round numbers covering lo..hi, about `n` of them. */
export function ticks(lo: number, hi: number, n: number): number[] {
  const raw = (hi - lo) / n;
  const mag = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 5, 10].map((m) => m * mag).find((s) => s >= raw)!;
  const out = [];
  for (let v = Math.ceil(lo / step) * step; v <= hi; v += step) out.push(+v.toPrecision(12));
  return out;
}
