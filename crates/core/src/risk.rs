//! What happens to an account that can no longer cover its position.
//!
//! In order: cancel its orders; close it in the book at no worse than its bankruptcy price; let the
//! insurance fund take the rest if the fund can carry it; otherwise apply the loss rule. The pass
//! repeats until nobody is under maintenance, because closing one account can sink another.

use crate::engine::{ppm, Engine, Taker};
use crate::types::*;

impl Engine {
    pub(crate) fn risk_pass(&mut self) {
        // Ranked once per pass, on first use. Marks don't move inside a pass, but positions can.
        let mut queue: Option<AdlQueue> = None;
        self.settle(&mut queue);
        // Selling inventory can lose money, so the fund has to be settled again afterwards.
        self.unwind_fund();
        self.settle(&mut queue);
        self.stats.worst_bad_debt = self.stats.worst_bad_debt.max(-self.equity(FUND));
    }

    /// Liquidates and covers losses until every trader and the fund are where the rules want them.
    fn settle(&mut self, queue: &mut Option<AdlQueue>) {
        loop {
            self.refresh_safe_ranges();
            let mut quiet = true;
            let mut from = 1;
            while let Some(a) = self.next_unsafe(from) {
                quiet = false;
                self.liquidate(a, queue);
                self.refresh_safe_ranges();
                from = a + 1;
            }
            if !self.settle_fund(queue) && quiet {
                return;
            }
        }
    }

    fn liquidate(&mut self, a: AcctId, queue: &mut Option<AdlQueue>) {
        let i = a as usize;
        self.stats.liquidations += 1;
        self.events.push(Event::Liquidated { acct: a, qty: self.pos[i], mark: self.mark });
        self.cancel_all(a, CancelWhy::Liquidation);

        let size = self.pos[i].abs();
        let side = closing_side(self.pos[i]);
        let limit = self.bankruptcy(a).clamp(1, self.cfg.max_ticks - 1);
        let (left, _) = self.take(a, side, limit, size, Taker::Forced);
        self.stats.liq_book += size - left;
        if left == 0 {
            let fee = ppm(self.value(size, self.mark), self.cfg.liq_fee_ppm).min(self.cash[i]).max(0);
            if fee > 0 {
                self.credit(a, -fee);
                self.credit(FUND, fee);
                self.events.push(Event::LiqFee { acct: a, amount: fee });
            }
            return;
        }

        // The book fills changed the average, so the bankruptcy price moved too.
        let price = self.bankruptcy(a);
        let fund = self.fund_capacity(self.pos[i], price);
        self.hand_to_fund(a, fund, price);
        if self.pos[i] != 0 && self.cfg.loss_rule == LossRule::Adl {
            self.deleverage(a, price, queue);
        }
        // Haircut mode, or nobody left to deleverage against: the fund takes it and goes into debt.
        self.hand_to_fund(a, self.pos[i].abs(), price);
    }

    /// The price at which closing the whole position leaves exactly nothing, rounded so that what's
    /// left is never negative.
    fn bankruptcy(&self, a: AcctId) -> Price {
        let i = a as usize;
        let per_tick = self.pos[i] as i128 * self.cfg.tick_value as i128;
        let cash = -(self.cash[i] as i128);
        // Long: round up (sell higher). Short: both signs flip, so this rounds down (buy lower).
        let p = if per_tick > 0 { -((-cash).div_euclid(per_tick)) } else { (-cash).div_euclid(-per_tick) };
        p.clamp(0, u32::MAX as i128) as Price
    }

    /// How many lots of `pos` the fund can take at `price` and still hold its own margin.
    fn fund_capacity(&self, pos: Qty, price: Price) -> Qty {
        let fund = self.pos[FUND as usize];
        let fits = |n: Qty| {
            let q = pos.signum() * n;
            let equity = self.equity(FUND) + self.value(q, self.mark) - self.value(q, price);
            (fund + q).abs() <= MAX_POS && equity >= self.margin(fund + q, self.cfg.fund_bps)
        };
        if !fits(0) {
            return 0;
        }
        // `fits` is concave in n, so the sizes that fit form one interval starting at zero.
        let (mut lo, mut hi) = (0, pos.abs());
        while lo < hi {
            let mid = lo + (hi - lo + 1) / 2;
            if fits(mid) { lo = mid } else { hi = mid - 1 }
        }
        lo
    }

    fn hand_to_fund(&mut self, a: AcctId, qty: Qty, price: Price) {
        if qty == 0 {
            return;
        }
        let side = closing_side(self.pos[a as usize]);
        self.trade(a, side, qty, price);
        self.trade(FUND, side.opposite(), qty, price);
        self.stats.liq_fund += qty;
        self.events.push(Event::FundTook { acct: a, qty: -side.sign() * qty, price });
    }

    /// Closes `loser` at `price` against the front of the ADL queue on the other side.
    fn deleverage(&mut self, loser: AcctId, price: Price, queue: &mut Option<AdlQueue>) {
        let side = closing_side(self.pos[loser as usize]);
        let queue = queue.get_or_insert_with(|| AdlQueue::rank(self));
        queue.add_newcomers(self);
        let list = if side == Side::Ask { &mut queue.shorts } else { &mut queue.longs };
        let mut k = 0;
        while self.pos[loser as usize] != 0 && k < list.len() {
            let w = list[k];
            let theirs = self.pos[w as usize];
            if w == loser || theirs.signum() != -self.pos[loser as usize].signum() {
                k += 1;
                continue;
            }
            let n = theirs.abs().min(self.pos[loser as usize].abs());
            // Closing at the loser's bankruptcy price can cost the winner; never push them below zero.
            let cost = side.opposite().sign() * (self.value(n, price) - self.value(n, self.mark));
            if self.equity(w) < cost {
                k += 1;
                continue;
            }
            self.trade(loser, side, n, price);
            self.trade(w, side.opposite(), n, price);
            self.stats.liq_adl += n;
            self.stats.adl_events += 1;
            self.events.push(Event::Adl { winner: w, loser, qty: n, price });
            if self.pos[w as usize] == 0 {
                k += 1;
            }
        }
        // Forget winners who are out. Ones skipped only at this price may still serve the next loser.
        let done = list.iter().take_while(|w| self.pos[**w as usize].signum() != side.sign()).count();
        list.drain(..done);
    }

    /// Deals with the fund itself running out. Returns true if it changed any trader.
    fn settle_fund(&mut self, queue: &mut Option<AdlQueue>) -> bool {
        match self.cfg.loss_rule {
            LossRule::Adl => {
                if self.pos[FUND as usize] == 0 || self.equity(FUND) >= self.maintenance(FUND) {
                    return false;
                }
                let before = self.pos[FUND as usize];
                // Winners only share in a loss that exists: while the fund is solvent they get the mark.
                let price = if self.equity(FUND) >= 0 { self.mark } else { self.bankruptcy(FUND) };
                self.deleverage(FUND, price, queue);
                self.pos[FUND as usize] != before
            }
            LossRule::Haircut => {
                let short = -self.equity(FUND);
                short > 0 && self.haircut(short)
            }
        }
    }

    /// Takes `need` from traders in proportion to unrealized profit they can actually pay.
    fn haircut(&mut self, need: Cash) -> bool {
        let gain = |e: &Engine, a: AcctId| e.unrealized(a).min(e.equity(a)).max(0) as i128;
        let total: i128 = (1..self.cfg.accounts).map(|a| gain(self, a)).sum();
        if total == 0 {
            return false;
        }
        let need = (need as i128).min(total);
        // Running remainder: each share is exact to a micro-dollar and they sum to `need`.
        let (mut seen, mut paid) = (0i128, 0i128);
        for a in 1..self.cfg.accounts {
            let g = gain(self, a);
            if g == 0 {
                continue;
            }
            seen += g;
            let cut = need * seen / total - paid;
            paid += cut;
            self.credit(a, -(cut as i64));
            self.events.push(Event::Haircut { acct: a, amount: cut as i64 });
        }
        self.credit(FUND, paid as i64);
        self.stats.haircut_paid += paid as i64;
        true
    }

    /// Sells a slice of the fund's inventory into the book, close to the mark.
    fn unwind_fund(&mut self) {
        let pos = self.pos[FUND as usize];
        if pos == 0 {
            return;
        }
        let side = closing_side(pos);
        let slip = self.mark as i64 * self.cfg.unwind_slip_bps / 10_000;
        let limit = (self.mark as i64 + side.sign() * slip).clamp(1, self.cfg.max_ticks as i64 - 1);
        let qty = pos.abs() / self.cfg.unwind_div + (pos.abs() % self.cfg.unwind_div != 0) as i64;
        self.take(FUND, side, limit as Price, qty, Taker::Forced);
    }
}

fn closing_side(pos: Qty) -> Side {
    if pos > 0 { Side::Ask } else { Side::Bid }
}

/// Traders on each side, best candidates for deleveraging first: profit ratio times leverage.
struct AdlQueue {
    longs: Vec<AcctId>,
    shorts: Vec<AcctId>,
    /// How many of this command's events the lists already account for.
    seen: usize,
}

impl AdlQueue {
    fn rank(e: &Engine) -> Self {
        let score = |a: AcctId| -> i64 {
            let basis = (e.basis[a as usize].abs() as i128).max(1);
            let profit = e.unrealized(a) as i128 * 1_000_000 / basis;
            let notional = e.value(e.pos[a as usize].abs(), e.mark) as i128;
            let leverage = (notional * 1_000 / (e.equity(a) as i128).max(1)).max(1);
            let s = if profit > 0 { profit * leverage } else { profit * 1_000_000 / leverage };
            s.clamp(i64::MIN as i128, i64::MAX as i128) as i64
        };
        let side = |sign: i64| {
            let mut v: Vec<(i64, AcctId)> = (1..e.cfg.accounts)
                .filter(|a| e.pos[*a as usize].signum() == sign)
                .map(|a| (score(a), a))
                .collect();
            v.sort_unstable_by_key(|(s, a)| (std::cmp::Reverse(*s), *a));
            v.into_iter().map(|(_, a)| a).collect()
        };
        AdlQueue { longs: side(1), shorts: side(-1), seen: e.events.len() }
    }

    /// A liquidation can fill a resting order and open a position after the ranking was made. Its
    /// owner joins the back. Being listed twice is harmless: closed positions are skipped.
    fn add_newcomers(&mut self, e: &Engine) {
        for ev in &e.events[self.seen..] {
            if let Event::Fill { maker, .. } = *ev {
                match e.pos[maker as usize].signum() {
                    1 => self.longs.push(maker),
                    -1 => self.shorts.push(maker),
                    _ => {}
                }
            }
        }
        self.seen = e.events.len();
    }
}
