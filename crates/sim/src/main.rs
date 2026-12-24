//! Tries to break the engine.
//!
//! ```text
//! sim                      one minute on every core
//! sim --minutes 480        an overnight run
//! sim --seed 1234          rerun one seed and shrink it if it fails
//! ```

#![allow(clippy::result_large_err)]

mod disk;
mod scenario;
mod shadow;
mod shrink;

use scenario::Tally;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn arg(name: &str) -> Option<u64> {
    let mut it = std::env::args();
    it.find(|a| a == name)?;
    Some(it.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| panic!("{name} needs a number")))
}

fn main() {
    let steps = arg("--steps").unwrap_or(2_000) as usize;
    std::panic::set_hook(Box::new(|_| {}));
    if let Some(seed) = arg("--seed") {
        std::process::exit(if one(seed, steps, true).is_ok() { 0 } else { 1 });
    }
    let limit = Duration::from_secs(arg("--seconds").unwrap_or(arg("--minutes").unwrap_or(1) * 60));
    let threads = arg("--threads").unwrap_or(std::thread::available_parallelism().map_or(4, |n| n.get() as u64));
    let next = AtomicU64::new(arg("--from").unwrap_or(1));
    let first = next.load(Relaxed);
    let stop = AtomicBool::new(false);
    let total = Mutex::new((0u64, Tally::default()));
    let bad = Mutex::new(Vec::new());
    let start = Instant::now();

    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while !stop.load(Relaxed) && start.elapsed() < limit {
                    let seed = next.fetch_add(1, Relaxed);
                    match one(seed, steps, false) {
                        Ok(t) => {
                            let mut g = total.lock().unwrap();
                            g.0 += 1;
                            g.1.add(&t);
                        }
                        Err(what) => {
                            println!("FAIL seed {seed}: {what}");
                            bad.lock().unwrap().push(seed);
                            if arg("--keep-going").is_none() {
                                stop.store(true, Relaxed);
                            }
                        }
                    }
                }
            });
        }
        s.spawn(|| {
            let mut last = Instant::now();
            while !stop.load(Relaxed) && start.elapsed() < limit {
                std::thread::sleep(Duration::from_millis(100));
                if last.elapsed() > Duration::from_secs(300) {
                    last = Instant::now();
                    let g = total.lock().unwrap();
                    println!("{}", line(start, g.0, &g.1));
                }
            }
        });
    });

    let g = total.lock().unwrap();
    println!("{}", line(start, g.0, &g.1));
    let bad = bad.lock().unwrap();
    if bad.is_empty() {
        println!("PASS seeds {first}..{}", first + g.0);
    } else {
        println!("\n{} failing seed(s). Smallest repro of the first:\n", bad.len());
        let _ = one(*bad.iter().min().unwrap(), steps, true);
        std::process::exit(1);
    }
}

fn line(start: Instant, runs: u64, t: &Tally) -> String {
    format!(
        "{:>6}s  runs {runs}  commands {}  fills {}  liquidations {}  adl {}  haircut runs {}  bad-debt runs {}  crashes {}  unsynced commands lost {}",
        start.elapsed().as_secs(), t.commands, t.fills, t.liquidations, t.adl, t.haircuts, t.bad_debt_runs,
        t.crashes, t.commands_lost_unsynced
    )
}

/// Runs one seed. With `explain`, prints the outcome and the shortest failing command list.
fn one(seed: u64, steps: usize, explain: bool) -> Result<Tally, String> {
    let r = std::panic::catch_unwind(|| scenario::run(seed, steps));
    let (failure, cfg, cmds) = match r {
        Ok(Ok(t)) => {
            if explain {
                println!("seed {seed} passes\n{}", line(Instant::now(), 1, &t));
            }
            return Ok(t);
        }
        Ok(Err(x)) => x,
        Err(p) => {
            let what = p.downcast_ref::<String>().cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            // Rebuild the command list by rerunning with fewer steps until it stops panicking.
            let mut lo = 0;
            let mut hi = steps;
            while lo + 1 < hi {
                let mid = (lo + hi) / 2;
                if std::panic::catch_unwind(|| scenario::run(seed, mid)).is_err() { hi = mid } else { lo = mid }
            }
            if explain {
                println!("seed {seed} panics at step {}: {what}", hi - 1);
            }
            return Err(format!("panic at step {}: {what}", hi - 1));
        }
    };
    if explain {
        println!("seed {seed} fails at step {}: {}\n", failure.step, failure.what);
        match shrink::shrink(&cfg, cmds) {
            Some((small, f)) => {
                println!("{cfg:#?}\n\n{} commands:", small.len());
                for c in &small {
                    println!("  {c:?}");
                }
                println!("\n  => {}", f.what);
            }
            None => println!("(only fails with the crash and restart included, so it can't be shrunk)"),
        }
    }
    Err(failure.what)
}
