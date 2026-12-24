// Ten thousand dots, one per trader, ranked by the price that closes them out. Shorts sit above the
// price and longs below it, most fragile nearest the middle, so a falling price eats downward.
import { CLOSING, fit, FONT, INK, SHORT, target, YELLOW, YELLOW_DEEP } from "./draw";
import { roundPrice } from "./format";
import type { Run } from "./types";

const GAP = 30;
/** How long a dot stays red after it's closed out, in seconds of market time. */
const FRESH = 45;
const enum State { Long, Short, Closing, Closed, Forced }

export class Field {
  private run!: Run;
  /** Trader index by place in the crowd: nearest to the price first. */
  private longs: number[] = [];
  private shorts: number[] = [];
  private x!: Float32Array;
  private y!: Float32Array;
  private drawn!: Int8Array;
  private pitch = 6;
  private cols = 1;
  private top = 0;
  private width = 0;
  private g!: CanvasRenderingContext2D;
  private over!: CanvasRenderingContext2D;
  private frame = 0;
  private hover = -1;

  constructor(private base: HTMLCanvasElement, private overlay: HTMLCanvasElement) {}

  /** You are the last entry in every per-trader array. */
  private get you() { return this.run.lots.length - 1; }

  setRun(run: Run) {
    this.run = run;
    const reach = (i: number) => run.liqPrice[i] || Infinity;
    this.longs = [];
    this.shorts = [];
    run.lots.forEach((lots, i) => { if (lots) (lots > 0 ? this.longs : this.shorts).push(i); });
    this.longs.sort((a, b) => run.liqPrice[b] - run.liqPrice[a] || a - b);
    this.shorts.sort((a, b) => reach(a) - reach(b) || a - b);
    this.resize();
  }

  resize() {
    if (!this.run) return;
    const { g, w, h, dpr } = fit(this.base);
    this.g = g;
    this.over = fit(this.overlay).g;
    const labels = w < 480 ? 54 : 60;
    const rows = (pitch: number) => {
      const cols = Math.floor((w - labels) / pitch);
      return Math.ceil(this.longs.length / cols) + Math.ceil(this.shorts.length / cols);
    };
    let pitch = 12;
    while (pitch > 2 && rows(pitch) * pitch + GAP > h) pitch -= 1 / dpr;
    this.pitch = pitch;
    this.cols = Math.floor((w - labels) / pitch);
    this.width = this.cols * pitch;
    const shortRows = Math.ceil(this.shorts.length / this.cols);
    this.top = shortRows * pitch;
    const n = this.run.lots.length;
    this.x = new Float32Array(n);
    this.y = new Float32Array(n);
    this.drawn = new Int8Array(n).fill(-1);
    const place = (i: number, k: number, row: (r: number) => number) => {
      this.x[i] = ((k % this.cols) + 0.5) * pitch;
      this.y[i] = row(Math.floor(k / this.cols));
    };
    this.longs.forEach((i, k) => place(i, k, (r) => this.top + GAP + (r + 0.5) * pitch));
    this.shorts.forEach((i, k) => place(i, k, (r) => this.top - (r + 0.5) * pitch));
    g.fillStyle = YELLOW;
    g.fillRect(0, 0, w, h);
    this.scale(w, h);
    this.draw(this.frame);
  }

  /** Labels the crowd with the prices that would reach it. */
  private scale(w: number, h: number) {
    const { g, run } = this;
    g.font = `500 11.5px ${FONT}`;
    g.fillStyle = INK;
    g.textBaseline = "middle";
    const open = run.frames[0] / run.ticks;
    const step = open > 10_000 ? 5_000 : 250;
    const put = (list: number[], side: 1 | -1, edge: number) => {
      let free = edge + side * 9;
      for (let p = (side > 0 ? Math.floor(open / step) : Math.ceil(open / step)) * step, tries = 0; tries < 60 && p > 0; p -= side * step, tries++) {
        const past = list.findIndex((i) => side > 0 ? run.liqPrice[i] < p * run.ticks : (run.liqPrice[i] || Infinity) > p * run.ticks);
        if (past < 0) break;
        const y = edge + side * (Math.floor(past / this.cols) + 0.5) * this.pitch;
        if ((y - free) * side < 0 || y < 7 || y > h - 7) continue;
        g.fillRect(this.width + 2, y - 0.5, 5, 1);
        g.fillText(w < 480 ? `$${p / 1000}K` : roundPrice(p), this.width + 10, y);
        free = y + side * 22;
      }
    };
    put(this.longs, 1, this.top + GAP);
    put(this.shorts, -1, this.top);
  }

  private state(i: number, frame: number): State {
    const { closedAt, forcedAt, lots } = this.run;
    if (closedAt[i] >= 0 && closedAt[i] <= frame) return frame - closedAt[i] < FRESH ? State.Closing : State.Closed;
    if (forcedAt[i] >= 0 && forcedAt[i] <= frame) return State.Forced;
    return lots[i] > 0 ? State.Long : State.Short;
  }

  draw(frame: number) {
    if (!this.run) return;
    this.frame = frame;
    const { g, pitch, drawn, x, y, you } = this;
    const r = pitch * 0.37;
    const todo: number[][] = [[], [], [], [], []];
    for (let i = 0; i < drawn.length; i++) {
      if (!this.run.lots[i] || i === you) continue;
      const s = this.state(i, frame);
      if (s === drawn[i]) continue;
      g.fillStyle = YELLOW;
      g.fillRect(x[i] - pitch / 2, y[i] - pitch / 2, pitch, pitch);
      drawn[i] = s;
      todo[s].push(i);
    }
    const looks: [string, number][] = [[INK, r], [SHORT, r], [CLOSING, r * 1.2], [YELLOW_DEEP, r * 0.7], ["#fff", r]];
    todo.forEach((list, s) => {
      if (!list.length) return;
      const [color, radius] = looks[s];
      g.beginPath();
      for (const i of list) {
        g.moveTo(x[i] + radius, y[i]);
        g.arc(x[i], y[i], radius, 0, Math.PI * 2);
      }
      g.fillStyle = color;
      g.fill();
      if (s === State.Forced) {
        g.lineWidth = Math.max(0.7, pitch * 0.13);
        g.strokeStyle = INK;
        g.stroke();
      }
    });
    this.drawOver();
  }

  private drawOver() {
    const { over: g, overlay, run, pitch, cols, you } = this;
    g.clearRect(0, 0, overlay.clientWidth, overlay.clientHeight);
    // The front: everyone above this line on the long side has been reached.
    let gone = 0;
    while (gone < this.longs.length && run.closedAt[this.longs[gone]] >= 0 && run.closedAt[this.longs[gone]] <= this.frame) gone++;
    const y = this.top + GAP + Math.floor(gone / cols) * pitch;
    const x = (gone % cols) * pitch;
    g.beginPath();
    g.moveTo(0, y + (x ? pitch : 0));
    g.lineTo(x, y + (x ? pitch : 0));
    g.lineTo(x, y);
    g.lineTo(this.width, y);
    g.strokeStyle = INK;
    g.lineWidth = 1.5;
    g.stroke();
    if (this.hover >= 0) {
      g.beginPath();
      g.arc(this.x[this.hover], this.y[this.hover], pitch * 0.5 + 3, 0, Math.PI * 2);
      g.lineWidth = 2;
      g.stroke();
    }
    if (run.lots[you]) {
      const [cx, cy] = [Math.max(11, Math.min(this.width - 11, this.x[you])), this.y[you]];
      target(g, cx, cy, 8);
      const out = run.closedAt[you] >= 0 && run.closedAt[you] <= this.frame;
      const label = out ? "You, closed out" : "You";
      g.font = `700 13px ${FONT}`;
      const wide = g.measureText(label).width + 12;
      const left = cx + 14 + wide > this.width ? cx - 14 - wide : cx + 14;
      g.fillStyle = INK;
      g.fillRect(left, cy - 10, wide, 20);
      g.fillStyle = "#fff";
      g.textBaseline = "middle";
      g.fillText(label, left + 6, cy + 0.5);
    }
  }

  /** Where the text between the two crowds goes, in CSS pixels from the top. */
  get gapTop() { return this.top; }

  /** The trader under a point, or -1. */
  hit(px: number, py: number): number {
    if (!this.run || px >= this.width) return -1;
    const below = py - this.top - GAP;
    const above = this.top - py;
    const [list, d] = below >= 0 ? [this.longs, below] : above >= 0 ? [this.shorts, above] : [[], 0];
    return list[Math.floor(d / this.pitch) * this.cols + Math.floor(px / this.pitch)] ?? -1;
  }

  point(i: number) {
    if (i === this.hover) return;
    this.hover = i;
    this.drawOver();
  }

  placeOf(i: number) { return { x: this.x[i], y: this.y[i] }; }
}
