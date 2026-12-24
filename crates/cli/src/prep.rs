//! Turns a day of Binance's public files into the small tape the replay reads.

use backstop_replay::tape::{Depth, Step, Tape, LADDER, QUANTILES};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

const DAY: &str = "2025-10-10";
const DAY_MS: u64 = 1_760_054_400_000;
/// 20:45 UTC, five minutes before the first leg down.
const FROM_MS: u64 = DAY_MS + (20 * 60 + 45) * 60_000;
const MINUTES: u64 = 60;
const STEP_MS: u64 = 250;

#[allow(clippy::zombie_processes)] // waited for below, once its output runs out
fn rows(symbol: &str, kind: &str) -> impl Iterator<Item = String> {
    let path = format!("data/raw/{symbol}-{kind}-{DAY}.zip");
    let mut child = Command::new("unzip").args(["-p", &path]).stdout(Stdio::piped()).spawn().expect("unzip");
    let mut lines = BufReader::with_capacity(1 << 20, child.stdout.take().unwrap()).lines().map(|l| l.unwrap()).skip(1);
    std::iter::from_fn(move || {
        let line = lines.next();
        if line.is_none() {
            // A truncated or missing file must not pass for a quiet day.
            assert!(child.wait().unwrap().success(), "couldn't read {path}");
        }
        line
    })
}

/// "121579.4" with scale 10 becomes 1215794, exactly. Extra decimals must be zeros.
pub fn fixed(text: &str, scale: u64) -> u64 {
    let (whole, frac) = text.split_once('.').unwrap_or((text, ""));
    let digits = scale.ilog10() as usize;
    let (keep, rest) = frac.split_at(frac.len().min(digits));
    assert!(rest.bytes().all(|b| b == b'0'), "{text} is finer than 1/{scale}");
    let frac: u64 = if keep.is_empty() { 0 } else { keep.parse().unwrap() };
    whole.parse::<u64>().unwrap() * scale + frac * 10u64.pow((digits - keep.len()) as u32)
}

/// Milliseconds since midnight from "2025-10-10 21:13:31".
fn clock(ts: &str) -> u64 {
    let f: Vec<u64> = ts[11..].split(':').map(|x| x.parse().unwrap()).collect();
    ((f[0] * 60 + f[1]) * 60 + f[2]) * 1_000
}

pub fn run() {
    std::thread::scope(|s| {
        s.spawn(|| market("BTCUSDT", "btc", 10));
        s.spawn(|| market("ETHUSDT", "eth", 100));
    });
}

/// Undoes the damage of a stuck order in Binance's depth file.
///
/// The file gives asks within 1..5% of the midpoint. From mid-afternoon a ghost bid (BTC 121,363)
/// sat above the real market, so that midpoint was halfway to the ghost and "within 1%" reached
/// 3% to 11% above the real price. scripts/check-depth.py tests this explanation. The band edges are therefore known prices, and the average price
/// inside the first band says how its size is spread. We fit `size within x = q * (x / edge)^a`,
/// whose average distance is `edge * a / (a + 1)`, and read off the true distances.
fn decode(ghost: f64, price: f64, asks: &[(f64, f64); 5]) -> Depth {
    let mid = (ghost.max(price) + price) / 2.0;
    let edge = |k: usize| mid * (1.0 + (k + 1) as f64 / 100.0) / price - 1.0;
    let (q, usd) = asks[0];
    let mean = (usd / q / price - 1.0).max(1e-4);
    let a = if mean < edge(0) { (mean / (edge(0) - mean)).clamp(0.5, 4.0) } else { 4.0 };
    LADDER.map(|ppm| {
        let x = ppm as f64 / 1e6;
        let coins = match (0..5).find(|k| x <= edge(*k)) {
            Some(0) => q * (x / edge(0)).powf(a),
            Some(k) => asks[k - 1].0 + (asks[k].0 - asks[k - 1].0) * (x - edge(k - 1)) / (edge(k) - edge(k - 1)),
            None => asks[4].0,
        };
        (coins * 1_000.0).round() as u32
    })
}

fn market(symbol: &str, name: &str, ticks: u64) {
    let steps = (MINUTES * 60_000 / STEP_MS) as usize;
    let mut buckets = vec![Step::default(); steps];
    let mut before: BTreeMap<u32, u64> = BTreeMap::new();
    let (mut open, mut trades, mut raw, mut low) = (0, 0u64, 0u64, u32::MAX);
    for row in rows(symbol, "aggTrades") {
        let f: Vec<&str> = row.split(',').collect();
        let (price, lots, t) = (fixed(f[1], ticks) as u32, fixed(f[2], 1_000), f[5].parse::<u64>().unwrap());
        if t < FROM_MS {
            open = price;
            *before.entry(price).or_default() += lots;
        } else if let Some(b) = buckets.get_mut(((t - FROM_MS) / STEP_MS) as usize) {
            b.price = price;
            // "is_buyer_maker" means the aggressive side sold.
            *(if f[6] == "true" { &mut b.sell } else { &mut b.buy }) += lots as u32;
            trades += 1;
            raw += lots;
            low = low.min(price);
        }
    }
    let mut last = open;
    for b in &mut buckets {
        if b.price == 0 {
            b.price = last;
        }
        last = b.price;
    }
    assert_eq!(raw, buckets.iter().map(|b| b.buy as u64 + b.sell as u64).sum::<u64>(), "volume lost in bucketing");

    let total: u64 = before.values().sum();
    let (mut seen, mut entries) = (0, Vec::new());
    for (price, lots) in &before {
        seen += lots;
        while entries.len() < QUANTILES && seen * 2 * QUANTILES as u64 >= total * (2 * entries.len() as u64 + 1) {
            entries.push(*price);
        }
    }

    let mut books: BTreeMap<u64, [(f64, f64); 5]> = BTreeMap::new();
    let mut ghost = 0.0;
    for row in rows(symbol, "bookDepth") {
        let f: Vec<&str> = row.split(',').collect();
        let (t, pct) = (clock(f[0]), f[1].parse::<f64>().unwrap());
        let (lots, usd) = (f[2].parse::<f64>().unwrap(), f[3].parse::<f64>().unwrap());
        if pct == -1.0 {
            ghost = usd / lots; // the last row of the day, when only the stuck order is left
        } else if pct >= 1.0 {
            books.entry(t).or_default()[pct as usize - 1] = (lots, usd);
        }
    }
    let from = FROM_MS - DAY_MS;
    let (mut inside, mut bands) = (0, 0);
    let mut depth: Vec<(u32, Depth)> = Vec::new();
    for (t, asks) in books.range(from.saturating_sub(40_000)..from + MINUTES * 60_000) {
        let at = (t.saturating_sub(from) / STEP_MS) as usize;
        let near = &buckets[at.saturating_sub(8)..(at + 9).min(steps)];
        let usd = |b: &Step| b.price as f64 / ticks as f64;
        let (lo, hi) = near.iter().map(usd).fold((f64::MAX, 0.0), |(l, h), p| (p.min(l), p.max(h)));
        for k in 1..5 {
            let avg = (asks[k].1 - asks[k - 1].1) / (asks[k].0 - asks[k - 1].0);
            let edge = |price: f64, k: usize| (ghost + price) / 2.0 * (1.0 + k as f64 / 100.0);
            inside += (edge(lo, k) <= avg && avg <= edge(hi, k + 1)) as u32;
            bands += 1;
        }
        depth.push((at as u32, decode(ghost, usd(&buckets[at]), asks)));
    }
    // A snapshot taken mid-plunge can catch a momentarily empty book. Take the middle of three.
    let rough = depth.clone();
    for i in 1..depth.len() - 1 {
        for k in 0..LADDER.len() {
            let mut three = [rough[i - 1].1[k], rough[i].1[k], rough[i + 1].1[k]];
            three.sort_unstable();
            depth[i].1[k] = three[1];
        }
    }
    assert!(depth.iter().all(|(_, d)| d.is_sorted()), "depth should grow with distance");
    assert!(inside * 100 >= bands * 80, "{symbol}: the stuck-order explanation no longer fits: {inside}/{bands}");

    let mut interest = BTreeMap::new();
    let mut ratio = BTreeMap::new();
    for row in rows(symbol, "metrics") {
        let f: Vec<&str> = row.split(',').collect();
        let t = clock(f[0]);
        if (from..=from + MINUTES * 60_000).contains(&t) {
            interest.insert(((t - from) / STEP_MS) as u32, (f[2].parse::<f64>().unwrap() * 1_000.0).round() as u32);
            ratio.insert(t, (f[6].parse::<f64>().unwrap() * 1e6) as u32);
        }
    }
    let tape = Tape {
        step_ms: STEP_MS as u32,
        start_s: (FROM_MS / 1_000) as u32,
        ticks_per_usd: ticks as u32,
        open,
        open_interest: *interest.values().next().unwrap(),
        long_short_ppm: *ratio.values().next().unwrap(),
        entries,
        depth,
        interest: interest.into_iter().collect(),
        steps: buckets,
    };
    let bytes = tape.to_bytes();
    assert_eq!(Tape::parse(&bytes).as_ref(), Some(&tape));
    std::fs::create_dir_all("web/public").unwrap();
    std::fs::write(format!("web/public/tape-{name}.bin"), &bytes).unwrap();
    println!(
        "{name}: {trades} trades, {:.0} coins in the window; opens {:.2}, low {:.2} (lowest 250 ms close {:.2}); {} depth rows, ghost bid at {ghost:.0}, {inside}/{bands} bands explained, 1% depth {:.0} -> {:.0} coins; {} KB",
        raw as f64 / 1e3, open as f64 / ticks as f64, low as f64 / ticks as f64,
        tape.steps.iter().map(|s| s.price).min().unwrap() as f64 / ticks as f64, tape.depth.len(),
        tape.depth[0].1[14] as f64 / 1e3, tape.depth.iter().map(|d| d.1[14]).min().unwrap() as f64 / 1e3, bytes.len() / 1024
    );
}

#[test]
fn decimals_are_exact() {
    assert_eq!(fixed("121579.4", 10), 1_215_794);
    assert_eq!(fixed("0.001", 1_000), 1);
    assert_eq!(fixed("4365.830", 100), 436_583);
    assert_eq!(fixed("7", 100), 700);
}
