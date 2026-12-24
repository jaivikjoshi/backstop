// The real price over the hour. Drag it to move through time.
import { CLOSING, fit, FONT, INK, target, ticks } from "./draw";
import { clock, roundPrice } from "./format";
import { at, Col, frameCount, type Run } from "./types";

const PAD = { top: 14, right: 12, bottom: 24, left: 62 };

export class Chart {
  private run!: Run;
  private line = new Path2D();
  private g!: CanvasRenderingContext2D;
  private w = 0;
  private h = 0;
  private lo = 0;
  private hi = 1;

  constructor(private canvas: HTMLCanvasElement) {}

  private px(frame: number) { return PAD.left + (frame / (frameCount(this.run) - 1)) * (this.w - PAD.left - PAD.right); }
  private py(tick: number) {
    const t = (tick - this.lo) / (this.hi - this.lo);
    return this.h - PAD.bottom - Math.min(1.05, Math.max(-0.05, t)) * (this.h - PAD.top - PAD.bottom);
  }

  setRun(run: Run) {
    this.run = run;
    this.resize();
  }

  resize() {
    if (!this.run) return;
    const { g, w, h } = fit(this.canvas);
    Object.assign(this, { g, w, h });
    const n = frameCount(this.run);
    let [lo, hi] = [Infinity, 0];
    for (let f = 0; f < n; f++) {
      const p = at(this.run, f, Col.index);
      lo = Math.min(lo, p);
      hi = Math.max(hi, p);
    }
    const room = (hi - lo) * 0.06;
    this.lo = lo - room;
    this.hi = hi + room;
    this.line = new Path2D();
    for (let f = 0; f < n; f++) this.line.lineTo(this.px(f), this.py(at(this.run, f, Col.index)));
  }

  draw(frame: number) {
    if (!this.run) return;
    const { g, w, h, run } = this;
    g.clearRect(0, 0, w, h);
    g.font = `500 11.5px ${FONT}`;
    g.lineWidth = 1;
    g.textBaseline = "alphabetic";
    for (const v of ticks(this.lo / run.ticks, this.hi / run.ticks, 4)) {
      const y = Math.round(this.py(v * run.ticks)) + 0.5;
      g.strokeStyle = "rgba(20,24,28,.18)";
      g.beginPath();
      g.moveTo(PAD.left, y);
      g.lineTo(w - PAD.right, y);
      g.stroke();
      g.fillStyle = INK;
      g.fillText(roundPrice(v), 0, y + 4);
    }
    for (let f = 0; f < frameCount(run); f += 900) {
      g.fillText(clock(run, f, false), this.px(f) - (f ? 16 : 0), h - 6);
    }
    const you = run.lots.length - 1;
    const yours = run.liqPrice[you];
    if (run.lots[you] && yours > this.lo && yours < this.hi) {
      const y = this.py(yours);
      g.strokeStyle = CLOSING;
      g.lineWidth = 1.5;
      g.setLineDash([5, 4]);
      g.beginPath();
      g.moveTo(PAD.left, y);
      g.lineTo(w - PAD.right, y);
      g.stroke();
      g.setLineDash([]);
      g.fillStyle = INK;
      g.fillText("You're closed out here", PAD.left, y + (run.lots[you] > 0 ? 15 : -6));
    }
    const x = this.px(frame);
    g.lineJoin = "round";
    g.lineWidth = 1.5;
    g.strokeStyle = "rgba(20,24,28,.32)";
    g.stroke(this.line);
    g.save();
    g.beginPath();
    g.rect(0, 0, x, h);
    g.clip();
    g.strokeStyle = INK;
    g.lineWidth = 2.25;
    g.stroke(this.line);
    g.restore();
    g.fillStyle = INK;
    g.fillRect(x - 0.5, PAD.top, 1, h - PAD.top - PAD.bottom);
    target(g, x, this.py(at(run, Math.floor(frame), Col.index)), 7);
  }

  frameAt(px: number) {
    const f = ((px - PAD.left) / (this.w - PAD.left - PAD.right)) * (frameCount(this.run) - 1);
    return Math.min(frameCount(this.run) - 1, Math.max(0, f));
  }
}
