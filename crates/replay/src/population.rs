//! Ten thousand modelled traders. What's real: total open interest, how many accounts are long versus
//! short, and the prices people traded at earlier that day. What's assumed: how size and leverage are
//! spread between them, because no exchange publishes that.

use crate::tape::Tape;
use backstop_core::rng::Rng;
use backstop_core::Side;

pub const TRADERS: usize = 10_000;
/// Everything on the venue is the real market divided by this.
pub const SCALE: i64 = 100;

/// (leverage, share of accounts in percent). Assumed. Set so that BTC open interest falls about as much
/// as it really did that hour (-17%); ETH was not used, so it is a check on the choice.
pub const LEVERAGE: [(u32, u64); 9] =
    [(2, 42), (3, 26), (5, 17), (8, 4), (10, 4), (20, 4), (50, 1), (75, 1), (100, 1)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trader {
    pub side: Side,
    pub lots: i64,
    /// Index into `Tape::entries`.
    pub entry: usize,
    /// The leverage they'd use if the venue let them.
    pub wants: u32,
}

/// The same people every time: rules change what happens to them, never who they are.
pub fn traders(tape: &Tape) -> Vec<Trader> {
    let mut rng = Rng::new(0x0BAC_0570);
    let ratio = tape.long_short_ppm as u64;
    let longs = (TRADERS as u64 * ratio / (ratio + 1_000_000)) as usize;
    let mut all: Vec<Trader> = (0..TRADERS)
        .map(|i| {
            let side = if i < longs { Side::Bid } else { Side::Ask };
            let (wants, entry) = loop {
                let mut pick = rng.below(100);
                let wants = LEVERAGE.iter().find(|(_, p)| { let hit = pick < *p; pick = pick.wrapping_sub(*p); hit }).unwrap().0;
                let entry = rng.below(tape.entries.len() as u64) as usize;
                // Anyone already past 125x by the time we open would have been liquidated earlier in the day.
                if equity_ppm(tape, side, entry, wants) >= 8_000 {
                    break (wants, entry);
                }
            };
            // A few large accounts and many small ones: each doubling is half as likely.
            let doublings = (rng.next() | 1 << 9).trailing_zeros();
            Trader { side, lots: (1_000 + rng.below(1_000) as i64) << doublings, entry, wants }
        })
        .collect();
    let target = tape.open_interest as i64 / SCALE;
    for half in [0..longs, longs..TRADERS] {
        let weight: i64 = all[half.clone()].iter().map(|t| t.lots).sum();
        let mut given = 0;
        for t in &mut all[half.clone()] {
            t.lots = (t.lots as i128 * target as i128 / weight as i128).max(1) as i64;
            given += t.lots;
        }
        // Rounding leaves a few lots over or under; the largest account absorbs them.
        all[half].iter_mut().max_by_key(|t| t.lots).unwrap().lots += target - given;
    }
    all
}

/// What this group paid. Nobody enters below the opening price: those few trades are treated as made at it.
pub fn entry_price(tape: &Tape, entry: usize) -> u32 {
    tape.entries[entry].max(tape.open)
}

/// Equity as a share of position size at the opening price.
fn equity_ppm(tape: &Tape, side: Side, entry: usize, leverage: u32) -> i64 {
    let (entry, open) = (entry_price(tape, entry) as i64, tape.open as i64);
    (entry * 1_000_000 / leverage as i64 + side.sign() * (open - entry) * 1_000_000) / open
}
