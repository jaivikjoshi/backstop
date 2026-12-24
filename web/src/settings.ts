// Rules, their allowed stops, and the shareable address that carries them.
import type { Rules, Settings, You } from "./types";

export const STOPS = {
  cap: [3, 5, 10, 20, 50, 125],
  fund: [0, 100_000, 250_000, 500_000, 1_000_000, 5_000_000],
  liquidity: [5, 10, 25, 50, 100, 200],
} as const;
export const MARGIN = { min: 10, max: 100_000 };
export const DEFAULT: Rules = { cap: 125, fund: 1_000_000, loss: "adl", liquidity: 100 };

export const PRESETS: { name: string; rules: Rules }[] = [
  { name: "Default", rules: DEFAULT },
  { name: "No insurance fund", rules: { ...DEFAULT, fund: 0 } },
  { name: "Nobody left to buy", rules: { ...DEFAULT, fund: 0, liquidity: 5 } },
  { name: "5x cap", rules: { ...DEFAULT, cap: 5 } },
  { name: "3x cap", rules: { ...DEFAULT, cap: 3 } },
];

export const sameRules = (a: Rules, b: Rules) =>
  a.cap === b.cap && a.fund === b.fund && a.loss === b.loss && a.liquidity === b.liquidity;

const nearest = (stops: readonly number[], v: number, fallback: number) =>
  Number.isFinite(v) ? stops.reduce((best, s) => (Math.abs(s - v) < Math.abs(best - v) ? s : best)) : fallback;
const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, Math.round(v)));

export function cleanYou(you: You, cap: number): You {
  return {
    side: you.side,
    leverage: clamp(you.leverage || 1, 1, cap),
    margin: clamp(you.margin || MARGIN.min, MARGIN.min, MARGIN.max),
  };
}

export function toHash({ market, rules, you }: Settings): string {
  const parts = [market as string];
  if (rules.cap !== DEFAULT.cap) parts.push(`cap=${rules.cap}`);
  if (rules.fund !== DEFAULT.fund) parts.push(`fund=${rules.fund}`);
  if (rules.loss !== DEFAULT.loss) parts.push(`loss=${rules.loss}`);
  if (rules.liquidity !== DEFAULT.liquidity) parts.push(`buyers=${rules.liquidity}`);
  if (you) parts.push(`you=${you.side}:${you.leverage}:${you.margin}`);
  return "#" + parts.join("&");
}

/** Anything unreadable falls back to the default rather than failing. */
export function fromHash(hash: string): Settings {
  const [market, ...rest] = hash.replace(/^#/, "").split("&");
  const got = new Map(rest.map((p) => p.split("=", 2) as [string, string]));
  const num = (key: string) => (got.has(key) ? Number(got.get(key)) : NaN);
  const rules: Rules = {
    cap: nearest(STOPS.cap, num("cap"), DEFAULT.cap),
    fund: nearest(STOPS.fund, num("fund"), DEFAULT.fund),
    loss: got.get("loss") === "haircut" ? "haircut" : "adl",
    liquidity: nearest(STOPS.liquidity, num("buyers"), DEFAULT.liquidity),
  };
  const [side, leverage, margin] = (got.get("you") ?? "").split(":");
  const you = side === "long" || side === "short" ? cleanYou({ side, leverage: Number(leverage), margin: Number(margin) }, rules.cap) : null;
  return { market: market === "eth" ? "eth" : "btc", rules, you };
}
