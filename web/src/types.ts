export type Market = "btc" | "eth";
export type Rules = { cap: number; fund: number; loss: "adl" | "haircut"; liquidity: number };
export type You = { side: "long" | "short"; leverage: number; margin: number };
export type Settings = { market: Market; rules: Rules; you: You | null };
export type Request = Settings & { id: number };

export type Run = {
  market: Market;
  ms: number;
  hash: string;
  commands: number;
  /** Price ticks per dollar. */
  ticks: number;
  /** Unix seconds of the first frame. */
  start: number;
  /** Real open interest at the start and end of the hour, in 0.001 coins. */
  realOi: [number, number];
  /** `COLUMNS` values per second. */
  frames: Int32Array;
  /** Per trader, you last: positive is long. */
  lots: Int32Array;
  leverage: Int32Array;
  liqPrice: Int32Array;
  /** Frame it happened, or -1. */
  closedAt: Int32Array;
  forcedAt: Int32Array;
  before: Int32Array;
  after: Int32Array;
};
export type Reply = ({ id: number; ok: true } & Run) | { id: number; ok: false; error: string };

export const COLUMNS = 15;
/** Same order as `Col` in crates/replay/src/lib.rs. */
export const Col = {
  index: 0, mark: 1, bid: 2, ask: 3, closed: 4, forced: 5, lots: 6, viaBook: 7, viaFund: 8, viaWinners: 9,
  fundUsd: 10, fundLots: 11, openInterest: 12, taken: 13, debt: 14,
} as const;

export const at = (r: Run, frame: number, col: number) => r.frames[frame * COLUMNS + col];
export const last = (r: Run, col: number) => r.frames[r.frames.length - COLUMNS + col];
export const frameCount = (r: Run) => r.frames.length / COLUMNS;
