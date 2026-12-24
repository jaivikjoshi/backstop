//! Generates a random exchange and a random, hostile sequence of commands from one seed, and runs
//! them with every check switched on.

use crate::disk::Disk;
use crate::shadow::{after_risk_pass, Shadow};
use backstop_core::rng::Rng;
use backstop_core::*;

pub struct Failure {
    pub step: usize,
    pub what: String,
}

#[derive(Default, Clone, Copy)]
pub struct Tally {
    pub commands: u64,
    pub fills: u64,
    pub liquidations: u64,
    pub adl: u64,
    pub haircuts: u64,
    pub bad_debt_runs: u64,
    pub crashes: u64,
    pub commands_lost_unsynced: u64,
}

impl Tally {
    pub fn add(&mut self, o: &Tally) {
        self.commands += o.commands;
        self.fills += o.fills;
        self.liquidations += o.liquidations;
        self.adl += o.adl;
        self.haircuts += o.haircuts;
        self.bad_debt_runs += o.bad_debt_runs;
        self.crashes += o.crashes;
        self.commands_lost_unsynced += o.commands_lost_unsynced;
    }
}

pub fn config(rng: &mut Rng) -> Config {
    let initial = rng.range(80, 2_000);
    Config {
        accounts: rng.range(3, 24) as u32,
        max_ticks: 1 << rng.range(8, 14),
        tick_value: [1, 10, 100, 10_000][rng.below(4) as usize],
        initial_bps: initial,
        maint_bps: rng.range(initial / 4, initial - 1).max(1),
        fund_bps: rng.range(0, 2_000),
        taker_fee_ppm: rng.range(0, 1_000) * rng.range(0, 1),
        maker_fee_ppm: rng.range(0, 500) * rng.range(0, 1),
        liq_fee_ppm: rng.range(0, 20_000) * rng.range(0, 1),
        loss_rule: if rng.chance(1, 2) { LossRule::Adl } else { LossRule::Haircut },
        mark_book_bps: rng.range(0, 10_000) * rng.range(0, 1),
        mark_band_bps: rng.range(0, 3_000),
        unwind_slip_bps: rng.range(0, 1_000),
        unwind_div: rng.range(1, 40),
    }
}

/// Decides the next command by looking at public state, like a population of traders would.
struct Traffic {
    rng: Rng,
    price: i64,
    /// Order ids seen so far, live or not, so stale cancels happen too.
    ids: Vec<(AcctId, OrderId)>,
    /// How often the price gaps, out of 1000 mark updates.
    gappiness: u64,
}

impl Traffic {
    fn new(mut rng: Rng, cfg: &Config) -> Self {
        let price = rng.range(cfg.max_ticks as i64 / 4, cfg.max_ticks as i64 / 2);
        let gappiness = [0, 10, 100, 500][rng.below(4) as usize];
        Traffic { rng, price, ids: Vec::new(), gappiness }
    }

    fn next(&mut self, e: &Engine) -> Command {
        let cfg = e.config();
        let r = &mut self.rng;
        let acct = r.below(cfg.accounts as u64) as u32;
        let unit = e.mark().max(1) as i64 * cfg.tick_value;
        match r.below(100) {
            0..=7 => {
                let size = 1 << r.range(0, 10);
                let amount = unit * r.range(1, size);
                Command::Deposit { acct, amount: if r.chance(1, 200) { r.next() as i64 } else { amount } }
            }
            8..=11 => {
                let max = e.equity(acct).max(1);
                Command::Withdraw { acct, amount: r.range(1, max.saturating_add(max / 4)) }
            }
            12..=61 => {
                let side = if r.chance(1, 2) { Side::Bid } else { Side::Ask };
                let spread = r.range(-3, 12) * (1 + self.price / 500);
                let price = (self.price - side.sign() * spread).clamp(1, cfg.max_ticks as i64 - 1);
                // Around what the account's margin allows, sometimes well over.
                let afford = (e.equity(acct).max(0) as i128 * 10_000 / cfg.initial_bps as i128 / unit as i128) as i64;
                let qty = match r.below(200) {
                    0 => 0,
                    1 => r.next() as i64,
                    2 => MAX_POS,
                    3..=60 => afford.max(1),
                    _ => r.range(1, (afford / 2).max(1)),
                };
                Command::Place {
                    acct,
                    side,
                    price: if r.chance(1, 300) { r.next() as u32 } else { price as u32 },
                    qty,
                    tif: [Tif::Gtc, Tif::Gtc, Tif::Ioc, Tif::PostOnly][r.below(4) as usize],
                    reduce_only: r.chance(1, 12),
                }
            }
            62..=71 if !self.ids.is_empty() => {
                let (owner, id) = self.ids[r.below(self.ids.len() as u64) as usize];
                Command::Cancel { acct: if r.chance(1, 20) { acct } else { owner }, id }
            }
            62..=73 => Command::CancelAll { acct },
            74..=76 => Command::Funding { rate_ppm: r.range(-11_000, 11_000) as i32 },
            _ => {
                let step = if r.chance(self.gappiness, 1_000) { self.price * 6 / 10 } else { self.price / 200 };
                self.price = (self.price + r.range(-step, step)).clamp(1, cfg.max_ticks as i64 - 1);
                Command::Mark { index: if r.chance(1, 500) { r.next() as u32 } else { self.price as u32 } }
            }
        }
    }

    fn learn(&mut self, e: &Engine) {
        for ev in &e.events {
            if let Event::Rested { id, acct, .. } = *ev {
                if self.ids.len() < 256 {
                    self.ids.push((acct, id));
                } else {
                    let k = self.rng.below(256) as usize;
                    self.ids[k] = (acct, id);
                }
            }
        }
    }
}

/// One command, fully checked.
fn step(e: &mut Engine, shadow: &mut Shadow, cmd: Command, tally: &mut Tally) -> Result<(), String> {
    e.apply(cmd);
    tally.commands += 1;
    shadow.follow(cmd, e)?;
    e.check()?;
    if matches!(cmd, Command::Mark { .. } | Command::Funding { .. }) && !matches!(e.events.first(), Some(Event::Rejected(_))) {
        after_risk_pass(e)?;
    }
    Ok(())
}

/// Runs one seed. On failure also returns the commands that led there, for shrinking.
pub fn run(seed: u64, steps: usize) -> Result<Tally, (Failure, Config, Vec<Command>)> {
    let mut rng = Rng::new(seed);
    let cfg = config(&mut rng);
    let crash_odds = [0, 0, 5, 40][rng.below(4) as usize];
    let sync_odds = rng.range(1, 60) as u64;
    let mut faults = Rng::new(rng.next());
    let mut traffic = Traffic::new(Rng::new(rng.next()), &cfg);

    let mut tally = Tally::default();
    let mut engine = Engine::new(cfg.clone());
    let mut shadow = Shadow::new(&cfg);
    let mut disk = Disk::default();
    let mut done: Vec<Command> = Vec::with_capacity(steps);
    let mut hashes = vec![engine.state_hash()];
    let mut synced = 0;

    for n in 0..steps {
        // Everyone starts with some money and there is always a price.
        let cmd = match n as u32 {
            n if n < cfg.accounts => Command::Deposit { acct: n, amount: cfg.tick_value * traffic.price * traffic.rng.range(1, 400) },
            n if n == cfg.accounts => Command::Mark { index: traffic.price as u32 },
            _ => traffic.next(&engine),
        };
        let mut record = Vec::new();
        journal::append(&mut record, done.len() as u64, &cmd);
        disk.write(&record);
        done.push(cmd);
        if let Err(what) = step(&mut engine, &mut shadow, cmd, &mut tally) {
            return Err((Failure { step: n, what }, cfg, done));
        }
        hashes.push(engine.state_hash());
        traffic.learn(&engine);

        if faults.chance(1, sync_odds) {
            disk.sync();
            synced = done.len();
        }
        if faults.chance(crash_odds, 1_000) {
            tally.crashes += 1;
            count(&engine, &mut tally);
            let (cmds, good) = journal::recover(disk.crash(&mut faults));
            disk.truncate(good);
            let fail = |what: String| Err((Failure { step: n, what }, cfg.clone(), done.clone()));
            if cmds.len() < synced {
                return fail(format!("lost synced commands: {synced} written, {} recovered", cmds.len()));
            }
            if done.get(..cmds.len()) != Some(&cmds[..]) {
                return fail("recovered a command that was never issued".into());
            }
            engine = Engine::new(cfg.clone());
            shadow = Shadow::new(&cfg);
            for c in &cmds {
                engine.apply(*c);
                if let Err(what) = shadow.follow(*c, &engine) {
                    return fail(format!("replaying the journal: {what}"));
                }
            }
            if engine.state_hash() != hashes[cmds.len()] {
                return fail("recovered state differs from the state before the crash".into());
            }
            tally.commands_lost_unsynced += (done.len() - cmds.len()) as u64;
            // Anything counted before the crash was already tallied.
            uncount(&engine, &mut tally);
            hashes.truncate(cmds.len() + 1);
            synced = cmds.len();
            done = cmds;
        }
    }
    count(&engine, &mut tally);
    tally.bad_debt_runs = (engine.stats().worst_bad_debt > 0) as u64;
    Ok(tally)
}

fn count(e: &Engine, t: &mut Tally) {
    t.fills += e.stats().fills;
    t.liquidations += e.stats().liquidations;
    t.adl += e.stats().adl_events;
    t.haircuts += (e.stats().haircut_paid > 0) as u64;
}
fn uncount(e: &Engine, t: &mut Tally) {
    t.fills -= e.stats().fills;
    t.liquidations -= e.stats().liquidations;
    t.adl -= e.stats().adl_events;
    t.haircuts -= (e.stats().haircut_paid > 0) as u64;
}

/// Replays a fixed list of commands with every check on, for shrinking and repros.
pub fn replay(cfg: &Config, cmds: &[Command]) -> Result<(), Failure> {
    let mut e = Engine::new(cfg.clone());
    let mut shadow = Shadow::new(cfg);
    for (n, c) in cmds.iter().enumerate() {
        let mut t = Tally::default();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| step(&mut e, &mut shadow, *c, &mut t)));
        match r {
            Ok(Ok(())) => {}
            Ok(Err(what)) => return Err(Failure { step: n, what }),
            Err(_) => return Err(Failure { step: n, what: "panicked".into() }),
        }
    }
    Ok(())
}
