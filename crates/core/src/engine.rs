//! Accounts, margin and matching.
//!
//! The central trick: a buy does `cash -= price * qty` and a sell does `cash += price * qty`, and
//! an account is worth `cash + position * mark`. Each trade moves the same integer between two
//! accounts, so total cash never changes by even one micro-dollar and can be audited with `==`.

use crate::book::Book;
use crate::types::*;

#[derive(Clone)]
pub struct Engine {
    pub(crate) cfg: Config,
    pub(crate) book: Book,
    pub(crate) cash: Vec<Cash>,
    pub(crate) pos: Vec<Qty>,
    /// Signed cost of the open position. Used for unrealized profit and ADL ranking only.
    pub(crate) basis: Vec<Cash>,
    /// Lots resting on each side, per account.
    open_bid: Vec<Qty>,
    open_ask: Vec<Qty>,
    /// The account is under maintenance exactly when `mark < safe_lo || mark > safe_hi`. Caching this
    /// turns the risk scan into two integer compares per account.
    safe_lo: Vec<Price>,
    safe_hi: Vec<Price>,
    /// Accounts whose cash or position changed since their safe range was worked out.
    stale: Vec<AcctId>,
    is_stale: Vec<bool>,
    pub(crate) index: Price,
    pub(crate) mark: Price,
    fees: Cash,
    net_deposits: Cash,
    pub(crate) stats: Stats,
    /// What the last command did.
    pub events: Vec<Event>,
}

/// Why an order is taking liquidity, which decides the checks its fills must pass.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Taker {
    /// A trader: pays fees and must stay margined after every fill.
    Trader,
    /// The engine closing a position. Bounded by its price limit instead.
    Forced,
}

impl Engine {
    pub fn new(cfg: Config) -> Self {
        let n = cfg.accounts as usize;
        Engine {
            book: Book::new(cfg.max_ticks, cfg.accounts),
            cash: vec![0; n],
            pos: vec![0; n],
            basis: vec![0; n],
            open_bid: vec![0; n],
            open_ask: vec![0; n],
            safe_lo: vec![0; n],
            safe_hi: vec![Price::MAX; n],
            stale: Vec::new(),
            is_stale: vec![false; n],
            index: 0,
            mark: 0,
            fees: 0,
            net_deposits: 0,
            stats: Stats::default(),
            events: Vec::new(),
            cfg,
        }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }
    pub fn book(&self) -> &Book {
        &self.book
    }
    pub fn cash(&self, a: AcctId) -> Cash {
        self.cash[a as usize]
    }
    pub fn pos(&self, a: AcctId) -> Qty {
        self.pos[a as usize]
    }
    pub fn mark(&self) -> Price {
        self.mark
    }
    pub fn index(&self) -> Price {
        self.index
    }
    pub fn fees(&self) -> Cash {
        self.fees
    }
    pub fn stats(&self) -> &Stats {
        &self.stats
    }
    /// What the account would be worth if it closed at the mark.
    pub fn equity(&self, a: AcctId) -> Cash {
        self.cash[a as usize] + self.value(self.pos[a as usize], self.mark)
    }
    pub fn unrealized(&self, a: AcctId) -> Cash {
        self.value(self.pos[a as usize], self.mark) - self.basis[a as usize]
    }
    pub fn maintenance(&self, a: AcctId) -> Cash {
        self.margin(self.pos[a as usize], self.cfg.maint_bps)
    }

    pub(crate) fn value(&self, qty: Qty, price: Price) -> Cash {
        qty * price as i64 * self.cfg.tick_value
    }
    /// Margin on `qty` at the mark, rounded up.
    pub(crate) fn margin(&self, qty: Qty, bps: i64) -> Cash {
        let notional = self.value(qty.abs(), self.mark) as i128;
        ((notional * bps as i128 + 9_999) / 10_000) as i64
    }

    /// Every change to an account's cash goes through here, so its safe range can't go out of date.
    pub(crate) fn credit(&mut self, a: AcctId, amount: Cash) {
        self.cash[a as usize] += amount;
        if !self.is_stale[a as usize] {
            self.is_stale[a as usize] = true;
            self.stale.push(a);
        }
    }

    /// The marks at which this account is at or above maintenance.
    ///
    /// Long: `cash + n*m >= n*m*b` gives `m >= -cash / (n * (1 - b))`. Short: `m <= cash / (n * (1 + b))`.
    fn safe_range(&self, a: AcctId) -> (Price, Price) {
        let i = a as usize;
        let n = self.pos[i] as i128 * self.cfg.tick_value as i128;
        let cash = self.cash[i] as i128 * 10_000;
        let b = self.cfg.maint_bps as i128;
        let clamp = |p: i128| p.clamp(0, Price::MAX as i128) as Price;
        match n.signum() {
            1 => (clamp(-(cash.div_euclid(n * (10_000 - b)))), Price::MAX),
            -1 => (0, if cash < 0 { 0 } else { clamp(cash / (-n * (10_000 + b))) }),
            _ => (0, Price::MAX),
        }
    }

    pub(crate) fn refresh_safe_ranges(&mut self) {
        while let Some(a) = self.stale.pop() {
            self.is_stale[a as usize] = false;
            (self.safe_lo[a as usize], self.safe_hi[a as usize]) = self.safe_range(a);
        }
    }

    /// The first trader at or after `from` who is under maintenance. Ranges must be fresh.
    pub(crate) fn next_unsafe(&self, from: AcctId) -> Option<AcctId> {
        let (lo, hi, m) = (&self.safe_lo[from as usize..], &self.safe_hi[from as usize..], self.mark);
        // Whole blocks first: this inner loop has no branches, so the compiler vectorises it.
        const BLOCK: usize = 64;
        for (k, (l, h)) in lo.chunks(BLOCK).zip(hi.chunks(BLOCK)).enumerate() {
            let hit = l.iter().zip(h).fold(false, |x, (l, h)| x | (m < *l) | (m > *h));
            if hit {
                let j = l.iter().zip(h).position(|(l, h)| m < *l || m > *h).unwrap();
                return Some(from + (k * BLOCK + j) as u32);
            }
        }
        None
    }

    /// The mark at which this account would be liquidated, if there is one.
    pub fn liquidation_price(&self, a: AcctId) -> Option<Price> {
        match (self.pos[a as usize].signum(), self.safe_range(a)) {
            (1, (lo, _)) if lo > 0 => Some(lo - 1),
            (-1, (_, hi)) if hi < Price::MAX => Some(hi + 1),
            _ => None,
        }
    }

    pub fn apply(&mut self, cmd: Command) {
        self.events.clear();
        if let Err(why) = self.run(cmd) {
            self.events.push(Event::Rejected(why));
        }
    }

    fn run(&mut self, cmd: Command) -> Result<(), Reject> {
        match cmd {
            Command::Deposit { acct, amount } => {
                self.known(acct)?;
                if !(1..=MAX_CASH).contains(&amount) || self.net_deposits + amount > MAX_CASH {
                    return Err(Reject::BadAmount);
                }
                self.credit(acct, amount);
                self.net_deposits += amount;
            }
            Command::Withdraw { acct, amount } => {
                self.trader(acct)?;
                if !(1..=MAX_CASH).contains(&amount) {
                    return Err(Reject::BadAmount);
                }
                if self.equity(acct) - amount < self.margin(self.exposure(acct, 0, 0), self.cfg.initial_bps) {
                    return Err(Reject::Margin);
                }
                self.credit(acct, -amount);
                self.net_deposits -= amount;
            }
            Command::Place { acct, side, price, qty, tif, reduce_only } => {
                self.place(acct, side, price, qty, tif, reduce_only)?
            }
            Command::Cancel { acct, id } => {
                if self.book.get(id).is_none_or(|o| o.owner != acct) {
                    return Err(Reject::UnknownOrder);
                }
                self.pull(id, CancelWhy::User);
            }
            Command::CancelAll { acct } => {
                self.trader(acct)?;
                self.cancel_all(acct, CancelWhy::User);
            }
            Command::Mark { index } => {
                self.price_ok(index)?;
                self.index = index;
                self.mark = self.fair_mark();
                self.risk_pass();
            }
            Command::Funding { rate_ppm } => {
                if self.mark == 0 {
                    return Err(Reject::NoMark);
                }
                if rate_ppm.abs() > 10_000 {
                    return Err(Reject::BadRate);
                }
                self.pay_funding(rate_ppm as i128);
                self.risk_pass();
            }
        }
        Ok(())
    }

    fn known(&self, a: AcctId) -> Result<(), Reject> {
        if a < self.cfg.accounts { Ok(()) } else { Err(Reject::BadAccount) }
    }
    fn trader(&self, a: AcctId) -> Result<(), Reject> {
        if a == FUND { Err(Reject::BadAccount) } else { self.known(a) }
    }
    fn price_ok(&self, p: Price) -> Result<(), Reject> {
        if p > 0 && p < self.cfg.max_ticks { Ok(()) } else { Err(Reject::BadPrice) }
    }

    /// Largest position the account could end up with if one whole side of its orders filled.
    fn exposure(&self, a: AcctId, more_bid: Qty, more_ask: Qty) -> Qty {
        let i = a as usize;
        let long = self.pos[i] + self.open_bid[i] + more_bid;
        let short = self.pos[i] - self.open_ask[i] - more_ask;
        long.abs().max(short.abs())
    }

    fn place(&mut self, acct: AcctId, side: Side, price: Price, mut qty: Qty, tif: Tif, reduce_only: bool)
        -> Result<(), Reject>
    {
        self.trader(acct)?;
        self.price_ok(price)?;
        if !(1..=MAX_POS).contains(&qty) {
            return Err(Reject::BadQty);
        }
        if self.mark == 0 {
            return Err(Reject::NoMark);
        }
        let i = acct as usize;
        // Lots this side could trade while only shrinking the position.
        let resting = if side == Side::Bid { self.open_bid[i] } else { self.open_ask[i] };
        let room = (-self.pos[i] * side.sign() - resting).max(0);
        if reduce_only {
            if tif != Tif::Ioc || room == 0 {
                return Err(Reject::NothingToReduce);
            }
            qty = qty.min(room);
        }
        if qty > room {
            let exposure = match side {
                Side::Bid => self.exposure(acct, qty, 0),
                Side::Ask => self.exposure(acct, 0, qty),
            };
            if exposure > MAX_POS {
                return Err(Reject::BadQty);
            }
            if self.equity(acct) < self.margin(exposure, self.cfg.initial_bps) {
                return Err(Reject::Margin);
            }
        }
        let crosses = self.book.best(side.opposite()).is_some_and(|p| reaches(side, price, p));
        if tif == Tif::PostOnly && crosses {
            return Err(Reject::WouldTake);
        }
        let (left, stopped) = if crosses { self.take(acct, side, price, qty, Taker::Trader) } else { (qty, false) };
        if left == 0 {
            return Ok(());
        }
        if stopped || tif == Tif::Ioc {
            let why = if stopped { CancelWhy::Margin } else { CancelWhy::Ioc };
            self.events.push(Event::Canceled { id: None, acct, qty: left, why });
            return Ok(());
        }
        let id = self.book.insert(side, price, left, acct);
        *self.open_mut(acct, side) += left;
        self.events.push(Event::Rested { id, acct, side, price, qty: left });
        Ok(())
    }

    fn open_mut(&mut self, a: AcctId, side: Side) -> &mut Qty {
        match side {
            Side::Bid => &mut self.open_bid[a as usize],
            Side::Ask => &mut self.open_ask[a as usize],
        }
    }

    /// Removes a resting order and reports why.
    pub(crate) fn pull(&mut self, id: OrderId, why: CancelWhy) {
        if let Some(o) = self.book.cancel(id) {
            *self.open_mut(o.owner, o.side) -= o.qty;
            self.events.push(Event::Canceled { id: Some(id), acct: o.owner, qty: o.qty, why });
        }
    }
    pub(crate) fn cancel_all(&mut self, a: AcctId, why: CancelWhy) {
        while let Some(id) = self.book.first_owned(a) {
            self.pull(id, why);
        }
    }

    /// Matches against the book, best price first, oldest first, at the resting order's price.
    /// Returns the unfilled quantity and whether it stopped because the taker ran out of margin.
    pub(crate) fn take(&mut self, taker: AcctId, side: Side, limit: Price, mut qty: Qty, mode: Taker) -> (Qty, bool) {
        while qty > 0 {
            let Some(price) = self.book.best(side.opposite()).filter(|p| reaches(side, limit, *p)) else { break };
            let id = self.book.front(price).expect("a best price always has an order");
            let o = *self.book.get(id).expect("front is live");
            if o.owner == taker {
                self.pull(id, CancelWhy::SelfTrade);
                continue;
            }
            let n = qty.min(o.qty);
            let traded = self.value(n, price);
            let maker_fee = ppm(traded, self.cfg.maker_fee_ppm);
            let taker_fee = if mode == Taker::Trader { ppm(traded, self.cfg.taker_fee_ppm) } else { 0 };
            if !self.affords(o.owner, side.opposite(), n, traded, maker_fee) {
                self.pull(id, CancelWhy::Margin);
                continue;
            }
            if mode == Taker::Trader && !self.affords(taker, side, n, traded, taker_fee) {
                return (qty, true);
            }
            if n == o.qty {
                self.book.cancel(id);
            } else {
                self.book.reduce(id, n);
            }
            *self.open_mut(o.owner, o.side) -= n;
            self.trade(taker, side, n, price);
            self.trade(o.owner, side.opposite(), n, price);
            self.credit(taker, -taker_fee);
            self.credit(o.owner, -maker_fee);
            self.fees += taker_fee + maker_fee;
            self.stats.fills += 1;
            self.stats.volume += n;
            self.events.push(Event::Fill { maker: o.owner, taker, side, price, qty: n });
            qty -= n;
        }
        (qty, false)
    }

    /// Would `a` still be properly margined after this fill? Adding risk needs initial margin;
    /// shrinking a position only needs maintenance on what remains.
    fn affords(&self, a: AcctId, side: Side, qty: Qty, traded: Cash, fee: Cash) -> bool {
        let old = self.pos[a as usize];
        let new = old + side.sign() * qty;
        if new.abs() > MAX_POS {
            return false;
        }
        let equity = self.cash[a as usize] - side.sign() * traded - fee + self.value(new, self.mark);
        let shrinking = old.signum() != -new.signum() && new.abs() < old.abs();
        equity >= self.margin(new, if shrinking { self.cfg.maint_bps } else { self.cfg.initial_bps })
    }

    /// Moves position and cash for one side of a trade. Callers always apply both sides.
    pub(crate) fn trade(&mut self, a: AcctId, side: Side, qty: Qty, price: Price) {
        let i = a as usize;
        let delta = side.sign() * qty;
        let (old, new) = (self.pos[i], self.pos[i] + delta);
        self.basis[i] = if old == 0 || old.signum() == delta.signum() {
            self.basis[i] + self.value(delta, price)
        } else if new.signum() == old.signum() {
            // Partly closed: keep the same average entry.
            (self.basis[i] as i128 * new as i128 / old as i128) as i64
        } else {
            self.value(new, price)
        };
        self.pos[i] = new;
        self.credit(a, -self.value(delta, price));
    }

    fn pay_funding(&mut self, rate_ppm: i128) {
        let mut collected = 0;
        for i in 1..self.pos.len() {
            if self.pos[i] == 0 {
                continue;
            }
            let owed = self.value(self.pos[i], self.mark) as i128 * rate_ppm;
            // Payers round up, receivers round down, so the fund never pays for rounding.
            let mut pay = -((-owed).div_euclid(1_000_000)) as i64;
            pay = pay.min(self.equity(i as u32).max(0));
            self.credit(i as u32, -pay);
            collected += pay;
            self.events.push(Event::FundingPaid { acct: i as u32, amount: pay });
        }
        self.credit(FUND, collected);
    }

    /// The outside index, optionally blended with the local book and clamped to a band around it.
    fn fair_mark(&self) -> Price {
        let ix = self.index as i64;
        let w = self.cfg.mark_book_bps;
        let local = match (self.book.best_bid(), self.book.best_ask()) {
            (Some(b), Some(a)) => (b as i64 + a as i64) / 2,
            _ => return self.index,
        };
        let band = ix * self.cfg.mark_band_bps / 10_000;
        let local = local.clamp(ix - band, ix + band);
        ((ix * (10_000 - w) + local * w) / 10_000).clamp(1, self.cfg.max_ticks as i64 - 1) as Price
    }

    /// A fingerprint of everything that can affect future behaviour.
    pub fn state_hash(&self) -> u64 {
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        let mut mix = |x: u64| {
            h = (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            h ^= h >> 32;
        };
        for i in 0..self.cash.len() {
            mix(self.cash[i] as u64);
            mix(self.pos[i] as u64);
            mix(self.basis[i] as u64);
        }
        for side in [Side::Bid, Side::Ask] {
            for (id, o) in self.book.orders(side) {
                mix(id);
                mix(o.qty as u64);
                mix((o.owner as u64) << 32 | o.price as u64);
            }
        }
        mix((self.index as u64) << 32 | self.mark as u64);
        mix(self.fees as u64);
        mix(self.net_deposits as u64);
        mix(self.stats.liquidations);
        mix(self.stats.volume as u64);
        h
    }

    /// Audits the whole engine. Slow; used by tests and the simulator.
    pub fn check(&self) -> Result<(), String> {
        self.book.check()?;
        let cash: i128 = self.cash.iter().map(|c| *c as i128).sum::<i128>() + self.fees as i128;
        if cash != self.net_deposits as i128 {
            return Err(format!("money appeared: {cash} held, {} deposited", self.net_deposits));
        }
        let pos: i128 = self.pos.iter().map(|p| *p as i128).sum();
        if pos != 0 {
            return Err(format!("positions don't net out: {pos}"));
        }
        let n = self.pos.len();
        let (mut bid, mut ask) = (vec![0; n], vec![0; n]);
        for (_, o) in self.book.orders(Side::Bid) {
            bid[o.owner as usize] += o.qty;
        }
        for (_, o) in self.book.orders(Side::Ask) {
            ask[o.owner as usize] += o.qty;
        }
        if bid != self.open_bid || ask != self.open_ask {
            return Err("open-order totals drifted from the book".into());
        }
        for a in 1..n as u32 {
            let i = a as usize;
            if !self.is_stale[i] && self.mark > 0 {
                let cached = self.mark < self.safe_lo[i] || self.mark > self.safe_hi[i];
                let actual = self.pos[i] != 0 && self.equity(a) < self.maintenance(a);
                if cached != actual {
                    return Err(format!("trader {a}: cached risk says {cached}, sums say {actual}"));
                }
            }
            if self.mark > 0 && self.equity(a) < 0 {
                return Err(format!("trader {a} is worth {}", self.equity(a)));
            }
        }
        Ok(())
    }
}

/// Can an order on `side` with this limit trade at `price`?
fn reaches(side: Side, limit: Price, price: Price) -> bool {
    match side {
        Side::Bid => price <= limit,
        Side::Ask => price >= limit,
    }
}

/// Parts per million, rounded up.
pub(crate) fn ppm(amount: Cash, rate: i64) -> Cash {
    ((amount as i128 * rate as i128 + 999_999) / 1_000_000) as i64
}
