//! `backstop bench`: how fast is one engine on one core?
//!
//! Commands are generated first and replayed into a fresh copy of the engine, so only the engine is
//! timed. Each result is the middle of five runs.

use backstop_core::rng::Rng;
use backstop_core::*;
use backstop_replay::{Params, Replay};
use std::hint::black_box;
use std::time::Instant;

const RUNS: usize = 5;

pub fn run() {
    let step = (0..1_000).map(|_| { let t = Instant::now(); loop { let d = t.elapsed().as_nanos(); if d > 0 { return d; } } }).min().unwrap();
    println!("One engine, one core. The clock can't see anything shorter than {step} ns.\n");

    let (engine, cmds) = order_flow(1_000_000);
    println!("Order flow: 1,000,000 commands (50% new orders, 40% cancels, 10% trades), 1,000 accounts");
    report(&engine, &cmds);

    let tape = crate::load("btc");
    let mut r = Replay::new(&tape, Params::default());
    let engine = r.engine.clone();
    r.log = Some(Vec::new());
    let log = r.run().log;
    println!("\nThe crash hour: {} commands, 10,000 accounts re-checked every 250 ms of market time", log.len());
    report(&engine, &log);

    println!("\nChecking 10,000 accounts for liquidation after a price change");
    let marks: Vec<Command> = (0..20_000u32).map(|i| Command::Mark { index: tape.open - i % 2 }).collect();
    report(&engine, &marks);
}

fn report(start: &Engine, cmds: &[Command]) {
    let mut whole: Vec<f64> = (0..RUNS)
        .map(|_| {
            let mut e = start.clone();
            let t = Instant::now();
            for c in cmds {
                e.apply(*c);
            }
            let s = t.elapsed().as_secs_f64();
            black_box(e.state_hash());
            s
        })
        .collect();
    whole.sort_by(f64::total_cmp);
    let s = whole[RUNS / 2];
    println!("  {:>10.2} million commands/s   {:.0} ns each on average", cmds.len() as f64 / s / 1e6, s * 1e9 / cmds.len() as f64);

    // Timed one at a time. Slower overall because reading the clock isn't free.
    let mut e = start.clone();
    let mut each: Vec<u64> = cmds.iter().map(|c| { let t = Instant::now(); e.apply(*c); t.elapsed().as_nanos() as u64 }).collect();
    each.sort_unstable();
    let at = |p: f64| each[((each.len() - 1) as f64 * p) as usize];
    println!("  one at a time: median {} ns, 99% under {} ns, 99.9% under {} ns, slowest {} µs", at(0.5), at(0.99), at(0.999), each[each.len() - 1] / 1_000);
}

/// A warm book and a realistic mix: most orders are cancelled, few trade.
fn order_flow(n: usize) -> (Engine, Vec<Command>) {
    const ACCOUNTS: u32 = 1_000;
    let mut e = Engine::new(Config { accounts: ACCOUNTS + 1, max_ticks: 1 << 17, ..Config::default() });
    for acct in 1..=ACCOUNTS {
        e.apply(Command::Deposit { acct, amount: 1_000_000_000_000 });
    }
    e.apply(Command::Mark { index: 60_000 });
    let mut rng = Rng::new(7);
    let mut live: Vec<(AcctId, OrderId)> = Vec::new();
    let quote = |rng: &mut Rng, tif: Tif| {
        let side = if rng.chance(1, 2) { Side::Bid } else { Side::Ask };
        // Sizes and distances are skewed: most orders are small and close to the price.
        let away = 1 + (rng.below(64) * rng.below(64) / 16) as i64;
        let price = if tif == Tif::Ioc { 60_000 + side.sign() * 40 } else { 60_000 - side.sign() * away };
        Command::Place { acct: 1 + rng.below(ACCOUNTS as u64) as u32, side, price: price as Price, qty: 1 + rng.below(20) as i64, tif, reduce_only: false }
    };
    let place = |e: &mut Engine, live: &mut Vec<(AcctId, OrderId)>, c: Command| {
        e.apply(c);
        for ev in &e.events {
            if let (Event::Rested { id, .. }, Command::Place { acct, .. }) = (ev, c) {
                live.push((acct, *id));
            }
        }
    };
    for _ in 0..50_000 {
        let c = quote(&mut rng, Tif::PostOnly);
        place(&mut e, &mut live, c);
    }
    let start = e.clone();
    let mut rejected = 0;
    let mut cmds = Vec::with_capacity(n);
    while cmds.len() < n {
        let c = match rng.below(100) {
            0..40 => loop {
                // Only cancel orders that are still there: a rejected cancel is cheap and would flatter us.
                let (acct, id) = live.swap_remove(rng.below(live.len() as u64) as usize);
                if e.book().get(id).is_some() {
                    break Command::Cancel { acct, id };
                }
            },
            40..90 => quote(&mut rng, Tif::PostOnly),
            _ => quote(&mut rng, Tif::Ioc),
        };
        place(&mut e, &mut live, c);
        rejected += e.events.iter().any(|ev| matches!(ev, Event::Rejected { .. })) as u32;
        cmds.push(c);
    }
    let s = e.stats();
    println!("(check: {rejected} rejected, {} trades, {} orders still resting, {} liquidations)", s.fills, live.iter().filter(|(_, id)| e.book().get(*id).is_some()).count(), s.liquidations);
    (start, cmds)
}
