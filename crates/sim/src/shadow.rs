//! A second, deliberately simple exchange that never looks inside the engine. It rebuilds every
//! account and the whole order book from the event stream alone, using maps and scans instead of
//! bitmaps and linked lists, and must agree with the engine to the micro-dollar after each command.

use backstop_core::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Resting {
    pub id: OrderId,
    pub acct: AcctId,
    pub qty: Qty,
}

#[derive(Clone)]
pub struct Shadow {
    cfg: Config,
    pub bids: BTreeMap<Price, Vec<Resting>>,
    pub asks: BTreeMap<Price, Vec<Resting>>,
    pub cash: Vec<Cash>,
    pub pos: Vec<Qty>,
    fees: Cash,
    /// Average-cost basis in floating point, and how much integer rounding may have added up.
    basis: Vec<f64>,
    slack: Vec<f64>,
    used: BTreeSet<OrderId>,
}

fn up(amount: Cash, rate: i64) -> Cash {
    let n = amount as i128 * rate as i128;
    (n / 1_000_000 + (n % 1_000_000 != 0) as i128) as i64
}

impl Shadow {
    pub fn new(cfg: &Config) -> Self {
        let n = cfg.accounts as usize;
        Shadow { cfg: cfg.clone(), bids: BTreeMap::new(), asks: BTreeMap::new(), cash: vec![0; n], pos: vec![0; n], fees: 0,
            basis: vec![0.0; n], slack: vec![0.0; n], used: BTreeSet::new() }
    }

    pub fn resting(&self) -> impl Iterator<Item = (Side, Price, Resting)> + '_ {
        let b = self.bids.iter().rev().flat_map(|(p, v)| v.iter().map(|o| (Side::Bid, *p, *o)));
        let a = self.asks.iter().flat_map(|(p, v)| v.iter().map(|o| (Side::Ask, *p, *o)));
        b.chain(a)
    }

    fn worth(&self, a: AcctId, mark: Price) -> i128 {
        self.cash[a as usize] as i128 + self.pos[a as usize] as i128 * mark as i128 * self.cfg.tick_value as i128
    }

    fn needs(&self, qty: i128, mark: Price, bps: i64) -> i128 {
        let n = qty.abs() * mark as i128 * self.cfg.tick_value as i128 * bps as i128;
        n / 10_000 + (n % 10_000 != 0) as i128
    }

    /// Biggest position `a` could reach if all its orders on one side filled, plus one more order.
    fn reach(&self, a: AcctId, extra: Option<(Side, Qty)>) -> i128 {
        let (mut up, mut down) = (self.pos[a as usize] as i128, self.pos[a as usize] as i128);
        let own = self.resting().filter(|(_, _, o)| o.acct == a).map(|(s, _, o)| (s, o.qty));
        for (s, q) in own.chain(extra) {
            if s == Side::Bid { up += q as i128 } else { down -= q as i128 }
        }
        up.abs().max(down.abs())
    }

    /// Lots `a` can add on `side` without growing its position.
    fn room(&self, a: AcctId, side: Side) -> i128 {
        let mine: i128 = self.resting().filter(|(s, _, o)| o.acct == a && *s == side).map(|(_, _, o)| o.qty as i128).sum();
        (-(self.pos[a as usize] as i128) * side.sign() as i128 - mine).max(0)
    }

    /// Orders and withdrawals must be accepted exactly when the account can back them.
    fn margin_rule(&self, cmd: Command, e: &Engine) -> Result<(), String> {
        let short = matches!(e.events.first(), Some(Event::Rejected(Reject::Margin)));
        if matches!(e.events.first(), Some(Event::Rejected(_))) && !short {
            return Ok(());
        }
        let (acct, left, reach) = match cmd {
            Command::Withdraw { acct, amount } => (acct, self.worth(acct, e.mark()) - amount as i128, self.reach(acct, None)),
            Command::Place { acct, side, qty, reduce_only: false, .. } if qty as i128 > self.room(acct, side) => {
                (acct, self.worth(acct, e.mark()), self.reach(acct, Some((side, qty))))
            }
            _ if short => return Err(format!("{cmd:?} was refused for margin it doesn't need")),
            _ => return Ok(()),
        };
        let need = self.needs(reach, e.mark(), self.cfg.initial_bps);
        if (left < need) != short {
            return Err(format!("{cmd:?} was {}, but {acct} has {left} against {need} needed", if short { "refused" } else { "accepted" }));
        }
        Ok(())
    }

    /// After a voluntary fill: growing or flipping a position takes initial margin, shrinking takes maintenance.
    fn fill_margin(&self, a: AcctId, old: Qty, mark: Price) -> Result<(), String> {
        let new = self.pos[a as usize];
        let shrank = new.abs() < old.abs() && new.signum() != -old.signum();
        let need = self.needs(new as i128, mark, if shrank { self.cfg.maint_bps } else { self.cfg.initial_bps });
        if self.worth(a, mark) < need {
            return Err(format!("{a} went from {old} to {new} lots with {} against {need} needed", self.worth(a, mark)));
        }
        Ok(())
    }

    /// Would closing everything at `price` leave `a` with nothing but rounding?
    fn bankrupt_at(&self, a: AcctId, price: Price) -> bool {
        let left = self.worth(a, price);
        let tick = (self.pos[a as usize] as i128 * self.cfg.tick_value as i128).abs();
        // A price can't go below zero, so there a long may keep something and a short may still owe.
        let at_floor = price == 0 && (if self.pos[a as usize] > 0 { left >= 0 } else { left < tick });
        (0..tick).contains(&left) || at_floor
    }

    fn average_in(&mut self, a: AcctId, delta: Qty, price: Price) {
        let i = a as usize;
        let (old, new) = (self.pos[i] as f64, (self.pos[i] + delta) as f64);
        let cost = delta as f64 * price as f64 * self.cfg.tick_value as f64;
        if new == 0.0 {
            (self.basis[i], self.slack[i]) = (0.0, 0.0);
        } else if old * delta as f64 >= 0.0 {
            self.basis[i] += cost;
        } else if old * new > 0.0 {
            self.basis[i] *= new / old;
            self.slack[i] += 1.0;
        } else {
            (self.basis[i], self.slack[i]) = (cost / delta as f64 * new, 0.0);
        }
    }

    fn swap(&mut self, buyer: AcctId, seller: AcctId, qty: Qty, price: Price) {
        self.average_in(buyer, qty, price);
        self.average_in(seller, -qty, price);
        let v = qty * price as i64 * self.cfg.tick_value;
        self.pos[buyer as usize] += qty;
        self.cash[buyer as usize] -= v;
        self.pos[seller as usize] -= qty;
        self.cash[seller as usize] += v;
    }

    /// Applies what the engine says happened, objecting to anything the rules don't allow.
    pub fn follow(&mut self, cmd: Command, e: &Engine) -> Result<(), String> {
        let rejected = matches!(e.events.first(), Some(Event::Rejected(_)));
        if rejected && e.events.len() != 1 {
            return Err("a rejected command had side effects".into());
        }
        self.margin_rule(cmd, e)?;
        let mark = e.mark();
        let holders = self.pos[1..].iter().filter(|p| **p != 0).count();
        if !rejected {
            match cmd {
                Command::Deposit { acct, amount } => self.cash[acct as usize] += amount,
                Command::Withdraw { acct, amount } => self.cash[acct as usize] -= amount,
                _ => {}
            }
        }
        let forced = matches!(cmd, Command::Mark { .. } | Command::Funding { .. });
        let mut handled = 0; // lots of the incoming order accounted for
        let mut funded = 0;
        let mut liquidating: Option<AcctId> = None;
        // A position may be handed over in pieces. The first proves the price; the rest must use it too.
        let mut agreed: Option<(AcctId, Price)> = None;
        for ev in &e.events {
            match *ev {
                Event::Rejected(_) => {}
                Event::Rested { id, acct, side, price, qty } => {
                    let Command::Place { price: limit, tif, .. } = cmd else { return Err("order rested from nowhere".into()) };
                    if tif == Tif::Ioc || price != limit {
                        return Err(format!("{tif:?} order rested at {price}, limit {limit}"));
                    }
                    if !self.used.insert(id) {
                        return Err(format!("order id {id:#x} was used twice"));
                    }
                    handled += qty;
                    let book = if side == Side::Bid { &mut self.bids } else { &mut self.asks };
                    book.entry(price).or_default().push(Resting { id, acct, qty });
                }
                Event::Canceled { id: None, qty, .. } => handled += qty,
                Event::Canceled { id: Some(id), acct, qty, why } => {
                    if why == CancelWhy::Liquidation && liquidating != Some(acct) {
                        return Err(format!("{acct} lost an order to someone else's liquidation"));
                    }
                    let mut found = false;
                    for book in [&mut self.bids, &mut self.asks] {
                        book.retain(|_, v| {
                            v.retain(|o| {
                                let hit = o.id == id && o.acct == acct && o.qty == qty;
                                found |= hit;
                                !hit
                            });
                            !v.is_empty()
                        });
                    }
                    if !found {
                        return Err(format!("cancelled an order that wasn't there: {ev:?}"));
                    }
                }
                Event::Fill { maker, taker, side, price, qty } => {
                    let book = if side == Side::Bid { &mut self.asks } else { &mut self.bids };
                    let best = if side == Side::Bid { book.keys().next() } else { book.keys().next_back() }.copied();
                    if best != Some(price) {
                        return Err(format!("filled at {price} while the best price was {best:?}"));
                    }
                    let queue = book.get_mut(&price).unwrap();
                    if queue[0].acct != maker || queue[0].qty < qty || qty <= 0 {
                        return Err(format!("jumped the queue: {ev:?}, front was {:?}", queue[0]));
                    }
                    if maker == taker {
                        return Err(format!("{maker} traded with itself"));
                    }
                    queue[0].qty -= qty;
                    if queue[0].qty == 0 {
                        queue.remove(0);
                    }
                    if queue.is_empty() {
                        book.remove(&price);
                    }
                    match cmd {
                        Command::Place { acct, side: s, price: limit, .. } => {
                            let ok = if side == Side::Bid { price <= limit } else { price >= limit };
                            if acct != taker || s != side || !ok {
                                return Err(format!("fill {ev:?} doesn't match {cmd:?}"));
                            }
                            handled += qty;
                            let v = qty * price as i64 * self.cfg.tick_value;
                            self.cash[taker as usize] -= up(v, self.cfg.taker_fee_ppm);
                            self.fees += up(v, self.cfg.taker_fee_ppm);
                        }
                        _ if !forced => return Err(format!("{cmd:?} caused a fill")),
                        _ if taker != FUND && liquidating != Some(taker) => {
                            return Err(format!("{taker} was force-traded without being liquidated"));
                        }
                        _ => {}
                    }
                    let v = qty * price as i64 * self.cfg.tick_value;
                    self.cash[maker as usize] -= up(v, self.cfg.maker_fee_ppm);
                    self.fees += up(v, self.cfg.maker_fee_ppm);
                    let (b, s) = if side == Side::Bid { (taker, maker) } else { (maker, taker) };
                    let (was_maker, was_taker) = (self.pos[maker as usize], self.pos[taker as usize]);
                    self.swap(b, s, qty, price);
                    self.fill_margin(maker, was_maker, mark)?;
                    if !forced {
                        self.fill_margin(taker, was_taker, mark)?;
                    }
                }
                Event::Liquidated { acct, qty, mark } => {
                    let worth = self.cash[acct as usize] + qty * mark as i64 * self.cfg.tick_value;
                    let need = (qty.abs() * mark as i64 * self.cfg.tick_value) as i128 * self.cfg.maint_bps as i128;
                    if qty != self.pos[acct as usize] || qty == 0 || worth as i128 * 10_000 >= need {
                        return Err(format!("{acct} was liquidated while healthy: {ev:?}, worth {worth}"));
                    }
                    liquidating = Some(acct);
                    agreed = None;
                }
                Event::FundTook { acct, qty, price } => {
                    if agreed != Some((acct, price)) && !self.bankrupt_at(acct, price) {
                        return Err(format!("{ev:?} isn't at the bankruptcy price: {acct} would keep {}", self.worth(acct, price)));
                    }
                    agreed = Some((acct, price));
                    let (b, s) = if qty > 0 { (FUND, acct) } else { (acct, FUND) };
                    self.swap(b, s, qty.abs(), price);
                }
                Event::Adl { winner, loser, qty, price } => {
                    if self.cfg.loss_rule != LossRule::Adl {
                        return Err("ADL under the haircut rule".into());
                    }
                    let (w, l) = (self.pos[winner as usize], self.pos[loser as usize]);
                    if qty <= 0 || w.signum() * l.signum() != -1 || qty > w.abs() || qty > l.abs() {
                        return Err(format!("bad deleveraging {ev:?}: winner had {w}, loser had {l}"));
                    }
                    let solvent = loser == FUND && self.worth(FUND, mark) >= l.abs() as i128 * self.cfg.tick_value as i128;
                    let fair = if solvent { price == mark } else { self.bankrupt_at(loser, price) || (loser == FUND && price == mark) };
                    if agreed != Some((loser, price)) && !fair {
                        return Err(format!("{ev:?} at an unfair price: mark {mark}, {loser} worth {}", self.worth(loser, mark)));
                    }
                    agreed = Some((loser, price));
                    let (b, s) = if w < 0 { (winner, loser) } else { (loser, winner) };
                    self.swap(b, s, qty, price);
                }
                Event::Haircut { acct, amount } => {
                    if self.cfg.loss_rule != LossRule::Haircut || amount < 0 {
                        return Err(format!("bad haircut {ev:?}"));
                    }
                    self.cash[acct as usize] -= amount;
                    self.cash[FUND as usize] += amount;
                }
                Event::LiqFee { acct, amount } => {
                    self.cash[acct as usize] -= amount;
                    self.cash[FUND as usize] += amount;
                }
                Event::FundingPaid { acct, amount } => {
                    let Command::Funding { rate_ppm } = cmd else { return Err("funding out of nowhere".into()) };
                    // Rounded so payers pay the odd micro-dollar and receivers go without it.
                    let n = self.pos[acct as usize] as i128 * mark as i128 * self.cfg.tick_value as i128 * rate_ppm as i128;
                    let owed = (n / 1_000_000 + (n > 0 && n % 1_000_000 != 0) as i128).min(self.worth(acct, mark).max(0));
                    if amount as i128 != owed {
                        return Err(format!("{ev:?} should have been {owed}"));
                    }
                    funded += 1;
                    self.cash[acct as usize] -= amount;
                    self.cash[FUND as usize] += amount;
                }
            }
        }
        if let (Command::Place { qty, reduce_only: false, .. }, false) = (cmd, rejected) {
            if handled != qty {
                return Err(format!("order for {qty} accounted for {handled}"));
            }
        }
        if matches!(cmd, Command::Funding { .. }) && !rejected && funded != holders {
            return Err(format!("{funded} of {holders} holders were charged funding"));
        }
        if let (Command::Cancel { id, .. }, false) = (cmd, rejected) {
            if !matches!(e.events[..], [Event::Canceled { id: Some(x), .. }] if x == id) {
                return Err(format!("asked to cancel {id:#x}, got {:?}", e.events));
            }
        }
        self.agree(e)
    }

    fn agree(&self, e: &Engine) -> Result<(), String> {
        for a in 0..self.cfg.accounts {
            if (self.cash[a as usize], self.pos[a as usize]) != (e.cash(a), e.pos(a)) {
                return Err(format!(
                    "account {a}: engine has {} cash and {} lots, ledger says {} and {}",
                    e.cash(a), e.pos(a), self.cash[a as usize], self.pos[a as usize]
                ));
            }
        }
        for a in 1..self.cfg.accounts {
            let i = a as usize;
            let mine = self.pos[i] as f64 * e.mark() as f64 * self.cfg.tick_value as f64 - self.basis[i];
            let off = (e.unrealized(a) as f64 - mine).abs();
            if self.pos[i] != 0 && off > 2.0 + self.slack[i] + self.basis[i].abs() * 1e-9 {
                return Err(format!("{a}'s unrealized profit: engine {}, ledger {mine:.0}", e.unrealized(a)));
            }
        }
        if self.fees != e.fees() {
            return Err(format!("fees: engine {}, ledger {}", e.fees(), self.fees));
        }
        let theirs = [Side::Bid, Side::Ask].into_iter().flat_map(|s| {
            e.book().orders(s).map(move |(id, o)| (s, o.price, Resting { id, acct: o.owner, qty: o.qty }))
        });
        if !theirs.eq(self.resting()) {
            return Err("order books differ".into());
        }
        Ok(())
    }
}

/// What must hold after every risk pass, whatever happened before it.
pub fn after_risk_pass(e: &Engine) -> Result<(), String> {
    let cfg = e.config();
    for a in 1..cfg.accounts {
        if e.pos(a) != 0 && e.equity(a) < e.maintenance(a) {
            return Err(format!("{a} is under maintenance after the pass: {} < {}", e.equity(a), e.maintenance(a)));
        }
    }
    let debt = -e.equity(FUND);
    if debt <= 0 {
        return Ok(());
    }
    // Bad debt is only acceptable when nobody on the winning side could have covered it.
    match cfg.loss_rule {
        LossRule::Haircut => {
            if let Some(a) = (1..cfg.accounts).find(|a| e.unrealized(*a).min(e.equity(*a)) > 0) {
                return Err(format!("fund owes {debt} but {a} still has profit to give"));
            }
        }
        LossRule::Adl => {
            let fund = e.pos(FUND);
            let price = -(e.cash(FUND) as f64) / (fund as f64 * cfg.tick_value as f64);
            for a in 1..cfg.accounts {
                if e.pos(a).signum() * fund.signum() != -1 {
                    continue;
                }
                let n = e.pos(a).abs().min(fund.abs()) as f64;
                let cost = n * (price - e.mark() as f64).abs().ceil() * cfg.tick_value as f64;
                if e.equity(a) as f64 > cost * 1.000_001 + 1e6 {
                    return Err(format!("fund owes {debt} but {a} could have been deleveraged"));
                }
            }
        }
    }
    Ok(())
}
