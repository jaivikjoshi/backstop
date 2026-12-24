//! Runs October 10, 2025 through the engine at 1:100 scale, under whatever rules you choose.
//!
//! Each 250 ms step: market makers requote around the real price, offering the real standing depth
//! plus whatever really traded in that quarter second (it must have been there to trade against).
//! The engine marks everyone and liquidates, then the rest of the real aggressive volume trades.
//! Forced orders stand in for real ones lot for lot, so the venue never sees more selling than the
//! real market did until liquidations alone exceed it.

pub mod population;
pub mod tape;

use backstop_core::*;
use population::{entry_price, traders, Trader, SCALE, TRADERS};
use tape::{Depth, Tape, LADDER};

pub const YOU: AcctId = 1;
const MAKER: AcctId = 2;
const FLOW: AcctId = 3;
/// First modelled trader.
pub const FIRST: AcctId = 4;
pub const NEVER: u32 = u32::MAX;
/// Steps per recorded frame: one frame a second.
pub const FRAME: usize = 4;

/// Share of a quote's full size that comes back every step after being hit. Assumed: 5 s to refill.
const REFILL_BPS: i64 = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Params {
    pub max_leverage: u32,
    pub fund_usd: i64,
    pub loss_rule: LossRule,
    /// How much there is to trade against per dollar of open interest, as a percentage of Binance's.
    pub liquidity_pct: u32,
    pub you: Option<You>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct You {
    pub side: Side,
    pub leverage: u32,
    pub margin_usd: i64,
}

impl Default for Params {
    fn default() -> Self {
        Params { max_leverage: 125, fund_usd: 1_000_000, loss_rule: LossRule::Adl, liquidity_pct: 100, you: None }
    }
}

/// One row per second.
pub const COLUMNS: usize = 15;
#[repr(usize)]
enum Col { Index, Mark, Bid, Ask, Liquidated, Deleveraged, LiqLots, LiqBook, LiqFund, LiqAdl, FundUsd, FundLots, OiLots, TakenUsd, DebtUsd }

pub struct Outcome {
    /// `COLUMNS` values per frame, row-major.
    pub frames: Vec<i32>,
    /// Per account from `FIRST`, plus you at the end: +lots long or -lots short at the open.
    pub lots: Vec<i32>,
    pub leverage: Vec<u32>,
    pub liq_price: Vec<u32>,
    /// Frame of liquidation, and of the first forced close of a winner. `NEVER` if it didn't happen.
    pub liquidated_at: Vec<u32>,
    pub deleveraged_at: Vec<u32>,
    pub equity_start: Vec<i32>,
    pub equity_end: Vec<i32>,
    pub commands: u64,
    pub hash: u64,
    pub stats: Stats,
    /// Every command, if `Replay::log` was set.
    pub log: Vec<Command>,
}

pub struct Replay<'a> {
    tape: &'a Tape,
    params: Params,
    pub engine: Engine,
    quotes: [[Option<OrderId>; LADDER.len()]; 2],
    left: [[i64; LADDER.len()]; 2],
    /// Real volume not yet replayed (below one scaled lot), and forced volume that already stood in for it.
    carry: [i64; 2],
    forced: [i64; 2],
    taken: Cash,
    liquidated_at: Vec<u32>,
    deleveraged_at: Vec<u32>,
    commands: u64,
    /// Set before `run` to keep a copy of every command, for benchmarks.
    pub log: Option<Vec<Command>>,
}

fn s(side: Side) -> usize {
    (side == Side::Ask) as usize
}

impl<'a> Replay<'a> {
    pub fn new(tape: &'a Tape, params: Params) -> Self {
        let lev = params.max_leverage.clamp(1, 125) as i64;
        let highest = tape.entries.iter().chain([&tape.open]).chain(tape.steps.iter().map(|s| &s.price)).max().unwrap();
        // Lots are 0.001 coins, so a tick-lot is worth $0.001 / ticks_per_usd.
        let tick_value = 1_000 / tape.ticks_per_usd as i64;
        let initial_bps = 10_000 / lev;
        let engine = Engine::new(Config {
            accounts: FIRST + TRADERS as u32,
            max_ticks: (highest * 5 / 4).next_power_of_two(),
            tick_value,
            initial_bps,
            maint_bps: initial_bps / 2,
            fund_bps: 1_000,
            taker_fee_ppm: 0,
            maker_fee_ppm: 0,
            liq_fee_ppm: 5_000,
            loss_rule: params.loss_rule,
            mark_book_bps: 0,
            mark_band_bps: 1_000,
            unwind_slip_bps: 50,
            unwind_div: 40,
        });
        let n = FIRST as usize + TRADERS;
        let mut r = Replay {
            tape, params, engine,
            quotes: [[None; LADDER.len()]; 2],
            left: [[0; LADDER.len()]; 2],
            carry: [0; 2],
            forced: [0; 2],
            taken: 0,
            liquidated_at: vec![NEVER; n],
            deleveraged_at: vec![NEVER; n],
            commands: 0,
            log: None,
        };
        r.open_positions(&traders(tape));
        r
    }

    fn send(&mut self, c: Command) {
        self.commands += 1;
        if let Some(log) = &mut self.log {
            log.push(c);
        }
        self.engine.apply(c);
    }
    fn trade(&mut self, acct: AcctId, side: Side, price: Price, qty: i64, tif: Tif) {
        if qty > 0 {
            self.send(Command::Place { acct, side, price, qty, tif, reduce_only: false });
        }
    }

    /// Everyone opens at a price that really traded earlier in the day, with the margin their leverage
    /// calls for. Prices are visited from high to low so nobody is marked beyond the opening price.
    fn open_positions(&mut self, people: &[Trader]) {
        let tape = self.tape;
        let tick = self.engine.config().tick_value;
        let maint = self.engine.config().maint_bps as i128;
        let cap = self.params.max_leverage.clamp(1, 125) as i64;
        let usd = |x: i64| x * 1_000_000;
        self.send(Command::Deposit { acct: MAKER, amount: usd(2_000_000_000) });
        self.send(Command::Deposit { acct: FLOW, amount: usd(2_000_000_000) });
        for k in (0..tape.entries.len()).rev() {
            let price = entry_price(tape, k);
            self.send(Command::Mark { index: price });
            let here = |side: Side| people.iter().enumerate().filter(move |(_, t)| t.entry == k && t.side == side);
            for (i, t) in here(Side::Bid).chain(here(Side::Ask)) {
                let margin = t.lots * price as i64 * tick / (t.wants as i64).min(cap) + 1;
                // Under stricter rules some would already have been margin-called today. They paid up
                // and start the hour a quarter above maintenance.
                let moved = t.side.sign() * t.lots * (tape.open as i64 - price as i64) * tick;
                let floor = (t.lots as i128 * tape.open as i128 * tick as i128 * maint * 5 / 40_000) as i64;
                self.send(Command::Deposit { acct: FIRST + i as u32, amount: margin.max(floor - moved) });
            }
            let net: i64 = here(Side::Bid).chain(here(Side::Ask)).map(|(_, t)| t.side.sign() * t.lots).sum();
            // Makers take the other side of whatever doesn't pair off at this price.
            self.trade(MAKER, Side::Ask, price, net, Tif::Gtc);
            for (i, t) in here(Side::Ask) {
                self.trade(FIRST + i as u32, Side::Ask, price, t.lots, Tif::Gtc);
            }
            self.trade(MAKER, Side::Bid, price, -net, Tif::Ioc);
            for (i, t) in here(Side::Bid) {
                self.trade(FIRST + i as u32, Side::Bid, price, t.lots, Tif::Ioc);
            }
        }
        self.send(Command::Mark { index: tape.open });
        if self.params.fund_usd > 0 {
            self.send(Command::Deposit { acct: FUND, amount: usd(self.params.fund_usd) });
        }
        if let Some(you) = self.params.you.clone() {
            let margin = usd(you.margin_usd.clamp(1, 10_000_000));
            let lots = margin * (you.leverage as i64).clamp(1, cap) / (tape.open as i64 * tick);
            self.send(Command::Deposit { acct: YOU, amount: margin });
            self.trade(MAKER, you.side.opposite(), tape.open, lots, Tif::Gtc);
            self.trade(YOU, you.side, tape.open, lots, Tif::Ioc);
        }
    }

    fn requote(&mut self, price: Price, row: &Depth, traded: [i64; 2], fresh: bool) {
        self.note_quotes();
        self.send(Command::CancelAll { acct: MAKER });
        // What real sellers hit were bids, and the other way round.
        self.trade(MAKER, Side::Bid, price - 1, traded[s(Side::Ask)], Tif::PostOnly);
        self.trade(MAKER, Side::Ask, price + 1, traded[s(Side::Bid)], Tif::PostOnly);
        let mut inner = 0;
        for (k, off) in LADDER.iter().enumerate() {
            let outer = row[k] as i64 * self.params.liquidity_pct as i64 / (100 * SCALE);
            let full = outer - inner;
            inner = outer;
            for side in [Side::Bid, Side::Ask] {
                let left = &mut self.left[s(side)][k];
                *left = if fresh { full } else { full.min(*left + (full * REFILL_BPS + 9_999) / 10_000) };
                let q = *left;
                let away = (price as i64 * off / 1_000_000).max(1);
                self.trade(MAKER, side, (price as i64 - side.sign() * away) as Price, q, Tif::PostOnly);
                self.quotes[s(side)][k] = match self.engine.events.first() {
                    Some(Event::Rested { id, .. }) if q > 0 => Some(*id),
                    _ => None,
                };
            }
        }
    }

    /// Reads how much of each quote is still standing.
    fn note_quotes(&mut self) {
        for i in 0..2 {
            for k in 0..LADDER.len() {
                let id = self.quotes[i][k];
                self.left[i][k] = id.and_then(|id| self.engine.book().get(id)).map_or(0, |o| o.qty);
            }
        }
    }

    /// This step's real aggressive volume on one side, scaled, carrying the remainder forward.
    fn scaled(&mut self, side: Side, real: u32) -> i64 {
        let i = s(side);
        let unit = SCALE * 100;
        self.carry[i] += real as i64 * self.params.liquidity_pct as i64;
        let lots = self.carry[i] / unit;
        self.carry[i] %= unit;
        lots
    }

    /// The real market's aggressive orders, minus what forced orders here already stood in for.
    fn flow(&mut self, side: Side, lots: i64, price: Price) {
        let i = s(side);
        let covered = lots.min(self.forced[i]);
        self.forced[i] -= covered;
        let limit = price as i64 + side.sign() * price as i64 / 20;
        self.trade(FLOW, side, limit as Price, lots - covered, Tif::Ioc);
    }

    fn note_risk(&mut self, frame: u32) {
        let mark = self.engine.mark() as i64;
        let tick = self.engine.config().tick_value;
        for ev in &self.engine.events {
            match *ev {
                Event::Liquidated { acct, .. } => {
                    let at = &mut self.liquidated_at[acct as usize];
                    *at = (*at).min(frame);
                }
                Event::Adl { winner, qty, price, .. } => {
                    let at = &mut self.deleveraged_at[winner as usize];
                    *at = (*at).min(frame);
                    self.taken += (price as i64 - mark).abs() * qty * tick;
                }
                Event::Haircut { amount, .. } => self.taken += amount,
                Event::Fill { side, qty, .. } => self.forced[s(side)] += qty,
                _ => {}
            }
        }
    }

    pub fn run(mut self) -> Outcome {
        let people = FIRST..FIRST + TRADERS as u32;
        let everyone: Vec<AcctId> = people.clone().chain([YOU]).collect();
        let usd = |x: i64| (x / 1_000_000).clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        let mut out = Outcome {
            frames: Vec::with_capacity(self.tape.steps.len() / FRAME * COLUMNS),
            lots: everyone.iter().map(|a| self.engine.pos(*a) as i32).collect(),
            leverage: everyone.iter().map(|a| {
                let v = self.engine.pos(*a).abs() * self.engine.mark() as i64 * self.engine.config().tick_value;
                let e = self.engine.equity(*a).max(1);
                ((v + e / 2) / e) as u32
            }).collect(),
            liq_price: everyone.iter().map(|a| self.engine.liquidation_price(*a).unwrap_or(0)).collect(),
            liquidated_at: vec![], deleveraged_at: vec![],
            equity_start: everyone.iter().map(|a| usd(self.engine.equity(*a))).collect(),
            equity_end: vec![], commands: 0, hash: 0, stats: Stats::default(), log: vec![],
        };
        let mut depth = 0;
        for (n, step) in self.tape.steps.iter().enumerate() {
            while self.tape.depth.get(depth + 1).is_some_and(|d| d.0 as usize <= n) {
                depth += 1;
            }
            let frame = (n / FRAME) as u32;
            let traded = [self.scaled(Side::Bid, step.buy), self.scaled(Side::Ask, step.sell)];
            self.requote(step.price, &self.tape.depth[depth].1, traded, n == 0);
            self.send(Command::Mark { index: step.price });
            self.note_risk(frame);
            self.flow(Side::Ask, traded[1], step.price);
            self.flow(Side::Bid, traded[0], step.price);
            if n % FRAME == FRAME - 1 {
                let e = &self.engine;
                let st = e.stats();
                let mut row = [0i32; COLUMNS];
                let mut set = |c: Col, v: i64| row[c as usize] = v.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
                set(Col::Index, e.index() as i64);
                set(Col::Mark, e.mark() as i64);
                set(Col::Bid, e.book().best_bid().unwrap_or(0) as i64);
                set(Col::Ask, e.book().best_ask().unwrap_or(0) as i64);
                set(Col::Liquidated, st.liquidations as i64);
                set(Col::Deleveraged, self.deleveraged_at.iter().filter(|x| **x != NEVER).count() as i64);
                set(Col::LiqLots, st.liq_book + st.liq_fund + st.liq_adl);
                set(Col::LiqBook, st.liq_book);
                set(Col::LiqFund, st.liq_fund);
                set(Col::LiqAdl, st.liq_adl);
                set(Col::FundUsd, e.equity(FUND) / 1_000_000);
                set(Col::FundLots, e.pos(FUND));
                set(Col::OiLots, people.clone().map(|a| e.pos(a).max(0)).sum());
                set(Col::TakenUsd, self.taken / 1_000_000);
                set(Col::DebtUsd, st.worst_bad_debt / 1_000_000);
                out.frames.extend(row);
            }
        }
        out.liquidated_at = everyone.iter().map(|a| self.liquidated_at[*a as usize]).collect();
        out.deleveraged_at = everyone.iter().map(|a| self.deleveraged_at[*a as usize]).collect();
        out.equity_end = everyone.iter().map(|a| usd(self.engine.equity(*a))).collect();
        out.commands = self.commands;
        out.hash = self.engine.state_hash();
        out.stats = *self.engine.stats();
        out.log = self.log.unwrap_or_default();
        out
    }
}
