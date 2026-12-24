//! A second, deliberately simple exchange that never looks inside the engine. It rebuilds every
//! account and the whole order book from the event stream alone, using maps and scans instead of
//! bitmaps and linked lists, and must agree with the engine to the micro-dollar after each command.

use backstop_core::*;
use std::collections::BTreeMap;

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
}

fn up(amount: Cash, rate: i64) -> Cash {
    let n = amount as i128 * rate as i128;
    (n / 1_000_000 + (n % 1_000_000 != 0) as i128) as i64
}

impl Shadow {
    pub fn new(cfg: &Config) -> Self {
        let n = cfg.accounts as usize;
        Shadow { cfg: cfg.clone(), bids: BTreeMap::new(), asks: BTreeMap::new(), cash: vec![0; n], pos: vec![0; n], fees: 0 }
    }

    pub fn resting(&self) -> impl Iterator<Item = (Side, Price, Resting)> + '_ {
        let b = self.bids.iter().rev().flat_map(|(p, v)| v.iter().map(|o| (Side::Bid, *p, *o)));
        let a = self.asks.iter().flat_map(|(p, v)| v.iter().map(|o| (Side::Ask, *p, *o)));
        b.chain(a)
    }

    fn swap(&mut self, buyer: AcctId, seller: AcctId, qty: Qty, price: Price) {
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
        if !rejected {
            match cmd {
                Command::Deposit { acct, amount } => self.cash[acct as usize] += amount,
                Command::Withdraw { acct, amount } => self.cash[acct as usize] -= amount,
                _ => {}
            }
        }
        let forced = matches!(cmd, Command::Mark { .. } | Command::Funding { .. });
        let mut handled = 0; // lots of the incoming order accounted for
        let mut liquidating: Option<AcctId> = None;
        for ev in &e.events {
            match *ev {
                Event::Rejected(_) => {}
                Event::Rested { id, acct, side, price, qty } => {
                    let Command::Place { price: limit, tif, .. } = cmd else { return Err("order rested from nowhere".into()) };
                    if tif == Tif::Ioc || price != limit {
                        return Err(format!("{tif:?} order rested at {price}, limit {limit}"));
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
                    self.swap(b, s, qty, price);
                }
                Event::Liquidated { acct, qty, mark } => {
                    let worth = self.cash[acct as usize] + qty * mark as i64 * self.cfg.tick_value;
                    let need = (qty.abs() * mark as i64 * self.cfg.tick_value) as i128 * self.cfg.maint_bps as i128;
                    if qty != self.pos[acct as usize] || qty == 0 || worth as i128 * 10_000 >= need {
                        return Err(format!("{acct} was liquidated while healthy: {ev:?}, worth {worth}"));
                    }
                    liquidating = Some(acct);
                }
                Event::FundTook { acct, qty, price } => {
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
                    if amount.signum() * self.pos[acct as usize].signum() * rate_ppm.signum() as i64 == -1 {
                        return Err(format!("funding went the wrong way: {ev:?}"));
                    }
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
